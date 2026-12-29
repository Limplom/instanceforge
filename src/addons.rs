//! Mods für Steam-Server. Woher sie kommen, steht in der Spielbeschreibung (`mods`): aus dem Steam-Workshop oder von
//! Thunderstore oder uMod. Alle Quellen bieten dieselben vier Vorgänge an, diese Datei prüft Rechte und führt Protokoll.
use crate::{
    audit,
    auth::{Access, Right},
    error::{Error, Result},
    games::{self, Mods},
    model::ServerSpec,
    servers::{self, detached},
    state::AppState,
};
use axum::{Json, Router, extract::{Query, State}, routing::get};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

mod thunderstore;
mod umod;
mod workshop;
pub use workshop::refresh;
#[cfg(test)]
pub use workshop::tests as testing;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/servers/{n}/addons", get(list).post(change)).route("/api/servers/{n}/addons/search", get(search))
}

/// Ein installierter Eintrag, so wie ihn die Oberfläche zeigt.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub author: String,
    pub url: String,
    pub version: String,
    /// Eine neuere Fassung ist da.
    pub update: bool,
    /// Steht der Eintrag nur in der Liste, und seine Dateien fehlen noch?
    pub missing: bool,
    /// Titel anderer Einträge, ohne die dieser nicht läuft und die fehlen.
    pub needs: Vec<String>,
    /// Hinweis, warum der Eintrag so nicht läuft.
    pub note: String,
    /// Einzeln schaltbare Teile (Project Zomboid: mehrere Mods in einem Workshop-Eintrag).
    pub parts: Vec<Part>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part { pub id: String, pub name: String, pub on: bool }

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Change {
    /// Nummer oder Link (Workshop), `Autor-Name` (Thunderstore), Name (uMod).
    Add { id: String, #[serde(default)] title: String },
    Remove { id: String, #[serde(default)] title: String },
    /// Alles auf den neuesten Stand bringen.
    Update,
    /// Genau diese Teile des Eintrags einschalten.
    Parts { id: String, on: Vec<String>, #[serde(default)] title: String },
}

fn source(spec: &ServerSpec) -> Result<&'static Mods> {
    games::of(spec).and_then(|g| g.mods.as_ref()).ok_or_else(|| Error::bad("Für dieses Spiel kann das Panel keine Mods installieren"))
}

/// Direkt vor jedem Start, auch ohne Update. Der Aufrufer hält `live.files`. `renew`: auch nach neuen Fassungen sehen.
pub async fn before_start(state: &AppState, spec: &ServerSpec, live: &servers::Live, renew: bool) {
    if !matches!(source(spec), Ok(Mods::Umod)) { return; }
    if let Err(e) = umod::settle(state, spec, live, renew).await { live.log(format!("[Panel] Fehler bei den Mods: {}", servers::public(&e))); }
}

async fn list(State(state): State<AppState>, a: Access) -> Result<Json<Value>> {
    a.require(Right::Mods)?;
    let spec = servers::spec(&state, &a.server)?;
    let items = match source(&spec)? {
        Mods::Workshop { .. } => workshop::list(&state, &spec).await?,
        Mods::Thunderstore { community } => thunderstore::list(&state, &spec, community).await?,
        Mods::Umod => umod::list(&state, &spec).await?,
    };
    Ok(Json(json!({ "items": items })))
}

async fn search(State(state): State<AppState>, a: Access, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    a.require(Right::Mods)?;
    let spec = servers::spec(&state, &a.server)?;
    let text = q.get("q").map(String::as_str).unwrap_or_default();
    let offset = q.get("offset").and_then(|o| o.parse().ok()).unwrap_or(0);
    match source(&spec)? {
        Mods::Thunderstore { community } => thunderstore::search(&state, community, text, offset).await.map(Json),
        Mods::Umod => umod::search(&state, text, offset).await.map(Json),
        Mods::Workshop { .. } => Err(Error::bad("Den Workshop durchsucht das Panel nicht, bitte einen Link einfügen")),
    }
}

async fn change(State(state): State<AppState>, a: Access, Json(c): Json<Change>) -> Result<Json<Value>> {
    let shown = |title: &str, id: &str| -> String { if title.is_empty() { id } else { title }.chars().filter(|c| !c.is_control()).take(200).collect() };
    let what = match &c {
        Change::Add { id, title } => format!("Mod installiert: {}", shown(title, id)),
        Change::Remove { id, title } => format!("Mod entfernt: {}", shown(title, id)),
        Change::Update => "Mods aktualisiert".into(),
        Change::Parts { id, title, .. } => format!("Mod umgestellt: {}", shown(title, id)),
    };
    detached(async move {
        let result = async {
            a.require(Right::Mods)?;
            let spec = servers::spec(&state, &a.server)?;
            match source(&spec)? {
                Mods::Workshop { app, layout } => workshop::change(&state, &spec, *app, *layout, &a.user.name, c).await,
                Mods::Thunderstore { community } => thunderstore::change(&state, &spec, community, &a, c).await,
                Mods::Umod => umod::change(&state, &spec, &a, c).await,
            }
        }.await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result.map(Json))
    }).await
}
