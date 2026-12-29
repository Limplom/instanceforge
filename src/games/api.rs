//! Endpunkte und Abläufe rund um die Spielbeschreibungen. Die Config eines Steam-Servers läuft über `servers::config`.
use super::{Mods, of, settings};
use crate::{
    audit,
    auth::{Access, Right},
    error::{Error, Result},
    model::State as Phase,
    servers::{detached, dir, save_spec, spec, store},
    state::AppState,
};
use axum::{Json, Router, extract::State, routing::get};
use serde::Deserialize;
use serde_json::{Map, Value, json};

type Answer = Result<Json<Value>>;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/servers/{n}/game", get(game)).route("/api/servers/{n}/lists", get(show_lists).post(change_list))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> { tokio::task::spawn_blocking(work).await.map_err(Error::internal)? }

/// Solange das Panel selbst am Ordner arbeitet, nicht warten lassen, sondern gleich Bescheid geben.
fn need_idle(state: &AppState, name: &str) -> Result<()> {
    if state.servers.get(name).loading() { Err(Error::conflict("Bitte warten, der Server arbeitet gerade")) } else { Ok(()) }
}

/// Was das Spiel dieses Servers kann. Ändert sich nur mit dem Programm, die Oberfläche fragt einmal je Server.
async fn game(State(state): State<AppState>, a: Access) -> Answer {
    let (spec, rights) = (spec(&state, &a.server)?, a.rights()?);
    let g = of(&spec);
    let commands = g.filter(|_| rights.has(Right::Command)).map(|g| g.commands.as_slice()).unwrap_or_default();
    let lists = g.filter(|_| rights.has(Right::Players)).map(|g| g.lists.as_slice()).unwrap_or_default();
    let minecraft = spec.kind.java();
    Ok(Json(json!({
        "checked": g.and_then(|g| g.checked),
        "notes": g.map(|g| g.notes.as_slice()).unwrap_or_default(),
        "commands": commands,
        "lists": lists.iter().map(|l| json!({ "key": l.key, "label": l.label, "id": l.id })).collect::<Vec<_>>(),
        "saves": g.and_then(|g| g.saves.as_ref()),
        "stop": minecraft || g.is_some_and(|g| g.stop.is_some()),
        "mods": g.and_then(|g| g.mods.as_ref()).map(|m| match m { Mods::Workshop { .. } => "workshop", Mods::Thunderstore { .. } => "thunderstore", Mods::Umod => "umod" }),
        "has_config": minecraft || g.is_some_and(|g| g.settings.iter().any(|s| s.port.is_none())),
    })))
}

// ---------- Config ----------

/// Einstellungen eines Steam-Servers. Ohne Beschreibung leer.
pub async fn config(state: &AppState, name: &str) -> Result<Value> {
    let (s, n) = (state.clone(), name.to_owned());
    blocking(move || {
        let spec = spec(&s, &n)?;
        let Some(game) = of(&spec) else { return Ok(json!([])) };
        serde_json::to_value(settings::config(&dir(&s, &n)?, &store(&s, &n), &spec, game)?).map_err(Error::internal)
    }).await
}

/// Text für das Protokoll, vor der Änderung.
pub async fn describe(state: &AppState, name: &str, input: &Map<String, Value>) -> Result<String> {
    let (s, n, input) = (state.clone(), name.to_owned(), input.clone());
    blocking(move || {
        let spec = spec(&s, &n)?;
        let game = of(&spec);
        // Ist eine Datei beschädigt, meldet das `save`, hier fehlt dann nur der alte Wert
        let now = game.and_then(|g| settings::config(&dir(&s, &n).ok()?, &store(&s, &n), &spec, g).ok()).unwrap_or_default();
        Ok(settings::describe(game, &now, &input))
    }).await
}

/// Darf dieser Benutzer die Config ändern, und dabei auch, was Mods lädt?
fn may_change(a: &Access) -> Result<bool> { a.require(Right::Config)?; Ok(a.rights()?.has(Right::Mods)) }

