//! Thunderstore: Mods für BepInEx. Verteilt werden die Dateien nach denselben Regeln wie im Mod-Manager r2modman, denn
//! damit prüfen die Autoren ihre Pakete. Was das Panel eingebaut hat, steht samt allen Dateien in `mods.json` in
//! seinem eigenen Datenordner. Nur diese Dateien ersetzt und löscht es, alles andere gehört dem Benutzer.
use super::{Change, Item};
use crate::{
    auth::{Access, Right},
    archive::{Archive, Limits},
    error::{Error, Result},
    fetch::{Fetch, Hosts, gateway},
    files::{Node, ServerDir},
    model::{ServerSpec, State as Phase},
    servers,
    state::AppState,
};
use axum::http::StatusCode;
use futures_util::{StreamExt, TryStreamExt};
use index::{Index, Package, blocking};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, fs::File, path::Path};

mod index;

const HOSTS: &[&str] = &["thunderstore.io", "ccdn.thunderstore.io", "gcdn.thunderstore.io"];
/// Der Lader selbst. Jede Mod braucht ihn, auch wenn ihr Autor ihn nicht nennt.
const PACK: &str = "denikson-BepInExPack_Valheim";
const PACK_FOLDER: &str = "BepInExPack_Valheim/";
/// Programme für den eigenen Rechner, die auch im Verzeichnis stehen. Manche Modpacks nennen sie als Abhängigkeit.
const TOOLS: &[&str] = &["ebkr-r2modman", "Kesomannen-GaleModManager"];
const PAGE: usize = 20;
/// Die größten Modpacks bringen knapp 300 Pakete mit.
const MAX_PACKAGES: usize = 600;
const MAX_FILE: u64 = 1 << 30;
const MAX_TOTAL: u64 = 6 << 30;
const LIMITS: Limits = Limits { entries: 50_000, bytes: 4 << 30 };
const RECORD: &str = "mods.json";
/// Hier wird entpackt, erst danach kommt alles an seinen Platz.
const STAGE: &str = ".instanceforge-mods";

fn valid_id(id: &str) -> bool {
    id.len() <= 200 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') && !id.starts_with('-') && id.rsplit_once('-').is_some_and(|(_, name)| !name.is_empty())
}
fn valid_version(v: &str) -> bool { v.len() <= 40 && numbers(v).is_some() }
fn numbers(v: &str) -> Option<Vec<u64>> { v.split('.').map(|n| n.parse().ok()).collect() }
fn newer(a: &str, b: &str) -> bool { numbers(a) > numbers(b) }

fn split(id: &str) -> (&str, &str) { id.rsplit_once('-').unwrap_or(("", id)) }
fn title(id: &str) -> String { split(id).1.replace('_', " ") }
fn titles<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> { ids.into_iter().map(title).collect() }
fn page(community: &str, id: &str) -> String { let (author, name) = split(id); format!("https://thunderstore.io/c/{community}/p/{author}/{name}/") }

/// Ein eingebautes Paket. Ohne `version` ist sein Einbau abgebrochen.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    version: String,
    /// Ausdrücklich gewählt, nicht nur als Abhängigkeit mitgekommen.
    chosen: bool,
    icon: String,
    needs: Vec<String>,
    files: Vec<String>,
}
type Record = BTreeMap<String, Entry>;

impl Entry {
    /// Der Benutzer oder ein altes Backup kann Dateien entfernt haben.
    fn missing(&self, dir: &ServerDir) -> bool { self.version.is_empty() || self.files.iter().any(|f| is_dll(f) && !dir.is_file(f)) }
}
fn is_dll(name: &str) -> bool { name.to_ascii_lowercase().ends_with(".dll") }

fn load(store: &Path) -> Result<Record> {
    match std::fs::read(store.join(RECORD)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Record::new()),
        r => serde_json::from_slice(&r?).map_err(Error::internal),
    }
}
fn save(store: &Path, record: &Record) -> Result<()> {
    std::fs::create_dir_all(store)?;
    ServerDir::open(store)?.write(RECORD, &serde_json::to_vec(record).map_err(Error::internal)?)
}

