//! Mods und Szenarien für Arma 3. Unter Linux findet der Server nur klein geschriebene Dateien. Umbenannt wird trotzdem
//! nichts, sonst lüde SteamCMD beim nächsten Update alles doppelt: `@<Nummer>` ist ein eigener Ordner mit klein
//! geschriebenen Verweisen auf die geladenen Dateien. Der Name ist so kurz, weil alle Mods in eine Zeile des Startbefehls müssen.
use super::{Entry, folder, gone};
use crate::{
    error::{Error, Result},
    files::{Node, ServerDir},
    games,
    model::ServerSpec,
    servers,
    state::AppState,
};
use serde_json::{Map, Value};
use std::{collections::HashSet, path::Path};

const APP: u32 = 107_410;
/// So viele Dateien darf eine Mod haben.
const MAX_FILES: usize = 20_000;
const NO_KEY: &str = "Enthält keinen Schlüssel. Spieler kommen damit nur auf den Server, wenn „Signaturen der Mods prüfen“ aus ist.";
const UNKNOWN: &str = "Das Panel erkennt darin weder eine Mod noch ein Szenario. Der Server lädt den Eintrag nicht.";
const NO_MAP: &str = "Steam nennt die Karte dieses Szenarios nicht. Leg die Datei selbst als Name.Karte.pbo in den Ordner mpmissions.";

fn own(id: &str) -> String { format!("@{id}") }
fn is_mod(dir: &ServerDir, e: &Entry) -> bool { e.loaded != 0 && dir.is_dir(&own(&e.id)) }

/// Nach dem Laden, `live.files` ist gesperrt: die Dateien an ihren Platz bringen. Rückgabe: Nummern, bei denen das nicht ging.
pub fn place(dir: &ServerDir, all: &mut [Entry]) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    for e in all.iter_mut().filter(|e| e.loaded != 0) {
        e.note = match arrange(dir, e) {
            Ok(note) => note.into(),
            Err(x) => { failed.push(e.id.clone()); servers::public(&x) }
        };
    }
    keys(dir, all)?;
    Ok(failed)
}

/// Rückgabe: Hinweis für den Benutzer.
fn arrange(dir: &ServerDir, e: &mut Entry) -> Result<&'static str> {
    clear(dir, e)?;
    e.mission.clear();
    let from = folder(APP, &e.id);
    if !dir.is_dir(&from) { return Err(Error::not_found("Die Dateien dieser Mod fehlen")); }
    let top = dir.list(&from)?;
    if top.iter().any(|f| f.dir && f.name.eq_ignore_ascii_case("addons")) { return links(dir, &from, &own(&e.id)).map(|()| ""); }
    let files: Vec<&str> = top.iter().filter(|f| !f.dir).map(|f| f.name.as_str()).filter(|n| n.to_ascii_lowercase().ends_with(".pbo") || n.ends_with("_legacy.bin")).collect();
    let [file] = files[..] else { return Ok(UNKNOWN) };
    // Steam selbst nennt den richtigen Namen, geladen heißt die Datei meist nur `…_legacy.bin`
    let Some((name, map)) = mission(&e.file).or_else(|| mission(file)) else { return Ok(NO_MAP) };
    let mut full = format!("{name}.{map}");
    if dir.exists(&format!("mpmissions/{full}.pbo"))? { full = format!("{name}_{}.{map}", e.id); }
    dir.create_dir("mpmissions")?;
    dir.link(Path::new(&format!("../{from}/{file}")), Path::new(&format!("mpmissions/{full}.pbo")))?;
    e.mission = full;
    Ok("")
}

/// `from` unter `to` mit klein geschriebenen Namen nachbilden. Verweisen aus der Mod folgt das Panel nicht.
fn links(dir: &ServerDir, from: &str, to: &str) -> Result<()> {
    let mut seen = HashSet::new();
    dir.create_dir(to)?;
    dir.walk(from, &mut |path, node| {
        let Some(rel) = path.strip_prefix(from).ok().and_then(Path::to_str).filter(|r| !r.is_empty()) else { return Ok(()) };
        let at = format!("{to}/{}", rel.to_lowercase());
        match node {
            Node::Dir => dir.create_dir(&at),
            // Zwei Dateien, die sich nur in Groß- und Kleinschreibung unterscheiden: die erste gilt
            Node::File(_) if seen.insert(at.clone()) => {
                if seen.len() > MAX_FILES { return Err(Error::bad("Die Mod hat zu viele Dateien")); }
                dir.link(&Path::new(&"../".repeat(at.matches('/').count())).join(path), Path::new(&at))
            }
            Node::File(_) | Node::Link(_) => Ok(()),
        }
    })
}

