//! CurseForge: https://docs.curseforge.com/rest-api/. Den Schlüssel hinterlegt jeder Admin für sein eigenes Profil,
//! nur er selbst benutzt ihn. Er verlässt die Datenbank ausschließlich als Kopfzeile an api.curseforge.com.
use crate::{audit, auth::User, error::{Error, Result}, fetch::{Fetch, gateway}, servers::detached, state::AppState};
use axum::{Json, Router, extract::State, http::{HeaderValue, Method, StatusCode}, routing::get};
use reqwest::Url;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};

const HOST: &str = "api.curseforge.com";
const HINT: &str = "Für CurseForge-Modpacks brauchst du einen kostenlosen API-Schlüssel. Trage ihn unter „Einstellungen“ bei „CurseForge“ ein";

pub fn routes() -> Router<AppState> { Router::new().route("/api/curseforge", get(status).post(set)) }

/// Schlüssel eines Profils. Als „sensitive“ markiert, erscheint also auch in Debug-Ausgaben nicht.
#[derive(Clone)]
pub struct Key(HeaderValue);

impl Key {
    fn new(key: &str) -> Result<Self> {
        let ok = (10..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic());
        let mut v = if ok { HeaderValue::from_str(key).ok() } else { None }.ok_or_else(|| Error::bad("Das sieht nicht nach einem API-Schlüssel aus"))?;
        v.set_sensitive(true);
        Ok(Self(v))
    }

    /// Schlüssel dieses Benutzers.
    pub fn of(state: &AppState, user: &str) -> Result<Self> {
        let key: Option<String> = state.db.lock().query_row("SELECT key FROM curseforge WHERE user = ?1", [user], |r| r.get(0)).optional()?;
        Self::new(&key.ok_or_else(|| Error::bad(HINT))?)
    }

    /// `path` mit führendem Schrägstrich. Rückgabe: Feld `data`.
    pub async fn call(&self, fetch: &Fetch, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value> {
        Ok(self.answer(fetch, path, query, body).await?["data"].take())
    }

    /// Wie `call`, aber die ganze Antwort, bei Listen also mit `pagination`.
    pub async fn answer(&self, fetch: &Fetch, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value> {
        let mut url = Url::parse(&format!("https://{HOST}{path}")).map_err(Error::internal)?;
        if !query.is_empty() { url.query_pairs_mut().extend_pairs(query); }
        let request = match &body { Some(b) => fetch.request(Method::POST, url).json(b), None => fetch.request(Method::GET, url) };
        let (status, j) = fetch.json(HOST, request.header("x-api-key", self.0.clone()).header("accept", "application/json")).await?;
        match status {
            s if s.is_success() => Ok(j),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::bad("CurseForge lehnt den API-Schlüssel ab")),
            StatusCode::NOT_FOUND => Err(Error::bad("Bei CurseForge nicht gefunden")),
            s => Err(gateway(format!("CurseForge antwortet mit Fehler {}", s.as_u16()))),
        }
    }
}

async fn status(State(state): State<AppState>, user: User) -> Result<Json<Value>> {
    user.require_admin()?;
    let key: Option<String> = state.db.lock().query_row("SELECT key FROM curseforge WHERE user = ?1", [&user.name], |r| r.get(0)).optional()?;
    // Das Ende genügt, um ihn wiederzuerkennen. Bei kurzen Schlüsseln verriete es zu viel
    let end = key.as_deref().filter(|k| k.len() >= 20).and_then(|k| k.get(k.len() - 4..)).unwrap_or_default();
    Ok(Json(json!({ "set": key.is_some(), "end": end })))
}

async fn set(State(state): State<AppState>, user: User, Json(j): Json<Map<String, Value>>) -> Result<Json<Value>> {
    let key = j.get("key").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let what = format!("Eigenen CurseForge-Schlüssel {}", if key.is_empty() { "entfernt" } else { "hinterlegt" });
    detached(async move {
        let result = save(&state, &user, &key).await;
        audit::record_result(&state, &user.name, "", &what, result.map(|()| Json(json!({}))))
    }).await
}

async fn save(state: &AppState, user: &User, key: &str) -> Result<()> {
    user.require_admin()?;
    if key.is_empty() {
        state.db.lock().execute("DELETE FROM curseforge WHERE user = ?1", [&user.name])?;
        return Ok(());
    }
    let hash: String = state.db.lock().query_row("SELECT hash FROM users WHERE name = ?1", [&user.name], |r| r.get(0))?;
    // 432 ist Minecraft
    Key::new(key)?.call(&Fetch::new()?, "/v1/games/432", &[], None).await?;
    // Während der Prüfung kann der Benutzer seine Rechte verloren oder von anderen ein neues Passwort bekommen haben
    let n = state.db.lock().execute(
        "INSERT OR REPLACE INTO curseforge (user, key) SELECT name, ?2 FROM users WHERE name = ?1 AND role = 'admin' AND hash = ?3",
        params![user.name, key, hash],
    )?;
    if n == 1 { Ok(()) } else { Err(Error::conflict("Dein Konto wurde gerade geändert, bitte neu anmelden")) }
}

#[cfg(test)]
mod tests;