pub async fn list(state: &AppState, spec: &ServerSpec, community: &str) -> Result<Vec<Item>> {
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    let record = blocking(move || Ok(load(&store)?.into_iter().map(|(id, e)| { let missing = e.missing(&dir); (id, (e, missing)) }).collect::<BTreeMap<_, _>>())).await?;
    if record.is_empty() { return Ok(Vec::new()); }
    let index = index::of(state, community).soon().await;
    let mut items: Vec<Item> = record.iter().map(|(id, (e, missing))| Item { note: String::new(),
        title: title(id), author: split(id).0.into(), url: page(community, id), icon: e.icon.clone(), version: e.version.clone(),
        update: index.as_ref().is_some_and(|i| i.update(id, &e.version)),
        missing: *missing,
        needs: titles(e.needs.iter().map(String::as_str).filter(|n| !record.contains_key(*n))),
        parts: Vec::new(),
        id: id.clone(),
    }).collect();
    items.sort_by_key(|i| i.title.to_lowercase());
    Ok(items)
}

pub async fn search(state: &AppState, community: &str, text: &str, offset: usize) -> Result<Value> {
    let directory = index::of(state, community);
    let index = match directory.quick() { Some(i) => i, None => directory.fresh().await? };
    let (hits, total) = find(&index, text, offset);
    let hits: Vec<_> = hits.into_iter().map(|p| json!({
        "id": p.id, "title": title(&p.id), "icon": p.icon, "author": split(&p.id).0, "url": page(community, &p.id), "desc": p.desc, "downloads": p.downloads, "players": p.client,
    })).collect();
    let next = offset.saturating_add(PAGE);
    Ok(json!({ "hits": hits, "total": total, "next": (next < total).then_some(next) }))
}

/// Treffer im Namen zuerst, dann nach Downloads. Rückgabe: eine Seite und die Zahl aller Treffer.
fn find<'a>(index: &'a Index, text: &str, offset: usize) -> (Vec<&'a Package>, usize) {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    let squash = |s: &str| s.replace(['_', '-', ' '], "");
    let mut found: Vec<(u8, &Package)> = index.all.iter().filter(|p| {
        // Mods nur für den Client bringen auf einem Server nichts. Ohne jede Kennzeichnung bleiben sie sichtbar
        !p.hidden && (p.server || !p.client) && *p.id != *PACK && !TOOLS.contains(&&*p.id)
    }).filter_map(|p| {
        if words.is_empty() { return Some((0, p)); }
        let id = p.id.to_lowercase();
        let (author, name) = split(&id);
        let short = squash(name);
        if short == squash(&text) { return Some((0, p)); }
        let in_name = |w: &str| name.contains(w) || short.contains(w);
        if words.iter().all(|w| in_name(w)) { return Some((1, p)); }
        let desc = p.desc.to_lowercase();
        words.iter().all(|w| in_name(w) || author.contains(w) || desc.contains(w)).then_some((2, p))
    }).collect();
    found.sort_by_key(|f| f.0); // behält sonst die Reihenfolge
    (found.iter().skip(offset).take(PAGE).map(|f| f.1).collect(), found.len())
}

pub async fn change(state: &AppState, spec: &ServerSpec, community: &str, a: &Access, change: Change) -> Result<Value> {
    if let Change::Add { id, .. } | Change::Remove { id, .. } = &change && !valid_id(id) { return Err(Error::bad("Unbekannte Mod")); }
    let live = state.servers.get(&spec.name);
    let idle = || if matches!(live.state(), Phase::Installing | Phase::Updating | Phase::Restoring) { Err(Error::conflict("Server arbeitet gerade")) } else { Ok(()) };
    idle()?;
    let _files = live.files.lock().await;
    idle()?;
    a.require(Right::Mods)?; // mehrere Aufträge warten hier aufeinander
    let store = servers::store(state, &spec.name);
    let missing = match change {
        Change::Remove { id, .. } => { remove(state, spec, id).await?; Vec::new() }
        Change::Add { id, .. } if TOOLS.contains(&&*id) => return Err(Error::bad("Das ist ein Programm für den eigenen Rechner, keine Mod")),
        Change::Add { id, .. } => {
            let index = index::of(state, community).fresh().await?;
            if index.get(&id).is_none() { return Err(Error::not_found("Diese Mod gibt es auf Thunderstore nicht")); }
            install(state, spec, &index, vec![id.clone()], Some(id)).await?
        }
        Change::Update => {
            let chosen: Vec<_> = load(&store)?.into_iter().filter(|(_, e)| e.chosen).map(|(id, _)| id).collect();
            if chosen.is_empty() && !load(&store)?.contains_key(PACK) { Vec::new() }
            else { install(state, spec, &*index::of(state, community).fresh().await?, chosen, None).await? }
        }
        Change::Parts { .. } => return Err(Error::bad("Diese Mods haben keine einzelnen Teile")),
    };
    Ok(json!({ "restart": live.state() != Phase::Stopped, "missing": missing }))
}

