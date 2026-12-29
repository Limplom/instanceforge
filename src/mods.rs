//! Einzelne Mods und Plugins von Modrinth. Paper lädt nur Plugins, Fabric, Forge und NeoForge nur Mods.
use crate::{
    audit,
    auth::{Access, Right},
    error::{Error, Result},
    fetch::{Fetch, Hosts, PACK_HOSTS, Sum, gateway},
    model::{Kind, State as Phase},
    modrinth::{self, slug},
    servers::{self, detached},
    state::AppState,
};
use axum::{Json, Router, extract::{Query, State}, routing::get};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

const MAX_FILE: u64 = 512 << 20;
/// Mehr Projekte zieht keine echte Installation nach sich.
const MAX_PROJECTS: usize = 100;

pub fn routes() -> Router<AppState> { Router::new().route("/api/servers/{n}/mods", get(search).post(add)) }

/// Ordner der Serverart für Erweiterungen.
fn folder(kind: Kind) -> Result<&'static str> {
    match kind {
        Kind::Paper => Ok("plugins"),
        k if modrinth::LOADERS.contains(&k) => Ok("mods"),
        _ => Err(Error::bad("Dieser Servertyp lädt weder Mods noch Plugins")),
    }
}

async fn search(State(state): State<AppState>, a: Access, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    a.require(Right::Mods)?;
    let spec = servers::spec(&state, &a.server)?;
    folder(spec.kind)?;
    let mut facets = if spec.kind == Kind::Paper { vec![vec!["project_type:plugin".into()]] } else {
        // Nur was auf dem Server reicht. Mit `all` auch, was alle Spieler ebenfalls installieren müssen. Client-Mods, die der
        // Server höchstens ergänzt (z. B. Minimaps), bringen hier in keinem Fall etwas
        let mut client = vec!["client_side:optional".into(), "client_side:unsupported".into()];
        if q.get("all").is_some_and(|v| v == "1") { client.push("server_side:required".into()); }
        vec![vec!["project_type:mod".into()], vec!["server_side:required".into(), "server_side:optional".into()], client]
    };
    facets.extend([vec![format!("categories:{}", slug(spec.kind))], vec![format!("versions:{}", spec.version)]]);
    modrinth::search(&Fetch::new()?, &q, facets).await.map(Json)
}

async fn add(State(state): State<AppState>, a: Access, Json(j): Json<Map<String, Value>>) -> Result<Json<Value>> {
    let text = |k: &str| j.get(k).and_then(Value::as_str).unwrap_or_default().chars().take(200).collect::<String>();
    let (id, title) = (text("id"), text("title"));
    let what = format!("Mod oder Plugin installiert: {}", if title.is_empty() { &id } else { &title });
    detached(async move {
        let result = match a.require(Right::Mods) { Ok(()) => install(&state, &a, &id).await, Err(e) => Err(e) };
        audit::record_result(&state, &a.user.name, &a.server, &what, result.map(|missing| Json(json!({ "missing": missing }))))
    }).await
}

/// Projekt mit allem, was es braucht, installieren. Rückgabe: was es auf Modrinth nicht passend gibt.
async fn install(state: &AppState, a: &Access, main: &str) -> Result<Vec<String>> {
    let server = a.server.as_str();
    let live = state.servers.get(server);
    if matches!(live.state(), Phase::Installing | Phase::Updating | Phase::Restoring) { return Err(Error::conflict("Server arbeitet gerade")); }
    let _files = live.files.lock().await;
    a.require(Right::Mods)?; // mehrere Aufträge warten hier aufeinander
    let spec = servers::spec(state, server)?;
    let folder = folder(spec.kind)?;
    let (dir, fetch) = (servers::dir(state, server)?, Fetch::new()?.within(servers::disk::left(state, server)));
    let (mut todo, mut seen, mut missing, mut done) = (vec![main.to_owned()], HashSet::new(), Vec::new(), Vec::new());
    while let Some(id) = todo.pop() {
        if !seen.insert(id.clone()) { continue; }
        if seen.len() > MAX_PROJECTS { return Err(gateway("Das Projekt braucht unerwartet viele weitere")); }
        let Some(version) = modrinth::versions(&fetch, &id, &[slug(spec.kind)], Some(&spec.version)).await?.into_iter().next() else {
            if id == main { return Err(Error::not_found("Keine passende Version gefunden")); }
            missing.push(modrinth::project(&fetch, &id).await?["title"].as_str().unwrap_or(&id).to_owned());
            continue;
        };
        let file = version.file(|_| true).filter(|f| valid_jar(&f.filename)).ok_or_else(|| gateway("Modrinth liefert dazu keine passende Datei"))?;
        dir.create_dir(folder)?;
        let new = dir.create(format!("{folder}/{}", file.filename))?;
        fetch.save(&file.url, Hosts::Only(PACK_HOSTS), Some(&Sum::from_hashes(&file.hashes)?), MAX_FILE, new.file()?).await?;
        done.push(new);
        for d in version.dependencies.into_iter().filter(|d| d.dependency_type == "required") {
            if let Some(id) = d.project_id { todo.push(id); } else { missing.extend(d.file_name); }
        }
    }
    // Erst wenn alles da und geprüft ist, bekommen die Dateien ihre Namen
    for new in done { new.commit()?; }
    Ok(missing)
}

fn valid_jar(name: &str) -> bool {
    name.len() <= 200 && name.ends_with(".jar") && !name.starts_with('.') && !name.contains(['/', '\\']) && !name.contains(char::is_control)
}

#[cfg(test)]
mod tests;
