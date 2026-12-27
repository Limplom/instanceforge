//! Mods für DayZ. Der Server findet unter Linux nur klein geschriebene Dateien, die meisten Mods heißen aber `Addons/Mod.pbo`.
//! Deshalb bekommt jede Mod einen Ordner `@Nummer` neben dem Server, mit denselben Dateien unter klein geschriebenen Namen.
//! Es sind harte Links: Sie brauchen keinen Platz, und SteamCMD findet seinen eigenen Ordner unverändert vor.
use super::{Entry, Part, folder, gone};
use crate::{
    error::{Error, Result},
    files::{Node, ServerDir},
    games,
    model::ServerSpec,
    servers,
    state::AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::{HashMap, HashSet}, fs::File, io::{BufRead, BufReader, Read, Seek, SeekFrom}};

const APP: u32 = 221_100;
const MAX_FILES: usize = 100_000;
/// Rahmenwerke, auf denen andere Mods aufbauen: CF, Dabs Framework, Expansion-Core. Sie stehen immer vorn.
const FRAMEWORKS: [&str; 3] = ["1559212036", "2545327648", "2291785308"];
/// Woran man in den Dateien einer Mod erkennt, dass sie eines davon braucht.
const KNOWN: [(&str, &str); 6] = [
    ("jm_cf_scripts", "CF"), ("jm_cf_defines", "CF"), ("rpc_scripts", "CF"),
    ("df_scripts", "Dabs Framework"), ("df_gui", "Dabs Framework"), ("dayzexpansion_core_scripts", "DayZ-Expansion-Core"),
];

/// Was das Panel in den Dateien einer Mod gefunden hat.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    /// Hat der Eintrag `addons/*.pbo`, also etwas zum Laden?
    ready: bool,
    /// Nur auf dem Server laden, Spieler brauchen sie nicht.
    server: bool,
    /// Bringt die Mod einen Schlüssel mit?
    signed: bool,
    note: String,
    /// Dateien in `keys/`, die das Panel für diese Mod angelegt hat.
    keys: Vec<String>,
    /// Bausteine, die in der Mod stecken, und solche, die sie voraussetzt (`CfgPatches`), klein geschrieben.
    has: Vec<String>,
    wants: Vec<String>,
}

// ---------- Oberfläche ----------

pub fn parts(e: &Entry) -> Vec<Part> {
    if !e.dayz.ready { return Vec::new(); }
    vec![Part { id: "server".into(), name: "Nur auf dem Server laden, Spieler brauchen sie nicht".into(), on: e.dayz.server }]
}

pub fn note(e: &Entry) -> String {
    let d = &e.dayz;
    if e.loaded == 0 { return String::new(); }
    if !d.ready { return "Enthält keine Mod, die der Server laden kann.".into(); }
    if !d.signed && !d.server { return "Der Autor hat keinen Schlüssel beigelegt, deshalb können Spieler damit meist nicht beitreten. Ist die Mod nur für den Server gedacht, schalte das hier ein.".into(); }
    d.note.clone()
}

/// Fehlende Rahmenwerke je Eintrag. Mit eigenen Mods im Startbefehl weiß das Panel nicht, was schon da ist, und sagt nichts.
pub fn missing(state: &AppState, spec: &ServerSpec, all: &[Entry]) -> Result<HashMap<String, Vec<String>>> {
    let has: HashSet<&String> = all.iter().filter(|e| e.loaded != 0).flat_map(|e| &e.dayz.has).collect();
    let mut out = HashMap::new();
    for e in all {
        let mut names: Vec<String> = KNOWN.iter().filter(|(k, _)| e.dayz.wants.iter().any(|w| w == k && !has.contains(w))).map(|(_, n)| (*n).to_owned()).collect();
        names.dedup();
        if !names.is_empty() { out.insert(e.id.clone(), names); }
    }
    if out.is_empty() { return Ok(out); }
    let dir = servers::dir(state, &spec.name)?;
    for key in ["mod", "servermod"] { if current(state, spec, key)?.iter().any(|m| by_hand(&dir, m, all)) { return Ok(HashMap::new()); } }
    Ok(out)
}

