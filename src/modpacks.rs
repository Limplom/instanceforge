//! Modpacks: suchen, hochladen oder per Link holen und auf einem Server einrichten.
mod index;
mod install;
mod link;
mod search;
#[cfg(test)]
mod tests;
pub use install::{forget, info, start};

use crate::{
    audit,
    auth::{Access, User},
    curseforge::Key,
    error::{Error, Result},
    fetch::{Fetch, gateway},
    files::{Room, explain},
    minecraft::label,
    model::{Kind, State as Phase},
    modrinth::{self, LOADERS, slug},
    servers::{self, detached},
    state::AppState,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Query, Request, State},
    http::{StatusCode, header::CONTENT_TYPE},
    routing::{get, post},
};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, path::{Path, PathBuf}, time::Duration};
use tokio::io::AsyncWriteExt;

const MAX_PACK: u64 = 2 << 30;
const KEEP_UPLOADS: Duration = Duration::from_secs(86_400);

pub fn routes() -> Router<AppState> {
    Router::new()
        // Die Größe zählt `receive` selbst mit
        .route("/api/modpacks", get(search).post(provide).layer(DefaultBodyLimit::disable()))
        .route("/api/modpacks/loader", get(which))
        .route("/api/servers/{n}/modpack", post(add))
}

async fn search(State(state): State<AppState>, user: User, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    user.require_admin()?;
    let wanted = q.get("loader");
    let one = LOADERS.into_iter().find(|k| wanted == Some(&slug(*k)));
    match q.get("source").map_or("", String::as_str) {
        "" | "modrinth" => {}
        "curseforge" => return search::curseforge(&Key::of(&state, &user.name)?, &Fetch::new()?, &q, one).await.map(Json),
        _ => return Err(Error::bad("Unbekannte Quelle")),
    }
    let categories = one.map_or(LOADERS.to_vec(), |k| vec![k]).into_iter().map(|k| format!("categories:{}", slug(k))).collect();
    let mut facets = vec![vec!["project_type:modpack".into()], categories, vec!["server_side:required".into(), "server_side:optional".into()]];
    if let Some(v) = q.get("version").filter(|v| !v.is_empty()) { facets.push(vec![format!("versions:{v}")]); }
    modrinth::search(&Fetch::new()?, &q, facets).await.map(Json)
}

/// Womit ein Modpack laufen wird, wenn die Suche mehrere Loader nennt.
async fn which(State(state): State<AppState>, user: User, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    user.require_admin()?;
    let choice = choose(&state, q.get("id").map_or("", String::as_str), None).await?;
    Ok(Json(json!({ "loader": slug(choice.kind) })))
}

/// Datei im Ordner `uploads`, die verschwindet, wenn sie nicht behalten wird.
struct Upload { key: String, path: PathBuf, keep: bool }
impl Upload {
    fn new(state: &AppState) -> Result<(Self, std::fs::File)> {
        let dir = state.config.data.join("uploads");
        std::fs::create_dir_all(&dir)?;
        let key = format!("{:016x}", rand::random::<u64>());
        let path = upload_path(state, &key);
        let file = std::fs::File::create_new(&path)?;
        Ok((Self { key, path, keep: false }, file))
    }
}
impl Drop for Upload { fn drop(&mut self) { if !self.keep { let _ = std::fs::remove_file(&self.path); } } }

fn upload_path(state: &AppState, key: &str) -> PathBuf { state.config.data.join("uploads").join(format!("{key}.mrpack")) }

/// Liegen gebliebene Uploads löschen.
fn clean_uploads(state: &AppState) -> Result<()> {
    let dir = match std::fs::read_dir(state.config.data.join("uploads")) { Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()), d => d? };
    for e in dir {
        let e = e?;
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t > KEEP_UPLOADS));
        if old { let _ = std::fs::remove_file(e.path()); }
    }
    Ok(())
}

/// Pack hochladen oder per Link holen, prüfen und bereitlegen.
async fn provide(State(state): State<AppState>, user: User, request: Request) -> Result<Json<Value>> {
    let form = request.headers().get(CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"multipart/form-data"));
    let mut what = if form { "Modpack hochgeladen" } else { "Modpack per Link geladen" }.to_owned();
    let result = async {
        user.require_admin()?;
        clean_uploads(&state)?;
        if form { receive(&state, &user.name, request).await } else {
            let Json(j) = Json::<Map<String, Value>>::from_request(request, &state).await.map_err(|_| Error::bad("Ungültige Anfrage"))?;
            let link = j.get("url").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
            let (s, u) = (state.clone(), user.name.clone());
            detached(async move { load(&s, &u, &link).await }).await
        }
    }.await;
    if let Ok(j) = &result { what += &format!(": {}", j["title"].as_str().unwrap_or_default()); }
    audit::record_result(&state, &user.name, "", &what, result.map(Json))
}

async fn receive(state: &AppState, user: &str, request: Request) -> Result<Value> {
    let broken = |_| Error::bad("Der Upload wurde abgebrochen");
    let mut form = crate::form::Form::from_request(request, state).await.map_err(|_| Error::bad("Ungültige Anfrage"))?;
    while let Some(mut field) = form.next().await.map_err(broken)? {
        if field.name() != Some("file") { continue; }
        let (upload, file) = Upload::new(state)?;
        let mut room = Room::new(file.try_clone()?);
        let (mut file, mut size) = (tokio::fs::File::from_std(file), 0);
        while let Some(part) = field.chunk().await.map_err(broken)? {
            size += part.len() as u64;
            if size > MAX_PACK { return Err(Error::User(StatusCode::PAYLOAD_TOO_LARGE, "Das Modpack ist zu groß".into())); }
            room.need(part.len()).map_err(explain)?;
            file.write_all(&part).await.map_err(explain)?;
        }
        file.flush().await.map_err(explain)?;
        return check(state, user, upload).await;
    }
    Err(Error::bad("Keine Datei ausgewählt"))
}