/// Die Pakete mit allem, was sie brauchen, auf den neuesten Stand bringen. Rückgabe: was es nicht gibt.
async fn install(state: &AppState, spec: &ServerSpec, index: &Index, mut todo: Vec<String>, choose: Option<String>) -> Result<Vec<String>> {
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    let mut record = load(&store)?;
    let (mut seen, mut missing, mut get) = (HashSet::new(), BTreeSet::new(), Vec::new());
    todo.push(PACK.into());
    while let Some(id) = todo.pop() {
        if TOOLS.contains(&&*id) || !seen.insert(id.clone()) { continue; }
        if seen.len() > MAX_PACKAGES { return Err(Error::bad("Das Paket braucht zu viele weitere")); }
        let have = record.get(&id);
        let Some(p) = index.get(&id) else {
            match have { Some(e) => todo.extend(e.needs.clone()), None => { missing.insert(title(&id)); } }
            continue;
        };
        if have.is_none_or(|e| newer(&p.version, &e.version) || e.missing(&dir)) {
            get.push(p);
            todo.extend(p.needs().map(str::to_owned));
        } else {
            todo.extend(have.into_iter().flat_map(|e| e.needs.clone()));
        }
    }
    if get.iter().fold(0u64, |n, p| n.saturating_add(p.size)) > MAX_TOTAL { return Err(Error::bad(format!("Das Paket ist samt Abhängigkeiten größer als {} GB", MAX_TOTAL >> 30))); }

    std::fs::create_dir_all(&store)?;
    let (temp, fetch) = (ServerDir::open(&store)?, Fetch::new()?.within(crate::servers::disk::left(state, &spec.name)));
    let mut loads = Vec::new();
    for (i, p) in get.into_iter().enumerate() { loads.push(download(&fetch, &temp, i, p)); }
    let new: Vec<New> = futures_util::stream::iter(loads).buffer_unordered(4).try_collect().await?;
    blocking(move || {
        let result = build(&dir, &store, &mut record, new);
        if let Err(e) = unstage(&dir) { tracing::warn!("{STAGE} nicht gelöscht: {e}"); }
        result?;
        if let Some(e) = choose.and_then(|id| record.get_mut(&id)) { e.chosen = true; }
        clean(&dir, &store, &mut record)
    }).await?;
    Ok(missing.into_iter().collect())
}

/// Geladenes, noch nicht eingebautes Paket.
struct New { id: String, entry: Entry, zip: File }

async fn download(fetch: &Fetch, temp: &ServerDir, number: usize, p: &Package) -> Result<New> {
    let name = format!("mod-{number}.zip");
    let new = temp.create(&name)?;
    let (author, short) = split(&p.id);
    let url = format!("https://thunderstore.io/package/download/{author}/{short}/{}/", p.version);
    let about = |e| match e { Error::User(code, m) => Error::User(code, format!("{}: {m}", title(&p.id))), e => e };
    let size = fetch.save(&url, Hosts::Only(HOSTS), None, MAX_FILE, new.file()?).await.map_err(about)?;
    // Prüfsummen nennt Thunderstore nicht
    if p.size > 0 && size != p.size { return Err(about(gateway("Die geladene Datei ist unvollständig"))); }
    new.commit_later()?;
    let zip = temp.open_file(&name);
    temp.remove(&name)?; // bleibt lesbar, solange sie offen ist, und danach nichts übrig
    Ok(New { id: p.id.to_string(), entry: Entry { version: p.version.to_string(), chosen: false, icon: p.icon.to_string(), needs: p.needs().filter(|n| !TOOLS.contains(n)).map(str::to_owned).collect(), files: Vec::new() }, zip: zip? })
}

