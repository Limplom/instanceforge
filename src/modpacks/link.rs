//! Eingefügte Links: Seiten von Modrinth und CurseForge, `curseforge://` aus dem Browser und direkte Downloads.
use crate::{curseforge::Key, error::{Error, Result}, fetch::{Fetch, Hosts, PACK_HOSTS, Sum}, modrinth, state::AppState};
use reqwest::Url;
use serde_json::Value;

pub struct Download { pub url: String, pub hosts: Hosts, pub sum: Option<Sum> }

/// Download zu einem Link finden. `user` ist das Profil, dessen CurseForge-Schlüssel gilt.
pub async fn resolve(state: &AppState, fetch: &Fetch, user: &str, link: &str) -> Result<Download> {
    let url = Url::parse(link).ok().filter(|u| ["http", "https", "curseforge"].contains(&u.scheme()) && u.host_str().is_some())
        .ok_or_else(|| Error::bad("Bitte einen Link mit https:// oder curseforge:// angeben"))?;
    let host = url.host_str().unwrap_or_default().trim_start_matches("www.");
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    if url.scheme() == "curseforge" || host == "curseforge.com" { return curseforge(state, user, fetch, &url, &parts).await; }
    if host == "modrinth.com" { return modrinth(fetch, &parts).await; }
    Ok(Download { url: url.into(), hosts: Hosts::Public, sum: None })
}

/// Den Schlüssel erst verlangen, wenn der Link stimmt.
async fn curseforge(state: &AppState, user: &str, fetch: &Fetch, url: &Url, parts: &[&str]) -> Result<Download> {
    let digits = |s: &str| !s.is_empty() && s.len() < 20 && s.bytes().all(|b| b.is_ascii_digit());
    let incomplete = || Error::bad("Der CurseForge-Link ist unvollständig");
    let (project, file) = if url.scheme() == "curseforge" {
        let get = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()).unwrap_or_default();
        let (project, file) = (get("addonId"), get("fileId"));
        if !digits(&project) || !digits(&file) { return Err(incomplete()); }
        (project, file)
    } else {
        let ["minecraft", "modpacks", slug, rest @ ..] = parts else { return Err(Error::bad("Das ist kein Link zu einem CurseForge-Modpack")) };
        // 432 ist Minecraft, 4471 sind Modpacks
        let found = Key::of(state, user)?.call(fetch, "/v1/mods/search", &[("gameId", "432"), ("classId", "4471"), ("slug", slug)], None).await?;
        let hit = found.get(0).ok_or_else(|| Error::bad("Dieses Modpack gibt es bei CurseForge nicht"))?;
        let file = rest.iter().find(|p| digits(p)).map_or_else(|| hit["mainFileId"].to_string(), |p| (*p).to_owned());
        (hit["id"].to_string(), file)
    };
    if !digits(&project) || !digits(&file) { return Err(incomplete()); }
    let found = Key::of(state, user)?.call(fetch, &format!("/v1/mods/{project}/files/{file}"), &[], None).await?;
    let url = found["downloadUrl"].as_str().filter(|u| !u.is_empty())
        .ok_or_else(|| Error::bad("Der Autor erlaubt den Download nur auf der CurseForge-Seite. Lade die ZIP dort herunter und hier hoch"))?;
    Ok(Download { url: url.into(), hosts: Hosts::Only(PACK_HOSTS), sum: sha1(&found).map(Sum::Sha1) })
}

/// Prüfsumme einer CurseForge-Datei. Art 1 ist SHA-1.
pub fn sha1(file: &Value) -> Option<String> {
    file["hashes"].as_array()?.iter().find(|h| h["algo"] == 1)?["value"].as_str().map(str::to_ascii_lowercase)
}

async fn modrinth(fetch: &Fetch, parts: &[&str]) -> Result<Download> {
    let [_, project, rest @ ..] = parts else { return Err(Error::bad("Das ist kein Link zu einem Modrinth-Modpack")) };
    let mut all = modrinth::versions(fetch, project, &[], None).await?;
    if let [_, wanted, ..] = rest {
        let wanted = decode(wanted);
        all.retain(|v| v.id == wanted || v.version_number == wanted);
    }
    let version = super::newest(all).ok_or_else(|| Error::bad("Unter diesem Link gibt es kein Modpack"))?;
    let file = version.file(super::is_pack).ok_or_else(|| Error::bad("Unter diesem Link gibt es kein Modpack"))?;
    Ok(Download { url: file.url.clone(), hosts: Hosts::Only(PACK_HOSTS), sum: Some(Sum::from_hashes(&file.hashes)?) })
}

/// `%2B` und Ähnliches in einem Teil des Pfads auflösen.
fn decode(part: &str) -> String {
    let Ok(mut url) = Url::parse("https://x/") else { return part.into() };
    url.set_query(Some(&format!("x={}", part.replace('+', "%2B").replace('&', "%26"))));
    url.query_pairs().next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

#[cfg(test)]
#[test]
fn decoding() {
    for (a, b) in [("1.2%2Bfabric", "1.2+fabric"), ("1.2+fabric", "1.2+fabric"), ("a%20b&c=d", "a b&c=d")] { assert_eq!(decode(a), b); }
}