// ---------- Dateien ----------

fn own(id: &str) -> String { format!("@{id}") }

/// Nach dem Laden, `live.files` ist gesperrt: die Dateien an ihren Platz bringen. Rückgabe: Nummern, bei denen das nicht ging.
pub fn place(dir: &ServerDir, all: &mut [Entry]) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    let before: HashSet<String> = all.iter().flat_map(|e| e.dayz.keys.clone()).collect();
    let mut found = Vec::new();
    for (n, e) in all.iter_mut().enumerate().filter(|(_, e)| e.loaded != 0) {
        if !dir.is_dir(&folder(APP, &e.id)) { failed.push(e.id.clone()); continue; }
        let (info, keys) = mirror(dir, &e.id)?;
        e.dayz = Info { server: e.dayz.server, ..info };
        found.push((n, keys));
    }
    // Was fehlt, behält seine Schlüssel
    let mut now: HashSet<String> = all.iter().flat_map(|e| e.dayz.keys.clone()).collect();
    dir.create_dir("keys")?;
    for (n, keys) in found {
        for (name, data) in keys {
            // Heißt schon ein anderer Schlüssel so, etwa der des Grundspiels, kommt die Nummer davor
            for name in [name.clone(), format!("{}_{name}", all[n].id)] {
                let path = format!("keys/{name}");
                let mine = now.contains(&name);
                if mine || !before.contains(&name) && dir.exists(&path)? {
                    if !dir.read(&path, MAX_KEY).is_ok_and(|old| old == data) { continue; }
                    if mine && !all[n].dayz.keys.contains(&name) { all[n].dayz.keys.push(name); }
                    break;
                }
                dir.write(&path, &data)?;
                now.insert(name.clone());
                all[n].dayz.keys.push(name);
                break;
            }
        }
    }
    for key in before.difference(&now) { gone(dir.remove(&format!("keys/{key}")))?; }
    Ok(failed)
}

/// Dateien außerhalb des Workshop-Ordners löschen. Schlüssel bleiben, wenn eine andere Mod in `rest` sie auch braucht.
pub fn remove(dir: &ServerDir, e: &Entry, rest: &[Entry]) -> Result<()> {
    for key in e.dayz.keys.iter().filter(|k| !rest.iter().any(|r| r.dayz.keys.contains(k))) { gone(dir.remove(&format!("keys/{key}")))?; }
    gone(dir.remove(&own(&e.id)))
}

const MAX_KEY: u64 = 1 << 16;
type Keys = Vec<(String, Vec<u8>)>;

/// `@Nummer` neu anlegen und dabei nachsehen, was in der Mod steckt.
fn mirror(dir: &ServerDir, id: &str) -> Result<(Info, Keys)> {
    let (from, to) = (folder(APP, id), own(id));
    let new = format!("{to}.neu");
    let (mut info, mut keys, mut map, mut xml, mut count) = (Info::default(), Keys::new(), false, None::<String>, 0);
    gone(dir.remove(&new))?;
    dir.walk(&from, &mut |path, node| {
        let name = path.strip_prefix(&from).unwrap_or(path).to_string_lossy().to_lowercase();
        count += 1;
        if count > MAX_FILES { return Err(Error::bad("Zu viele Dateien")); }
        let file = match node {
            Node::Dir => return dir.create_dir(format!("{new}/{name}")),
            Node::File(f) => f,
            Node::Link(_) => return Ok(()),
        };
        // `Addons/a.pbo` neben `addons/a.pbo`: eine davon genügt
        if dir.exists(&format!("{new}/{name}"))? { return Ok(()); }
        dir.hard_link(path, format!("{new}/{name}"))?;
        let (parent, last) = name.rsplit_once('/').unwrap_or(("", &name));
        if parent == "addons" && last.ends_with(".pbo") {
            info.ready = true;
            // Was sich nicht lesen lässt, fehlt nur bei der Reihenfolge
            map |= pbo(file, &mut info).unwrap_or(false);
        } else if last.ends_with(".bikey") {
            let mut data = Vec::new();
            file.take(MAX_KEY + 1).read_to_end(&mut data)?;
            if data.len() as u64 <= MAX_KEY { info.signed = true; keys.push((last.to_owned(), data)); }
        } else if last.ends_with(".xml") {
            let at = format!("{to}/{parent}");
            if xml.as_ref().is_none_or(|x| at < *x) { xml = Some(at); }
        }
        Ok(())
    })?;
    keys.sort();
    for list in [&mut info.has, &mut info.wants] { (list.sort(), list.dedup()); }
    if map {
        info.note = "Karte: Der Server braucht dazu eine passende Mission vom Autor der Karte. Leg sie in den Ordner mpmissions und trag ihren Namen im Reiter „Config“ bei „Karte“ ein.".into();
    } else if let Some(at) = xml {
        info.note = format!("Bringt Dateien wie types.xml mit, im Ordner {}. Trag sie so in deine Mission ein, wie es der Autor beschreibt, sonst fehlen im Spiel Gegenstände.", at.trim_end_matches('/'));
    }
    gone(dir.remove(&to))?;
    dir.rename(&new, &to)?;
    Ok((info, keys))
}