/// Name und Karte aus `[SP%2fCOOP]%20Mein%20Einsatz.Altis.pbo`. Der Name landet in Pfad und Config, deshalb bleiben nur
/// Buchstaben, Ziffern, `-` und `_`.
fn mission(file: &str) -> Option<(String, String)> {
    let end = file.len().checked_sub(4).filter(|n| file.get(*n..).is_some_and(|e| e.eq_ignore_ascii_case(".pbo")))?;
    let (name, map) = file[..end].rsplit_once('.')?;
    let safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if map.is_empty() || map.len() > 60 || !map.chars().all(safe) { return None; }
    let mut out = String::new();
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        if c == '%' { chars.nth(1); }
        if safe(c) { out.push(c); } else if !out.ends_with('_') { out.push('_'); }
    }
    let name: String = out.trim_matches('_').chars().take(100).collect();
    (!name.is_empty()).then(|| (name, map.into()))
}

/// Schlüssel aller Mods, die auch Spieler haben, nach `keys` legen. Dieselben liefern oft mehrere Mods mit. In `Entry::keys`
/// steht nur, was das Panel selbst dorthin gelegt hat: Schlüssel des Spiels und von Hand kopierte bleiben immer liegen.
pub fn keys(dir: &ServerDir, all: &mut [Entry]) -> Result<()> {
    for e in all.iter_mut() { for k in std::mem::take(&mut e.keys) { gone(dir.remove(&format!("keys/{k}")))?; } }
    dir.create_dir("keys")?;
    let mut placed = HashSet::new();
    for e in all.iter_mut().filter(|e| is_mod(dir, e)) {
        e.note.clear();
        if e.server { continue; }
        let mut found = Vec::new();
        dir.walk(&folder(APP, &e.id), &mut |path, node| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            if matches!(node, Node::File(_)) && name.ends_with(".bikey") && found.len() < 100 && let Some(path) = path.to_str() { found.push((name, dir.read(path, 1 << 16)?)); }
            Ok(())
        })?;
        if found.is_empty() { e.note = NO_KEY.into(); }
        for (mut name, data) in found {
            let old = dir.read_opt(&format!("keys/{name}"), 1 << 16)?;
            if name == "a3.bikey" || old.as_ref() == Some(&data) && !placed.contains(&name) { continue; }
            if old.is_some_and(|o| o != data) { name = format!("{}_{name}", e.id); }
            dir.write(format!("keys/{name}"), &data)?;
            placed.insert(name.clone());
            if !e.keys.contains(&name) { e.keys.push(name); }
        }
    }
    Ok(())
}

/// Dateien außerhalb des Workshop-Ordners löschen. `all`: was bleibt.
pub fn remove(dir: &ServerDir, e: &Entry, all: &mut [Entry]) -> Result<()> {
    clear(dir, e)?;
    for k in &e.keys { gone(dir.remove(&format!("keys/{k}")))?; }
    keys(dir, all)
}
fn clear(dir: &ServerDir, e: &Entry) -> Result<()> {
    gone(dir.remove(&own(&e.id)))?;
    if e.mission.is_empty() { return Ok(()); }
    let file = format!("mpmissions/{}.pbo", e.mission);
    // Hat jemand den Verweis durch eine eigene Datei ersetzt, bleibt sie. Nach einem Update zeigt er oft ins Leere
    if dir.is_file(&file) && !dir.resolve(&file)?.starts_with(folder(APP, &e.id)) { return Ok(()); }
    gone(dir.remove(&file))
}

/// Danach, ohne Sperre: In den Startbefehl eintragen, was in `all` geladen ist. Was sonst dort steht, bleibt. Rückgabe: Ist
/// ein Neustart nötig?
pub async fn enroll(state: &AppState, spec: &ServerSpec, all: &[Entry], stopped: bool) -> Result<bool> {
    let Some(game) = games::of(spec) else { return Ok(false) };
    let dir = servers::dir(state, &spec.name)?;
    // Der Startbefehl kann sich seit dem Beginn des Ladens geändert haben
    let now = games::config(&dir, &servers::store(state, &spec.name), &servers::spec(state, &spec.name)?, game)?;
    let mut values = Map::new();
    for (key, server) in [("mod", false), ("serverMod", true)] {
        let want: Vec<String> = all.iter().filter(|e| e.server == server && is_mod(&dir, e)).map(|e| own(&e.id)).collect();
        let Some(old) = now.iter().find(|s| s.key == key).map(|s| s.value.clone().unwrap_or_default()) else {
            if want.is_empty() { continue; }
            return Err(Error::bad("Das Panel versteht den Startbefehl nicht und kann die Mods dort nicht eintragen"));
        };
        // `@123` ohne Eintrag und Ordner ist eine entfernte Mod
        let ours = |m: &str| m.strip_prefix('@').is_some_and(|id| super::valid(id) && (all.iter().any(|e| e.id == id) || !dir.is_dir(m)));
        let mut list: Vec<String> = old.split(';').map(str::trim).filter(|m| !m.is_empty() && (!ours(m) || want.iter().any(|w| w == m))).map(Into::into).collect();
        for w in want { if !list.contains(&w) { list.push(w); } }
        values.insert(key.into(), Value::from(list.join(";")));
    }
    games::api::write(state, &spec.name, &values, stopped).await
}

#[cfg(test)]
pub mod tests;