/// Einzeln, weil `ServerDir::remove` an einem Ordner mit sehr vielen Unterordnern scheitern kann.
fn unstage(dir: &ServerDir) -> Result<()> {
    if !dir.exists(STAGE)? { return Ok(()); }
    if dir.is_dir(STAGE) { for e in dir.list(STAGE)? { dir.remove(&format!("{STAGE}/{}", e.name))?; } }
    dir.remove(STAGE)
}

/// Erst alles neben den Mods entpacken, das prüft auch die Archive. Dann verschieben.
fn build(dir: &ServerDir, store: &Path, record: &mut Record, new: Vec<New>) -> Result<()> {
    unstage(dir)?;
    if new.is_empty() { return Ok(()); }
    dir.create_dir(STAGE)?;
    let mut ready = Vec::new();
    for (i, New { id, mut entry, zip }) in new.into_iter().enumerate() {
        let about = |e| match e { Error::User(code, m) => Error::User(code, format!("{}: {m}", title(&id))), e => e };
        let mut zip = Archive::open(zip, LIMITS).map_err(about)?;
        let places = places(&id, zip.names());
        if id == PACK && places.is_empty() { return Err(about(gateway("Das Paket ist anders aufgebaut als erwartet"))); }
        zip.unpack(dir, |name| places.get(name).map(|to| format!("{STAGE}/{i}/{to}"))).map_err(about)?;
        // Configs gehören ab dem ersten Start dem Benutzer
        let (configs, files): (Vec<_>, Vec<_>) = places.into_values().collect::<BTreeSet<_>>().into_iter().partition(|p| p.starts_with("BepInEx/config/"));
        entry.files = files;
        ready.push((i, id, entry, configs));
    }
    // Bricht das Verschieben ab, sind so trotzdem alle Dateien bekannt
    for (_, id, entry, _) in &ready {
        let e = record.entry(id.clone()).or_default();
        e.files = e.files.iter().chain(&entry.files).cloned().collect::<BTreeSet<_>>().into_iter().collect();
    }
    save(store, record)?;
    for (i, id, mut entry, configs) in ready {
        for file in entry.files.iter().chain(&configs) {
            if file.starts_with("BepInEx/config/") && dir.exists(file)? { continue; }
            if let Some((parent, _)) = file.rsplit_once('/') { dir.create_dir(parent)?; }
            dir.rename(&format!("{STAGE}/{i}/{file}"), file)?;
        }
        let old = record.remove(&id).unwrap_or_default();
        let now: HashSet<&String> = entry.files.iter().collect();
        delete(dir, old.files.iter().filter(|f| !now.contains(f)))?;
        entry.chosen = old.chosen;
        record.insert(id, entry);
    }
    dir.sync()?;
    save(store, record)
}

/// Wohin die Dateien eines Pakets gehören. Wie bei r2modman zählt der erste Ordner mit einem dieser Namen, in jeder
/// Tiefe und Schreibweise. Alles andere kommt ohne seine Ordner zu den Plugins.
fn places<'a>(id: &str, names: impl Iterator<Item = &'a str>) -> HashMap<String, String> {
    if id == PACK { return names.filter_map(|n| Some((n.to_owned(), n.strip_prefix(PACK_FOLDER)?.to_owned()))).collect(); }
    let mut used = HashSet::new();
    names.map(|name| {
        let parts: Vec<&str> = name.split('/').collect();
        let (folders, file) = parts.split_at(parts.len() - 1);
        let hit = folders.iter().enumerate().find_map(|(i, f)| ["plugins", "patchers", "monomod", "core", "config"].into_iter().find(|k| f.eq_ignore_ascii_case(k)).map(|k| (i, k)));
        let mut to = match hit {
            Some((i, "config")) => format!("BepInEx/config/{}", parts[i + 1..].join("/")),
            Some((i, kind)) => format!("BepInEx/{kind}/{id}/{}", parts[i + 1..].join("/")),
            None => format!("BepInEx/plugins/{id}/{}", file[0]),
        };
        // Gleiche Namen aus verschiedenen Ordnern sollen sich nicht überschreiben
        if hit.is_none() && used.contains(&to) { to = format!("BepInEx/plugins/{id}/{name}"); }
        used.insert(to.clone());
        (name.to_owned(), to)
    }).collect()
}

