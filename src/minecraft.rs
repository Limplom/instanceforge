//! Alles, was nur Minecraft-Server betrifft: Versionen, Installation, server.properties, Spielerlisten.
//! Hier läuft nie fremder Code; was in den Container muss, wird als Befehl zurückgegeben.
pub mod install;
pub mod native;
pub mod players;
pub mod properties;
pub mod version_text;
pub mod versions;

use crate::{error::{Error, Result}, model::Kind, state::AppState};
use axum::{Router, http::StatusCode};
use serde_json::Value;
use std::time::Duration;

pub fn routes() -> Router<AppState> {
    Router::new()
}

/// Anzeigename der Serverart.
pub fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::Paper => "Paper",
        Kind::Vanilla => "Vanilla",
        Kind::Fabric => "Fabric",
        Kind::Forge => "Forge",
        Kind::Neoforge => "NeoForge",
        Kind::Manual => "Minecraft",
        Kind::Steam => "Steam",
        Kind::Bedrock => "Bedrock",
        Kind::Pumpkin => "Pumpkin",
    }
}

/// `1.21.4` als Zahlenfolge zum Vergleichen. Teile, die keine Zahl sind, fallen weg.
fn numbers(version: &str) -> Vec<u32> {
    version.split('.').filter_map(|x| x.parse().ok()).collect()
}

fn gateway(msg: impl Into<String>) -> Error { Error::User(StatusCode::BAD_GATEWAY, msg.into()) }

fn unreachable(url: &str, e: &dyn std::error::Error) -> Error {
    tracing::warn!("{url}: {e}");
    let host = url.split('/').nth(2).unwrap_or(url);
    gateway(format!("{host} ist nicht erreichbar, Internetverbindung prüfen"))
}

/// GET mit Zeitgrenze. 404 wird zu `None`, andere Fehlercodes zu einem Fehler.
async fn get(http: &reqwest::Client, url: &str) -> Result<Option<Vec<u8>>> {
    let res = http.get(url).timeout(Duration::from_secs(60)).send().await.map_err(|e| unreachable(url, &e))?;
    if res.status() == StatusCode::NOT_FOUND { return Ok(None); }
    let res = res.error_for_status().map_err(|e| unreachable(url, &e))?;
    Ok(Some(res.bytes().await.map_err(|e| unreachable(url, &e))?.to_vec()))
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    let body = get(http, url).await?.ok_or_else(|| Error::bad("Version nicht verfügbar"))?;
    serde_json::from_slice(&body).map_err(|e| unreachable(url, &e))
}