// ---------- Startbefehl ----------

/// Die Ordner, die jetzt in `-mod=` oder `-servermod=` stehen, samt Vormerkungen.
fn current(state: &AppState, spec: &ServerSpec, key: &str) -> Result<Vec<String>> {
    let Some(game) = games::of(spec) else { return Ok(Vec::new()) };
    let all = games::config(&servers::dir(state, &spec.name)?, &servers::store(state, &spec.name), spec, game)?;
    let value = all.into_iter().find(|s| s.key == key).and_then(|s| s.value).unwrap_or_default();
    Ok(value.split(';').map(str::trim).filter(|m| !m.is_empty()).map(Into::into).collect())
}

/// Gehört dieser Ordner dem Benutzer? Dem Panel gehören geladene Mods aus `all`, egal in welcher
/// Schreibweise, und `@Nummer`, wenn es den Ordner nicht mehr gibt.
fn by_hand(dir: &ServerDir, name: &str, all: &[Entry]) -> bool {
    let last = name.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let id = last.strip_prefix('@').unwrap_or(last);
    !(all.iter().any(|e| e.loaded != 0 && e.id == id) || name.starts_with('@') && super::valid(id) && !dir.is_dir(name))
}

fn is_framework(e: &Entry) -> bool { FRAMEWORKS.contains(&e.id.as_str()) }

/// Rahmenwerke zuerst, sonst wie hinzugefügt. Was eine Mod nach ihren Dateien voraussetzt, steht vor ihr.
fn order(all: &[Entry]) -> Vec<&Entry> {
    fn visit<'a>(e: &'a Entry, all: &[&'a Entry], seen: &mut HashSet<&'a str>, out: &mut Vec<&'a Entry>) {
        if !seen.insert(&e.id) { return; }
        for other in all { if other.dayz.has.iter().any(|h| e.dayz.wants.binary_search(h).is_ok()) { visit(other, all, seen, out); } }
        out.push(e);
    }
    let mut ready: Vec<&Entry> = all.iter().filter(|e| e.loaded != 0 && e.dayz.ready).collect();
    ready.sort_by_key(|e| FRAMEWORKS.iter().position(|f| *f == e.id).unwrap_or(FRAMEWORKS.len()));
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for e in &ready { visit(e, &ready, &mut seen, &mut out); }
    out
}

/// Danach, ohne Sperre: in den Startbefehl eintragen, was in `all` geladen ist. Rückgabe: Ist ein Neustart nötig?
pub async fn enroll(state: &AppState, spec: &ServerSpec, all: &[Entry], stopped: bool) -> Result<bool> {
    // Der Startbefehl kann sich seit dem Beginn des Vorgangs geändert haben
    let spec = servers::spec(state, &spec.name)?;
    let dir = servers::dir(state, &spec.name)?;
    let mut values = Map::new();
    for (key, server) in [("mod", false), ("servermod", true)] {
        let mut names: Vec<&Entry> = order(all);
        names.retain(|e| e.dayz.server == server);
        // Eigene Mods stehen hinter den Rahmenwerken, die sie brauchen könnten, und vor allem anderen
        let rest = names.split_off(names.iter().rposition(|e| is_framework(e)).map_or(0, |n| n + 1));
        let ids = |list: Vec<&Entry>| list.into_iter().map(|e| own(&e.id)).collect::<Vec<_>>();
        let mine = current(state, &spec, key)?.into_iter().filter(|m| by_hand(&dir, m, all)).collect();
        values.insert(key.into(), Value::from([ids(names), mine, ids(rest)].concat().join(";")));
    }
    games::api::write(state, &spec.name, &values, stopped).await
}