/// Dateien löschen und Ordner, die dadurch leer sind.
fn delete<'a>(dir: &ServerDir, files: impl IntoIterator<Item = &'a String>) -> Result<()> {
    let mut folders = BTreeSet::new();
    for file in files {
        if dir.exists(file).unwrap_or(false) && !dir.is_dir(file) { dir.remove(file)?; }
        folders.extend(file.match_indices('/').map(|(i, _)| &file[..i]));
    }
    // Unterordner stehen in der Reihenfolge hinter ihren Eltern
    for f in folders.into_iter().rev() {
        if dir.list(f).is_ok_and(|l| l.is_empty()) { dir.remove(f)?; }
    }
    Ok(())
}

/// Was die gewählten Pakete brauchen, sie selbst eingeschlossen. `without` zählt nicht als gewählt, und was nur
/// darüber erreichbar ist, fehlt.
fn needed<'a>(record: &'a Record, without: Option<&str>) -> HashSet<&'a str> {
    let mut todo: Vec<&str> = record.iter().filter(|(id, e)| e.chosen && Some(id.as_str()) != without).map(|(id, _)| id.as_str()).collect();
    let mut seen = HashSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) || Some(id) == without { continue; }
        todo.extend(record.get(id).into_iter().flat_map(|e| &e.needs).map(String::as_str));
    }
    seen
}

/// Liegen Mods da, die nicht vom Panel stammen?
fn own_mods(dir: &ServerDir, record: &Record) -> Result<bool> {
    let known: HashSet<&str> = record.values().flat_map(|e| &e.files).map(String::as_str).collect();
    let mut found = false;
    for folder in ["BepInEx/plugins", "BepInEx/patchers", "BepInEx/monomod"] {
        dir.walk(folder, &mut |path, node| {
            let path = path.to_string_lossy();
            found |= !matches!(node, Node::Dir) && is_dll(&path) && !known.contains(&*path);
            Ok(())
        })?;
    }
    Ok(found)
}

/// Abhängigkeiten löschen, die niemand mehr braucht, BepInEx erst nach der letzten Mod. Speichert `record`.
fn clean(dir: &ServerDir, store: &Path, record: &mut Record) -> Result<()> {
    let needed = needed(record, None);
    let mut gone: Vec<String> = record.keys().filter(|id| !needed.contains(id.as_str()) && *id != PACK).cloned().collect();
    if gone.len() + 1 == record.len() && record.get(PACK).is_some_and(|p| !p.chosen) && !own_mods(dir, record)? { gone.push(PACK.into()); }
    for id in gone {
        if let Some(e) = record.get(&id) { delete(dir, &e.files)?; }
        record.remove(&id);
    }
    save(store, record)
}

async fn remove(state: &AppState, spec: &ServerSpec, id: String) -> Result<()> {
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    blocking(move || {
        let mut record = load(&store)?;
        if !record.contains_key(&id) { return Err(Error::not_found("Diese Mod ist nicht installiert")); }
        let needed = needed(&record, Some(&id));
        let users: Vec<String> = record.iter().filter(|(other, e)| **other != id && needed.contains(other.as_str()) && (id == PACK || e.needs.contains(&id))).map(|(other, _)| title(other)).collect();
        if !users.is_empty() {
            let more = if users.len() > 5 { format!(" und {} weitere", users.len() - 5) } else { String::new() };
            return Err(Error::User(StatusCode::CONFLICT, format!("{} wird noch gebraucht von: {}{more}", title(&id), users[..users.len().min(5)].join(", "))));
        }
        if id == PACK && own_mods(&dir, &record)? { return Err(Error::conflict("In BepInEx liegen noch Mods, die du selbst hochgeladen hast")); }
        if let Some(e) = record.get_mut(&id) { e.chosen = false; }
        clean(&dir, &store, &mut record)
    }).await
}

#[cfg(test)]
mod tests;