/// Einstellungen speichern. Das Recht hat der Aufrufer geprüft, nach dem Warten wird es noch einmal geprüft.
pub async fn save(state: &AppState, a: &Access, input: &Map<String, Value>) -> Answer {
    let name = a.server.as_str();
    let live = state.servers.get(name);
    {
        // Nicht auf das Ende der Installation warten: vormerken, der nächste Start trägt es ein
        let _notes = live.notes.lock().await;
        if live.loading() {
            let mods = may_change(a)?;
            let (s, n, input) = (state.clone(), name.to_owned(), input.clone());
            blocking(move || {
                let (d, store, spec) = (dir(&s, &n)?, store(&s, &n), spec(&s, &n)?);
                let game = of(&spec);
                let new = settings::check(&d, &store, &spec, game, &input, mods)?;
                if let Some(game) = game { settings::defer(&d, &store, &spec, game, &new, true)?; }
                Ok(())
            }).await?;
            return Ok(Json(json!({ "restart": false })));
        }
    }
    let stopped = live.state() == Phase::Stopped;
    Ok(Json(json!({ "restart": write_if(state, name, input, stopped, || may_change(a)).await? })))
}

/// Für das Panel selbst, ohne Prüfung der Rechte: eintragen oder, wenn der Server läuft, für den nächsten Start vormerken. Rückgabe: Ist ein Neustart nötig?
pub async fn write(state: &AppState, name: &str, input: &Map<String, Value>, stopped: bool) -> Result<bool> {
    write_if(state, name, input, stopped, || Ok(true)).await
}
async fn write_if(state: &AppState, name: &str, input: &Map<String, Value>, stopped: bool, allowed: impl Fn() -> Result<bool>) -> Result<bool> {
    let live = state.servers.get(name);
    let _files = live.files.lock().await;
    let _notes = live.notes.lock().await;
    let mods = allowed()?;
    let (s, n, input) = (state.clone(), name.to_owned(), input.clone());
    blocking(move || {
        let (d, store, mut spec) = (dir(&s, &n)?, store(&s, &n), spec(&s, &n)?);
        let game = of(&spec);
        let new = settings::check(&d, &store, &spec, game, &input, mods)?;
        let Some(game) = game.filter(|_| !new.is_empty()) else { return Ok(false) };
        if !stopped { return settings::defer(&d, &store, &spec, game, &new, false); }
        settings::save(&d, &mut spec, game, &store, &new)?;
        save_spec(&s, &spec)?;
        settings::saved(&store)?;
        Ok(false)
    }).await
}

// ---------- Listen ----------

async fn show_lists(State(state): State<AppState>, a: Access) -> Answer {
    a.require(Right::Players)?;
    blocking(move || {
        let (spec, d) = (spec(&state, &a.server)?, dir(&state, &a.server)?);
        let lists = of(&spec).map(|g| g.lists.as_slice()).unwrap_or_default();
        Ok(Json(lists.iter().map(|l| Ok((l.key.clone(), l.show(&d)?))).collect::<Result<Map<_, _>>>()?.into()))
    }).await
}

#[derive(Clone, Deserialize)]
struct Entry { list: String, value: String, #[serde(default)] remove: bool }

async fn change_list(State(state): State<AppState>, a: Access, Json(e): Json<Entry>) -> Answer {
    let list = |s: &AppState| -> Result<&'static super::List> {
        of(&spec(s, &a.server)?).and_then(|g| g.lists.iter().find(|l| l.key == e.list)).ok_or_else(|| Error::bad("Unbekannte Liste"))
    };
    let label = list(&state).map_or("Liste", |l| l.label.as_str());
    let shown: String = e.value.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    let what = format!("{label}: {shown} {}", if e.remove { "entfernt" } else { "hinzugefügt" });
    let (found, name) = (list(&state), a.server.clone());
    detached(async move {
        let result = async {
            a.require(Right::Players)?;
            let list = found?;
            need_idle(&state, &name)?;
            let live = state.servers.get(&name);
            let _files = live.files.lock().await;
            a.require(Right::Players)?; // das Warten kann dauern
            let d = dir(&state, &name)?;
            blocking(move || list.change(&d, e.value.trim(), e.remove)).await?;
            let running = live.state() != Phase::Stopped;
            if running && let Some(cmd) = &list.reload {
                state.runtime.input(&name, cmd).await?;
                return Ok(Json(json!({ "restart": false })));
            }
            Ok(Json(json!({ "restart": running })))
        }.await;
        audit::record_result(&state, &a.user.name, &name, &what, result)
    }).await
}
