//! Modpacks bei CurseForge suchen. Antwort im selben Format wie `modrinth::search`, dazu `link` für `POST /api/modpacks`.
use crate::{curseforge::Key, error::{Error, Result}, fetch::{Fetch, gateway}, minecraft::label, model::Kind, modrinth::{LOADERS, PAGE, offset, valid_id}};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Weiter blättert CurseForge nicht.
const MAX_RESULTS: u64 = 10_000;

/// Nummer eines Loaders bei CurseForge.
fn number(kind: Kind) -> u64 { match kind { Kind::Forge => 1, Kind::Fabric => 4, _ => 6 } }

/// `loader` gilt nur zusammen mit einer Version, so verlangt es CurseForge.
pub async fn curseforge(key: &Key, fetch: &Fetch, q: &HashMap<String, String>, loader: Option<Kind>) -> Result<Value> {
    let unreadable = || gateway("Die Antwort von CurseForge ist nicht lesbar");
    let text = |k: &str| q.get(k).map_or("", |v| v.trim());
    let (from, version) = (offset(q)?, text("version"));
    if from + PAGE > MAX_RESULTS { return Err(Error::bad("Ungültige Seite")); }
    let (index, size, kind) = (from.to_string(), PAGE.to_string(), loader.map(|k| number(k).to_string()));
    // 432 ist Minecraft, 4471 sind Modpacks, Sortierung 2 ist Beliebtheit
    let mut query = vec![("gameId", "432"), ("classId", "4471"), ("sortField", "2"), ("sortOrder", "desc"), ("index", &*index), ("pageSize", &*size)];
    if !text("q").is_empty() { query.push(("searchFilter", text("q"))); }
    if !version.is_empty() {
        query.push(("gameVersion", version));
        if let Some(k) = &kind { query.push(("modLoaderType", k)); }
    }
    let j = key.answer(fetch, "/v1/mods/search", &query, None).await?;
    let (found, total) = (j["data"].as_array().ok_or_else(unreadable)?, j["pagination"]["totalCount"].as_u64().ok_or_else(unreadable)?);
    let hits: Vec<_> = found.iter().filter_map(|m| hit(m, version, loader)).collect();
    let next = from + PAGE;
    Ok(json!({ "hits": hits, "total": total, "next": (!found.is_empty() && next < total && next + PAGE <= MAX_RESULTS).then_some(next) }))
}

/// Ein Treffer. `None`, wenn es für die Version keine Datei gibt.
fn hit(m: &Value, version: &str, loader: Option<Kind>) -> Option<Value> {
    let (id, slug) = (m["id"].as_u64()?, m["slug"].as_str().filter(|s| valid_id(s))?);
    let files = m["latestFilesIndexes"].as_array().map_or(&[][..], Vec::as_slice);
    let file = if version.is_empty() { m["mainFileId"].as_u64()? } else {
        // Nicht jede Datei nennt ihren Loader. Zuerst die passenden, darunter stabile vor Beta, dann die neueste
        files.iter().filter(|f| f["gameVersion"] == version).filter_map(|f| {
            let named = f["modLoader"].as_u64().filter(|n| *n != 0);
            let fits = loader.is_none_or(|k| named.is_none_or(|n| n == number(k)));
            fits.then_some((named.is_none(), f["releaseType"].as_u64().unwrap_or(9), std::cmp::Reverse(f["fileId"].as_u64()?)))
        }).min()?.2.0
    };
    let loaders: Vec<_> = LOADERS.into_iter().filter(|k| files.iter().any(|f| f["modLoader"] == number(*k))).map(label).collect();
    let blocked = m["allowModDistribution"] == false;
    Some(json!({
        "id": format!("curseforge:{id}"), "title": m["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(slug), "desc": m["summary"].as_str().unwrap_or(""),
        "icon": m["logo"]["thumbnailUrl"].as_str().filter(|u| u.starts_with("https://media.forgecdn.net/")),
        "author": m["authors"][0]["name"].as_str().unwrap_or(""), "downloads": m["downloadCount"].as_f64().unwrap_or(0.0) as u64, "slug": slug, "loaders": loaders,
        "url": format!("https://www.curseforge.com/minecraft/modpacks/{slug}"), "blocked": blocked,
        "link": (!blocked).then(|| format!("curseforge://install?addonId={id}&fileId={file}")),
    }))
}

#[cfg(test)]
#[test]
fn picks_the_matching_file() {
    let f = |v: &str, l: Value, r: u64, id: u64| json!({"gameVersion": v, "modLoader": l, "releaseType": r, "fileId": id});
    let mut m = json!({"id": 5, "slug": "p", "name": "P", "mainFileId": 1, "logo": {"thumbnailUrl": "https://evil.example/x.png"},
        "latestFilesIndexes": [f("1.21.1", json!(6), 2, 90), f("1.21.1", json!(6), 1, 80), f("1.21.1", json!(6), 1, 70), f("1.21.1", json!(4), 1, 95), f("1.20.1", json!(null), 1, 60)]});
    let link = |m: &Value, v: &str, l| hit(m, v, l).map(|h| h["link"].as_str().unwrap().rsplit('=').next().unwrap().to_owned());
    for (v, l, want) in [("", None, Some("1")), ("1.21.1", Some(Kind::Neoforge), Some("80")), ("1.21.1", Some(Kind::Fabric), Some("95")), ("1.21.1", Some(Kind::Forge), None), ("1.20.1", Some(Kind::Forge), Some("60")), ("1.19", None, None)] {
        assert_eq!(link(&m, v, l).as_deref(), want, "{v}");
    }
    let h = hit(&m, "", None).unwrap();
    assert_eq!((&h["icon"], &h["loaders"]), (&Value::Null, &json!(["Fabric", "NeoForge"])));
    m["allowModDistribution"] = false.into();
    let h = hit(&m, "", None).unwrap();
    assert_eq!((&h["blocked"], &h["link"]), (&json!(true), &Value::Null));
    m["slug"] = "../x".into();
    assert!(hit(&m, "", None).is_none());
}