/// Der Schalter „nur auf dem Server“.
pub async fn switch(state: &AppState, spec: &ServerSpec, all: &mut [Entry], id: &str, on: &[String], stopped: bool) -> Result<bool> {
    if let Some(e) = all.iter_mut().find(|e| e.id == id) { e.dayz.server = on.iter().any(|p| p == "server"); }
    enroll(state, spec, all, stopped).await
}

// ---------- PBO ----------

const MAX_ENTRIES: usize = 200_000;
const MAX_CONFIG: u32 = 1 << 20;
/// Zusammen mit `MAX_CONFIG` begrenzt das auch die Rechenzeit.
const MAX_NAMES: usize = 2_000;
const MAX_CONFIGS: usize = 1_000;
const MAX_WANTS: usize = 20_000;

/// Text bis zum Nullbyte.
fn word(from: &mut impl BufRead) -> Option<String> {
    let mut data = Vec::new();
    from.take(4096).read_until(0, &mut data).ok()?;
    (data.pop()? == 0).then(|| String::from_utf8_lossy(&data).to_lowercase())
}

/// Bausteine aus den Configs einer PBO-Datei lesen. Rückgabe: Steckt eine Karte darin? `None`, wenn die Datei anders aufgebaut ist.
/// Aufbau: Einträge aus Name, Art, drei Zahlen und Länge bis zu einem ohne Namen, dahinter alle Inhalte am Stück.
fn pbo(file: File, info: &mut Info) -> Option<bool> {
    let mut f = BufReader::new(file);
    let (mut map, mut at, mut configs) = (false, 0u64, Vec::new());
    for n in 0.. {
        if n > MAX_ENTRIES { return None; }
        let (name, mut head) = (word(&mut f)?, [0; 20]);
        f.read_exact(&mut head).ok()?;
        let number = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let (kind, size) = (number(0), number(16));
        if name.is_empty() {
            if n > 0 || kind != u32::from_le_bytes(*b"sreV") { break; }
            // Angaben zur ganzen Datei, paarweise bis zu einem leeren Namen
            while !word(&mut f)?.is_empty() { word(&mut f)?; }
            continue;
        }
        map |= name.ends_with(".wrp");
        if matches!(name.rsplit(['\\', '/']).next(), Some("config.bin" | "config.cpp")) && kind == 0 && size <= MAX_CONFIG && configs.len() < MAX_CONFIGS { configs.push((at, size)); }
        at += u64::from(size);
    }
    let start = f.stream_position().ok()?;
    for (at, size) in configs {
        let mut data = vec![0; size as usize];
        f.seek(SeekFrom::Start(start + at)).ok()?;
        f.read_exact(&mut data).ok()?;
        if data.starts_with(b"\0raP") { binary(&data, info); } else { source(&String::from_utf8_lossy(&data), info); }
    }
    Some(map)
}

/// Übersetzte Config (`config.bin`): `CfgPatches` enthält je Baustein eine Klasse mit `requiredAddons[]`.
fn binary(d: &[u8], info: &mut Info) -> Option<()> {
    for (name, at) in body(d.get(16..)?, d, &mut Vec::new())? {
        if name != "cfgpatches" { continue; }
        for (name, at) in body(d.get(at..)?, d, &mut Vec::new())? {
            if info.has.len() >= MAX_NAMES { return None; }
            info.has.push(name);
            body(d.get(at..)?, d, &mut info.wants)?;
        }
    }
    Some(())
}