async fn load(state: &AppState, user: &str, link: &str) -> Result<Value> {
    let fetch = Fetch::new()?;
    let from = link::resolve(state, &fetch, user, link).await?;
    let (upload, file) = Upload::new(state)?;
    fetch.save(&from.url, from.hosts, from.sum.as_ref(), MAX_PACK, file).await?;
    check(state, user, upload).await
}

async fn check(state: &AppState, user: &str, mut upload: Upload) -> Result<Value> {
    let index = open(&upload.path).await?.1;
    // Ohne Schlüssel gleich absagen, nicht erst nach dem Anlegen des Servers
    if matches!(&index.files, index::Files::CurseForge(f) if !f.is_empty()) { Key::of(state, user)?; }
    upload.keep = true;
    let mut slug = String::new();
    for c in index.name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' { slug.push(c.to_ascii_lowercase()); } else if !slug.is_empty() && !slug.ends_with('-') { slug.push('-'); }
    }
    let slug = Some(slug.trim_end_matches('-')).filter(|s| !s.is_empty()).unwrap_or("modpack");
    Ok(json!({ "id": format!("upload:{}", upload.key), "title": index.name, "slug": slug, "game": index.game, "loaders": [label(index.kind)] }))
}

async fn open(path: &Path) -> Result<(crate::archive::Archive, index::Index)> {
    let file = std::fs::File::open(path).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Error::not_found("Der Upload ist abgelaufen, bitte noch einmal hochladen") } else { e.into() })?;
    tokio::task::spawn_blocking(move || index::open(file)).await.map_err(Error::internal)?
}

/// Ausgewähltes Modpack. Bei Modrinth sind Version und Art vorläufig, verbindlich ist erst das Pack selbst.
pub struct Choice { pub kind: Kind, pub game: String, source: Source }
enum Source { Upload(PathBuf), Modrinth(Box<modrinth::Version>) }

fn is_pack(f: &modrinth::File) -> bool { f.filename.ends_with(".mrpack") }
/// Neueste stabile Fassung, sonst die neueste überhaupt.
fn newest(all: Vec<modrinth::Version>) -> Option<modrinth::Version> {
    let mut packs: Vec<_> = all.into_iter().filter(|v| !v.game_versions.is_empty() && v.file(is_pack).is_some()).collect();
    if packs.is_empty() { return None; }
    Some(packs.swap_remove(packs.iter().position(|v| v.version_type == "release").unwrap_or(0)))
}

/// Modpack zu einer Nummer aus der Suche oder aus `provide`. `only` verlangt eine bestimmte Version und Art.
pub async fn choose(state: &AppState, id: &str, only: Option<(&str, Kind)>) -> Result<Choice> {
    if let Some(key) = id.strip_prefix("upload:") {
        if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(Error::bad("Unbekanntes Modpack")); }
        let path = upload_path(state, key);
        let index = open(&path).await?.1;
        return Ok(Choice { kind: index.kind, game: index.game, source: Source::Upload(path) });
    }
    if !modrinth::valid_id(id) { return Err(Error::bad("Unbekanntes Modpack")); }
    let loaders: Vec<_> = only.map_or(LOADERS.to_vec(), |o| vec![o.1]).into_iter().map(slug).collect();
    let version = newest(modrinth::versions(&Fetch::new()?, id, &loaders, only.map(|o| o.0)).await?)
        .ok_or_else(|| Error::not_found("Für dieses Modpack gibt es keine passende Version"))?;
    let kind = only.map(|o| o.1).or_else(|| LOADERS.into_iter().find(|k| version.loaders.contains(&slug(*k)))).ok_or_else(|| gateway("Modrinth nennt zu diesem Modpack keinen Loader"))?;
    let game = only.map(|o| o.0.to_owned()).or_else(|| version.game_versions.last().cloned()).unwrap_or_default();
    Ok(Choice { kind, game, source: Source::Modrinth(Box::new(version)) })
}

async fn add(State(state): State<AppState>, a: Access, Json(j): Json<Map<String, Value>>) -> Result<Json<Value>> {
    let text = |k: &str| j.get(k).and_then(Value::as_str).unwrap_or_default().chars().take(200).collect::<String>();
    let (id, title) = (text("id"), text("title"));
    let what = format!("Modpack installiert: {}", if title.is_empty() { &id } else { &title });
    detached(async move {
        let result = begin(&state, &a, &id).await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result.map(|()| Json(json!({}))))
    }).await
}

async fn begin(state: &AppState, a: &Access, id: &str) -> Result<()> {
    a.require_admin()?;
    let spec = servers::spec(state, &a.server)?;
    if !LOADERS.contains(&spec.kind) { return Err(Error::bad("Modpacks gehen nur mit Fabric, Forge oder NeoForge")); }
    // Sofort belegen, damit sich zwischen Auswahl und Installation nichts ändert
    let reserved = state.servers.get(&a.server).reserve(Phase::Installing)?;
    let choice = choose(state, id, Some((&spec.version, spec.kind))).await?;
    if (&choice.game, choice.kind) != (&spec.version, spec.kind) && install::has_world(&servers::dir(state, &a.server)?)? {
        return Err(install::mismatch(&format!("{} für Minecraft {}", label(choice.kind), choice.game), &spec));
    }
    start(state, &a.server, &a.user.name, choice, reserved);
    Ok(())
}
