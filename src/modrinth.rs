//! Schnittstelle von Modrinth: https://docs.modrinth.com/api/
use crate::{error::{Error, Result}, fetch::{Fetch, gateway}, minecraft::label, model::Kind};
use axum::http::{Method, StatusCode};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

const HOST: &str = "api.modrinth.com";
/// Treffer je Seite.
pub const PAGE: u64 = 24;
/// Serverarten, die Mods laden.
pub const LOADERS: [Kind; 3] = [Kind::Fabric, Kind::Forge, Kind::Neoforge];

/// Name eines Loaders bei Modrinth.
pub fn slug(kind: Kind) -> String { label(kind).to_lowercase() }
/// Projektnummern landen in Adressen.
pub fn valid_id(id: &str) -> bool { (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') }

#[derive(Clone, Debug, Deserialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub version_number: String,
    #[serde(default)]
    pub version_type: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub files: Vec<File>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Dependency { pub project_id: Option<String>, pub file_name: Option<String>, pub dependency_type: String }
#[derive(Clone, Debug, Deserialize)]
pub struct File { pub url: String, pub filename: String, #[serde(default)] pub primary: bool, pub hashes: Value }

impl Version {
    /// Hauptdatei unter denen, die `want` erfüllen. Ist keine markiert, gilt die erste.
    pub fn file(&self, want: impl Fn(&File) -> bool) -> Option<&File> {
        self.files.iter().find(|f| f.primary && want(f)).or_else(|| self.files.iter().find(|f| want(f)))
    }
}

/// `None` heißt nicht gefunden.
async fn call(fetch: &Fetch, path: &str, params: &[(&str, String)], body: Option<Value>) -> Result<Option<Value>> {
    let mut url = Url::parse(&format!("https://{HOST}/v2/{path}")).map_err(Error::internal)?;
    if !params.is_empty() { url.query_pairs_mut().extend_pairs(params); }
    let request = match &body { Some(b) => fetch.request(Method::POST, url).json(b), None => fetch.request(Method::GET, url) };
    match fetch.json(HOST, request).await? {
        (s, v) if s.is_success() => Ok(Some(v)),
        (StatusCode::NOT_FOUND, _) => Ok(None),
        (s, _) => Err(gateway(format!("Modrinth antwortet mit Fehler {}", s.as_u16()))),
    }
}
fn unreadable() -> Error { gateway("Die Antwort von Modrinth ist nicht lesbar") }

/// Ab welchem Treffer die Seite beginnt.
pub fn offset(q: &HashMap<String, String>) -> Result<u64> {
    match q.get("offset").map_or("", String::as_str) { "" => Ok(0), o => Ok(o.parse::<i64>().map_err(|_| Error::bad("Ungültige Seite"))?.max(0) as u64) }
}

/// Suche. `facets`: innen „oder“, außen „und“. Antwort im Format der Oberfläche.
pub async fn search(fetch: &Fetch, q: &HashMap<String, String>, facets: Vec<Vec<String>>) -> Result<Value> {
    let get = |k: &str| q.get(k).map_or("", String::as_str);
    let offset = offset(q)?;
    let plugins = facets[0] == ["project_type:plugin"];
    let params = [("query", get("q").to_owned()), ("facets", json!(facets).to_string()), ("limit", PAGE.to_string()), ("offset", offset.to_string())];
    let j = call(fetch, "search", &params, None).await?.ok_or_else(unreadable)?;
    let (found, total) = (j["hits"].as_array().ok_or_else(unreadable)?, j["total_hits"].as_u64().ok_or_else(unreadable)?);
    let hits: Vec<_> = found.iter().filter(|h| plugins || h["server_side"] != "unsupported").map(|h| {
        let categories = h["categories"].as_array().map_or(&[][..], Vec::as_slice);
        json!({
            "id": h["project_id"], "title": h["title"], "desc": h["description"], "icon": h["icon_url"], "author": h["author"].as_str().unwrap_or(""),
            "downloads": h["downloads"].as_u64().unwrap_or(0), "slug": h["slug"].as_str().or(h["project_id"].as_str()),
            "loaders": LOADERS.iter().filter(|k| categories.contains(&slug(**k).into())).map(|k| label(*k)).collect::<Vec<_>>(),
            "both": !plugins && h["client_side"] == "required",
        })
    }).collect();
    let next = offset + PAGE;
    Ok(json!({ "hits": hits, "total": total, "next": (!found.is_empty() && next < total).then_some(next) }))
}

/// Fassungen eines Projekts, neueste zuerst. Ein unbekanntes Projekt hat keine.
pub async fn versions(fetch: &Fetch, id: &str, loaders: &[String], game: Option<&str>) -> Result<Vec<Version>> {
    if !valid_id(id) { return Err(Error::bad("Unbekanntes Projekt")); }
    let mut params = vec![("include_changelog", "false".to_owned())];
    if !loaders.is_empty() { params.push(("loaders", json!(loaders).to_string())); }
    if let Some(g) = game { params.push(("game_versions", json!([g]).to_string())); }
    match call(fetch, &format!("project/{id}/version"), &params, None).await? {
        Some(v) => serde_json::from_value(v).map_err(|_| unreadable()),
        None => Ok(Vec::new()),
    }
}

/// Angaben zu einem Projekt, u. a. `title` und `slug`. `Null`, wenn es fehlt.
pub async fn project(fetch: &Fetch, id: &str) -> Result<Value> {
    if !valid_id(id) { return Err(Error::bad("Unbekanntes Projekt")); }
    Ok(call(fetch, &format!("project/{id}"), &[], None).await?.unwrap_or_default())
}

/// Welche dieser SHA-1-Summen gehören zu Mods, die nur im Client laufen?
pub async fn client_only(fetch: &Fetch, sums: Vec<String>) -> Result<Vec<String>> {
    let found = call(fetch, "version_files", &[], Some(json!({ "hashes": sums, "algorithm": "sha1" }))).await?.ok_or_else(unreadable)?;
    let found: Vec<(String, String)> = found.as_object().ok_or_else(unreadable)?.iter().filter_map(|(sum, v)| Some((sum.clone(), v["project_id"].as_str()?.to_owned()))).collect();
    let mut ids: Vec<&String> = found.iter().map(|(_, id)| id).collect();
    ids.sort();
    ids.dedup();
    let mut client = Vec::new();
    for part in ids.chunks(100) {
        let j = call(fetch, "projects", &[("ids", json!(part).to_string())], None).await?.ok_or_else(unreadable)?;
        client.extend(j.as_array().ok_or_else(unreadable)?.iter().filter(|p| p["server_side"] == "unsupported").filter_map(|p| p["id"].as_str().map(str::to_owned)));
    }
    Ok(found.into_iter().filter(|(_, id)| client.contains(id)).map(|(sum, _)| sum).collect())
}