/// Eine Klasse lesen, `d` beginnt bei ihr. Rückgabe: Klassen darin und wo sie stehen. `wants` bekommt den Inhalt von `requiredAddons[]`.
fn body(mut d: &[u8], all: &[u8], wants: &mut Vec<String>) -> Option<Vec<(String, usize)>> {
    let mut out = Vec::new();
    word(&mut d)?; // Vorlage
    for _ in 0..count(&mut d)? {
        match skip(&mut d, 1)?[0] {
            0 => {
                let name = word(&mut d)?;
                let at = u32::from_le_bytes(skip(&mut d, 4)?.try_into().ok()?) as usize;
                if at < all.len() { out.push((name, at)); }
            }
            1 => { let kind = skip(&mut d, 1)?[0]; word(&mut d)?; value(&mut d, kind, &mut Vec::new(), 0)?; }
            kind @ (2 | 5) => {
                if kind == 5 { skip(&mut d, 4)?; }
                if word(&mut d)? == "requiredaddons" { value(&mut d, 3, wants, 0)?; } else { value(&mut d, 3, &mut Vec::new(), 0)?; }
            }
            3 | 4 => { word(&mut d)?; }
            _ => return None,
        }
    }
    Some(out)
}
fn skip<'a>(d: &mut &'a [u8], n: usize) -> Option<&'a [u8]> { let (a, b) = d.split_at_checked(n)?; *d = b; Some(a) }
/// Zahl in Gruppen zu sieben Bit.
fn count(d: &mut &[u8]) -> Option<usize> {
    let mut n = 0;
    for i in 0..4 { let b = skip(d, 1)?[0]; n |= usize::from(b & 127) << (7 * i); if b < 128 { return Some(n); } }
    None
}
/// Wert lesen, Texte landen in `out`. 0 und 4: Text, 1 und 2: Zahl, 3: Liste, 6: große Zahl.
fn value(d: &mut &[u8], kind: u8, out: &mut Vec<String>, depth: usize) -> Option<()> {
    match kind {
        // Viele Klassen können auf dieselbe lange Liste zeigen, das füllte sonst den Speicher
        0 | 4 => { let text = word(d)?; if out.len() >= MAX_WANTS { return None; } out.push(text); }
        1 | 2 => { skip(d, 4)?; }
        6 => { skip(d, 8)?; }
        3 if depth < 20 => for _ in 0..count(d)? { let kind = skip(d, 1)?[0]; value(d, kind, out, depth + 1)?; },
        _ => return None,
    }
    Some(())
}

/// Dasselbe aus einer Config im Klartext (`config.cpp`).
fn source(text: &str, info: &mut Info) {
    let (mut rest, mut open, mut class, mut wants) = (text, Vec::<String>::new(), None::<String>, false);
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") { rest = rest.find('\n').map_or("", |n| &rest[n..]); continue; }
        if rest.starts_with("/*") { rest = rest.find("*/").map_or("", |n| &rest[n + 2..]); continue; }
        if c == '"' {
            let Some((name, after)) = rest[1..].split_once('"') else { return };
            if wants && info.wants.len() < MAX_WANTS { info.wants.push(name.to_lowercase()); }
            rest = after;
            continue;
        }
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
        let (name, after) = rest.split_at(if end == 0 { c.len_utf8() } else { end });
        rest = after;
        let patch = open.first().is_some_and(|o| o == "cfgpatches");
        match name {
            "class" => class = Some(String::new()),
            "{" => {
                let name = class.take().unwrap_or_default();
                if patch && open.len() == 1 && !name.is_empty() && info.has.len() < MAX_NAMES { info.has.push(name.clone()); }
                open.push(name);
            }
            "}" => { open.pop(); }
            ";" => (class, wants) = (None, false),
            _ if end == 0 => {}
            // Hinter dem Doppelpunkt steht nur noch die Vorlage
            _ => if let Some(class) = &mut class { if class.is_empty() { *class = name.to_lowercase(); } }
                else if patch && open.len() == 2 && name.eq_ignore_ascii_case("requiredaddons") { wants = true; }
        }
    }
}
