//! Plugins von uMod für Rust und ihr Lader Oxide. Plugins sind Quelltexte in `oxide/plugins`, Oxide lädt sie im laufenden
//! Betrieb nach. Oxide selbst ersetzt Dateien des Spiels, das geht nur bei gestopptem Server: `settle` richtet es vor jedem
//! Start ein, wenn es gebraucht wird oder ein Update von Steam es überschrieben hat, und nimmt es nach dem letzten Plugin
//! wieder weg. Die ersetzten Dateien liegen so lange im Datenordner des Panels.
use super::{Change, Item};
use crate::{
    auth::{Access, Right},
    archive::{Archive, Limits},
    error::{Error, Result},
    fetch::{Fetch, Hosts, Sum, gateway, hex},
    files::ServerDir,
    model::{ServerSpec, State as Phase},
    servers::{self, Live},
    state::AppState,
};
use axum::http::{Method, StatusCode};
use futures_util::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::Digest;
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, path::{Path, PathBuf}, sync::{LazyLock, Mutex}, time::{Duration, Instant}};

const HOST: &str = "umod.org";
const GITHUB: &str = "api.github.com";
const OXIDE_HOSTS: &[&str] = &["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"];
const OXIDE_ZIP: &str = "Oxide.Rust-linux.zip";
/// Eintrag für Oxide in der Liste. Der Punkt kommt in Namen von Plugins nicht vor.
const OXIDE: &str = "Oxide.Rust";
const RECORD: &str = "umod.json";
/// Ersetzte Dateien des Spiels, im Datenordner des Panels.
const ORIGINALS: &str = "oxide";
const PLUGINS: &str = "oxide/plugins";
const LOGS: &str = "oxide/logs";
const MAX_LOG: u64 = 32 << 20;
const MANAGED: &str = "RustDedicated_Data/Managed/";
const GAME: &str = "RustDedicated_Data/Managed/Assembly-CSharp.dll";
/// Übersetzt die Plugins. Oxide lädt es im Server selbst nach, 130 MB.
const COMPILER: &str = "Oxide.Compiler";
/// So viele Treffer liefert uMod je Seite.
const PAGE: usize = 10;
const MAX_PLUGINS: usize = 500;
const MAX_SOURCE: u64 = 8 << 20;
const MAX_DLL: u64 = 128 << 20;
const MAX_OXIDE: u64 = 128 << 20;
const LIMITS: Limits = Limits { entries: 1000, bytes: 512 << 20 };
/// So lange darf das Laden von Oxide (13 MB) einen Start aufhalten.
const PATIENCE: Duration = Duration::from_secs(900);
const HOUR: Duration = Duration::from_secs(3600);
const MINUTE: Duration = Duration::from_secs(60);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    plugins: BTreeMap<String, Plugin>,
    oxide: Option<Oxide>,
    /// Warum Oxide gerade nicht läuft.
    note: String,
    /// Beim nächsten Start nach einem neuen Oxide sehen, auch wenn der Server sich nicht selbst aktualisiert.
    renew: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Plugin {
    title: String, author: String, icon: String, url: String, version: String,
    /// Ausdrücklich gewählt, nicht nur als Abhängigkeit mitgekommen.
    chosen: bool,
    needs: Vec<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Oxide {
    version: String,
    /// Prüfsummen jeder Datei. Mitten im Einbau zählt auch die vorige Fassung, danach gibt es nur eine.
    files: BTreeMap<String, Vec<String>>,
    /// Lag schon vorher da: Die Originale kennt das Panel nicht, also bleibt Oxide auch ohne Plugins.
    own: bool,
}

impl Record {
    fn load(store: &Path) -> Result<Self> {
        match std::fs::read(store.join(RECORD)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            r => serde_json::from_slice(&r?).map_err(Error::internal),
        }
    }
    fn save(&self, store: &Path) -> Result<()> {
        std::fs::create_dir_all(store)?;
        ServerDir::open(store)?.write(RECORD, &serde_json::to_vec(self).map_err(Error::internal)?)
    }
    fn users(&self, name: &str) -> Vec<&str> { self.plugins.iter().filter(|(_, p)| p.needs.iter().any(|n| n == name)).map(|(n, _)| n.as_str()).collect() }
    /// Alles, wofür der Server Oxide braucht, auch selbst hochgeladene Plugins.
    fn wanted(&self, dir: &ServerDir) -> Vec<String> {
        let own = dir.list(PLUGINS).unwrap_or_default().into_iter().filter(|e| !e.dir).filter_map(|e| e.name.strip_suffix(".cs").map(str::to_owned));
        self.plugins.keys().cloned().chain(own).collect::<BTreeSet<_>>().into_iter().collect()
    }
}

/// So heißt die Klasse im Quelltext, und so muss auch die Datei heißen.
fn valid(name: &str) -> bool { name.len() <= 100 && name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') }
fn file(name: &str) -> String { format!("{PLUGINS}/{name}.cs") }
fn sha1(data: &[u8]) -> String { hex(&sha1::Sha1::digest(data)) }
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> { tokio::task::spawn_blocking(work).await.map_err(Error::internal)? }

// ---------- uMod ----------

type Answers = HashMap<(PathBuf, String), (Instant, Value)>;
static ANSWERS: LazyLock<Mutex<Answers>> = LazyLock::new(Default::default);

/// Anfragen merken, damit uMod und GitHub nicht bei jedem Blick auf die Seite gefragt werden. `Null`: gibt es nicht.
async fn ask(state: &AppState, host: &str, url: Url, age: Duration) -> Result<Value> {
    let key = (state.config.data.clone(), url.to_string());
    if let Some((time, j)) = ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).get(&key) && time.elapsed() < age { return Ok(j.clone()); }
    let fetch = Fetch::new()?;
    let (status, j) = fetch.json(host, fetch.request(Method::GET, url)).await?;
    if !status.is_success() && status != StatusCode::NOT_FOUND { return Err(gateway(format!("{host} antwortet mit Fehler {}", status.as_u16()))); }
    let mut all = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() > 1000 { all.clear(); }
    all.insert(key, (Instant::now(), j.clone()));
    Ok(j)
}

struct Info { name: String, title: String, author: String, icon: String, url: String, version: String, sum: String }

/// `None`: nicht für Rust oder nicht frei zu laden.
fn info(j: &Value) -> Option<Info> {
    let text = |k: &str| j[k].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(300).collect::<String>();
    let link = |k: &str, start: &str| Some(text(k)).filter(|u| u.starts_with(start)).unwrap_or_default();
    let i = Info { name: text("name"), title: text("title"), author: text("author"), icon: link("icon_url", "https://"), url: link("url", "https://umod.org/"),
        version: text("latest_release_version"), sum: text("latest_release_version_checksum").to_ascii_lowercase() };
    let rust = j["games_detail"].as_array().is_some_and(|g| g.iter().any(|g| g["slug"] == "rust" || g["slug"] == "universal"));
    (rust && j["distribution"] == "download" && valid(&i.name) && !i.version.is_empty() && i.sum.len() == 40).then_some(i)
}

async fn look(state: &AppState, name: &str, age: Duration) -> Result<Option<Info>> {
    let url = Url::parse(&format!("https://{HOST}/plugins/{name}.json")).map_err(Error::internal)?;
    Ok(info(&ask(state, HOST, url, age).await?).filter(|i| i.name == name))
}

pub async fn search(state: &AppState, text: &str, offset: usize) -> Result<Value> {
    let (text, page) = (text.trim().chars().take(100).collect::<String>(), offset / PAGE + 1);
    let url = Url::parse_with_params(&format!("https://{HOST}/plugins/search.json"), [("query", text.as_str()), ("page", &page.to_string()), ("sort", "downloads"), ("sortdir", "desc"), ("categories[]", "rust")]).map_err(Error::internal)?;
    let j = ask(state, HOST, url, 5 * MINUTE).await?;
    let hits: Vec<_> = j["data"].as_array().into_iter().flatten().filter_map(|d| info(d).map(|i| json!({
        "id": i.name, "title": i.title, "icon": i.icon, "author": i.author, "url": i.url, "desc": d["description"].as_str().unwrap_or_default(), "downloads": d["downloads"].as_u64().unwrap_or(0),
    }))).collect();
    let more = j["last_page"].as_u64().is_some_and(|last| (page as u64) < last);
    Ok(json!({ "hits": hits, "total": j["total"].as_u64().unwrap_or(0), "next": more.then_some(page * PAGE) }))
}

/// `// Requires: Name` vor dem eigentlichen Quelltext, so wie Oxide es liest. Ohne diese Plugins übersetzt es das Plugin nicht.
fn requires(source: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(source);
    let mut all: Vec<String> = text.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).take_while(|l| !l.starts_with("namespace")).filter_map(|l| {
        let l = l.strip_prefix("//")?.trim_start();
        let name = l.get(..9).filter(|k| k.eq_ignore_ascii_case("requires:")).map(|_| l[9..].trim())?;
        let name = name.strip_suffix(".cs").unwrap_or(name);
        valid(name).then(|| name.to_owned())
    }).collect();
    (all.sort(), all.dedup());
    all
}

/// Plugins, die Oxide zuletzt nicht übersetzen konnte, mit dem Grund aus seinem Protokoll. Meist passen sie nicht zur Fassung von Rust.
fn broken(dir: &ServerDir) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let newest = dir.list(LOGS).unwrap_or_default().into_iter().rfind(|e| e.name.starts_with("oxide_") && e.name.ends_with(".txt"));
    let Some(text) = newest.and_then(|e| dir.read(&format!("{LOGS}/{}", e.name), MAX_LOG).ok()) else { return out };
    for line in String::from_utf8_lossy(&text).lines() {
        if let Some((name, why)) = line.split_once("[Error] Error while compiling ").and_then(|(_, l)| l.split_once(':')) {
            out.insert(name.to_owned(), why.trim().chars().filter(|c| !c.is_control()).take(200).collect());
        } else if line.contains(" compiled successfully in ") {
            for name in line.split([' ', ',']) { out.remove(name); }
        }
    }
    out
}

// ---------- Vorgänge ----------

pub async fn list(state: &AppState, spec: &ServerSpec) -> Result<Vec<Item>> {
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    let (record, intact, gone, mut broken) = blocking(move || {
        let r = Record::load(&store)?;
        let intact = r.oxide.as_ref().is_some_and(|o| intact(&dir, o));
        let gone: HashSet<String> = r.plugins.iter().flat_map(|(n, p)| p.needs.iter().chain([n])).filter(|n| !dir.is_file(&file(n))).cloned().collect();
        Ok((r, intact, gone, broken(&dir)))
    }).await?;
    if record.plugins.is_empty() && record.oxide.is_none() { return Ok(Vec::new()); }
    // Antwortet uMod langsam, kommt der Rest beim nächsten Mal
    let new = Mutex::new(HashMap::new());
    let oxide = async { newest(state, HOUR).await.ok().map(|o| o.version) };
    let mut looks = Vec::new();
    for n in record.plugins.keys() {
        let new = &new;
        looks.push(async move { if let Ok(Some(i)) = look(state, n, HOUR).await { new.lock().unwrap_or_else(|e| e.into_inner()).insert(n.clone(), i.version); } });
    }
    let looks = futures_util::stream::iter(looks).buffer_unordered(4).collect::<Vec<()>>();
    let latest = tokio::join!(tokio::time::timeout(Duration::from_secs(5), oxide), tokio::time::timeout(Duration::from_secs(5), looks)).0.ok().flatten();
    let new = new.into_inner().unwrap_or_else(|e| e.into_inner());

    let version = record.oxide.as_ref().map(|o| o.version.clone()).unwrap_or_default();
    let mut items = vec![Item {
        id: OXIDE.into(), title: "Oxide".into(), author: "OxideMod".into(), url: "https://github.com/OxideMod/Oxide.Rust".into(),
        update: intact && latest.is_some_and(|l| l != version), missing: !intact, version, note: record.note, ..Item::default()
    }];
    items.extend(record.plugins.into_iter().map(|(id, p)| Item {
        update: new.get(&id).is_some_and(|v| *v != p.version), missing: gone.contains(&id),
        note: broken.remove(&id).map_or(String::new(), |why| format!("Oxide kann dieses Plugin nicht laden, es passt wohl nicht zu dieser Fassung von Rust: {why}")),
        needs: p.needs.into_iter().filter(|n| gone.contains(n)).collect(),
        title: p.title, author: p.author, icon: p.icon, url: p.url, version: p.version, id, ..Item::default()
    }));
    items[1..].sort_by_key(|i| i.title.to_lowercase());
    Ok(items)
}

pub async fn change(state: &AppState, spec: &ServerSpec, a: &Access, change: Change) -> Result<Value> {
    let live = state.servers.get(&spec.name);
    let idle = || if matches!(live.state(), Phase::Installing | Phase::Updating | Phase::Restoring) { Err(Error::conflict("Server arbeitet gerade")) } else { Ok(()) };
    idle()?;
    let _files = live.files.lock().await;
    idle()?;
    a.require(Right::Mods)?; // mehrere Aufträge warten hier aufeinander
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    let mut record = Record::load(&store)?;
    // Oxide wechselt nur bei gestopptem Server. Ist es eingerichtet, läuft es also auch
    let active = record.oxide.is_some() && record.note.is_empty();
    let (mut missing, mut later) = (Vec::new(), false);
    match change {
        Change::Add { id, .. } => {
            if !valid(&id) { return Err(Error::bad("Unbekannte Mod")); }
            if !dir.is_file(GAME) { return Err(Error::bad("Bitte zuerst die Serverdateien laden")); }
            if look(state, &id, MINUTE).await?.is_none() { return Err(Error::not_found("Dieses Plugin gibt es auf uMod nicht für Rust")); }
            missing = install(state, &dir, &store, &mut record, vec![id.clone()]).await?;
            if let Some(p) = record.plugins.get_mut(&id) { p.chosen = true; }
        }
        Change::Update => {
            let all = record.plugins.keys().cloned().collect();
            missing = install(state, &dir, &store, &mut record, all).await?;
            record.renew = true;
            later = newest(state, 10 * MINUTE).await.is_ok_and(|new| record.oxide.as_ref().is_some_and(|o| o.version != new.version));
        }
        Change::Remove { id, .. } if id == OXIDE => {
            let wanted = record.wanted(&dir);
            if !wanted.is_empty() { return Err(used("Oxide", &wanted)); }
        }
        Change::Remove { id, .. } => {
            if !record.plugins.contains_key(&id) { return Err(Error::not_found("Diese Mod ist nicht installiert")); }
            let users = record.users(&id);
            if !users.is_empty() { return Err(used(&id, &users)); }
            drop_plugin(&dir, &mut record, &id)?;
            // Was nur dafür mitkam, geht auch
            while let Some(n) = record.plugins.iter().find(|(n, p)| !p.chosen && record.users(n).is_empty()).map(|(n, _)| n.clone()) { drop_plugin(&dir, &mut record, &n)?; }
        }
        Change::Parts { .. } => return Err(Error::bad("Diese Mods haben keine einzelnen Teile")),
    }
    record.save(&store)?;
    let stopped = live.state() == Phase::Stopped;
    if stopped { settle(state, spec, &live, false).await?; }
    let later = later || if record.wanted(&dir).is_empty() { record.oxide.is_some_and(|o| !o.own) } else { !active };
    Ok(json!({ "restart": !stopped && later, "missing": missing }))
}

fn used(what: &str, by: &[impl AsRef<str>]) -> Error {
    let names: Vec<&str> = by.iter().take(5).map(AsRef::as_ref).collect();
    let more = if by.len() > 5 { format!(" und {} weitere", by.len() - 5) } else { String::new() };
    Error::conflict(format!("{what} wird noch gebraucht von: {}{more}", names.join(", ")))
}
fn drop_plugin(dir: &ServerDir, record: &mut Record, name: &str) -> Result<()> {
    if dir.exists(&file(name)).unwrap_or(false) { dir.remove(&file(name))?; }
    record.plugins.remove(name);
    Ok(())
}

/// Die Plugins mit allem, was sie brauchen, auf den neuesten Stand bringen. Rückgabe: was fehlt und auf uMod nicht zu finden ist.
async fn install(state: &AppState, dir: &ServerDir, store: &Path, record: &mut Record, names: Vec<String>) -> Result<Vec<String>> {
    let (asked, mut todo) = (names.iter().cloned().collect::<HashSet<_>>(), names);
    let (mut seen, mut missing, mut new) = (HashSet::new(), BTreeSet::new(), Vec::new());
    std::fs::create_dir_all(store)?;
    let (temp, fetch) = (ServerDir::open(store)?, Fetch::new()?);
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) { continue; }
        if seen.len() > MAX_PLUGINS { return Err(Error::bad(format!("Mehr als {MAX_PLUGINS} Einträge gehen nicht"))); }
        let (here, have) = (dir.is_file(&file(&name)), record.plugins.get(&name));
        let found = look(state, &name, MINUTE).await?;
        // Selbst Hochgeladenes bleibt, wie es ist, außer es wurde ausdrücklich gewählt
        let keep = here && match (&found, have) { (Some(i), Some(p)) => i.version == p.version, (Some(_), None) => !asked.contains(&name), (None, _) => true };
        if keep { todo.extend(have.into_iter().flat_map(|p| p.needs.clone())); continue; }
        let Some(i) = found else { missing.insert(name); continue };
        let part = temp.create("plugin.cs")?;
        fetch.save(&format!("https://{HOST}/plugins/{name}.cs"), Hosts::Only(&[HOST]), Some(&Sum::Sha1(i.sum)), MAX_SOURCE, part.file()?).await
            .map_err(|e| match e { Error::User(code, m) => Error::User(code, format!("{}: {m}", i.title)), e => e })?;
        part.commit_later()?;
        let source = temp.read("plugin.cs", MAX_SOURCE)?;
        temp.remove("plugin.cs")?;
        let needs = requires(&source);
        todo.extend(needs.clone());
        new.push((name, source, Plugin { title: i.title, author: i.author, icon: i.icon, url: i.url, version: i.version, chosen: have.is_some_and(|p| p.chosen), needs }));
    }
    dir.create_dir(PLUGINS)?;
    // Oxide lädt sofort: Was andere brauchen, muss zuerst da sein
    while !new.is_empty() {
        let next = new.iter().position(|(_, _, p)| !new.iter().any(|(n, ..)| p.needs.contains(n))).unwrap_or(0);
        let (name, source, plugin) = new.remove(next);
        dir.write(file(&name), &source)?;
        record.plugins.insert(name, plugin);
        record.save(store)?;
    }
    Ok(missing.into_iter().collect())
}

// ---------- Oxide ----------

struct Release { version: String, sum: String }

async fn newest(state: &AppState, age: Duration) -> Result<Release> {
    let url = Url::parse(&format!("https://{GITHUB}/repos/OxideMod/Oxide.Rust/releases/latest")).map_err(Error::internal)?;
    let j = ask(state, GITHUB, url, age).await?;
    let sum = j["assets"].as_array().into_iter().flatten().find(|a| a["name"] == OXIDE_ZIP).and_then(|a| a["digest"].as_str()?.strip_prefix("sha256:"));
    match (j["tag_name"].as_str(), sum) {
        (Some(v), Some(sum)) if v.len() <= 40 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') => Ok(Release { version: v.into(), sum: sum.into() }),
        _ => Err(gateway("Oxide ist auf GitHub nicht zu finden")),
    }
}

/// Das Paket von GitHub. Das letzte bleibt für alle Server liegen, damit es nach „Serverdateien neu laden“ schnell geht.
async fn package(state: &AppState, release: &Release) -> Result<std::fs::File> {
    let at = state.config.data.join("oxide");
    std::fs::create_dir_all(&at)?;
    let (dir, name) = (ServerDir::open(&at)?, format!("{}.zip", release.version));
    if !dir.is_file(&name) {
        let part = dir.create(&name)?;
        let url = format!("https://github.com/OxideMod/Oxide.Rust/releases/download/{}/{OXIDE_ZIP}", release.version);
        let (fetch, sum) = (Fetch::new()?, Sum::Sha256(release.sum.clone()));
        let load = fetch.save(&url, Hosts::Only(OXIDE_HOSTS), Some(&sum), MAX_OXIDE, part.file()?);
        tokio::time::timeout(PATIENCE, load).await.map_err(|_| gateway("GitHub antwortet zu langsam"))??;
        for old in dir.list("")?.into_iter().filter(|e| e.name.ends_with(".zip")) { dir.remove(&old.name)?; }
        part.commit()?;
    }
    dir.open_file(&name)
}

/// Sind alle Dateien von Oxide noch da, wie das Panel sie hingelegt hat?
fn intact(dir: &ServerDir, o: &Oxide) -> bool { o.files.iter().all(|(path, sums)| dir.read(path, MAX_DLL).is_ok_and(|d| sums.last() == Some(&sha1(&d)))) }

fn find(data: &[u8], from: usize, what: &[u8]) -> Option<usize> { data.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| from + i) }
/// Kennung, die der Übersetzer jeder DLL gibt (MVID). Oxide lässt sie stehen, wenn es eine DLL des Spiels umbaut. So zeigt
/// sich, ob ein Oxide für genau diese Fassung von Rust gemacht ist.
fn build(dll: &[u8]) -> Option<&[u8]> {
    let meta = find(dll, 0, b"BSJB")?;
    let head = find(dll, meta, b"#GUID\0\0\0")?.checked_sub(8)?;
    let at = u32::from_le_bytes(dll.get(head..head + 4)?.try_into().ok()?) as usize;
    dll.get(meta.checked_add(at)?..)?.get(..16)
}

/// Vor jedem Start und nach Änderungen am gestoppten Server. Der Aufrufer hält `live.files`. Ohne Oxide startet der Server
/// trotzdem, dann aber mit den Dateien des Spiels und nicht mit einer Mischung.
pub async fn settle(state: &AppState, spec: &ServerSpec, live: &Live, renew: bool) -> Result<()> {
    let (dir, store) = (servers::dir(state, &spec.name)?, servers::store(state, &spec.name));
    let mut record = Record::load(&store)?;
    let renew = renew || std::mem::take(&mut record.renew);
    if record.wanted(&dir).is_empty() {
        if record.oxide.is_none() && record.note.is_empty() { return Ok(()); }
        return blocking(move || {
            if let Some(o) = record.oxide.take() && !o.own {
                put_back(&dir, &store, &o.files)?;
                if dir.is_file(COMPILER) { dir.remove(COMPILER)?; }
            }
            record.note.clear();
            record.save(&store)
        }).await;
    }
    // Oxide und Plugins ganz ohne das Panel gehen es nichts an
    if record.plugins.is_empty() && record.oxide.is_none() { return Ok(()); }
    let (d, o) = (servers::dir(state, &spec.name)?, record.oxide.clone());
    let intact = blocking(move || Ok(o.is_some_and(|o| intact(&d, &o)))).await?;
    if intact && !renew { return Ok(()); }
    let result = async {
        let release = newest(state, 10 * MINUTE).await?;
        if intact && record.oxide.as_ref().is_some_and(|o| o.version == release.version) { return Ok(None); }
        live.log(format!("[Panel] Richte Oxide {} ein ...", release.version));
        let zip = package(state, &release).await?;
        let (d, s) = (servers::dir(state, &spec.name)?, store.clone());
        blocking(move || place(&d, &s, zip, release.version)).await.map(Some)
    }.await;
    match result {
        Ok(None) => record.note.clear(),
        Ok(Some(())) => return Ok(live.log("[Panel] Oxide ist bereit. Beim ersten Mal lädt es im Server noch 130 MB nach, dann dauert der Start länger.")),
        Err(e) => {
            let e = servers::public(&e);
            let line = blocking(move || {
                // `place` kann mittendrin abgebrochen sein
                let mut record = Record::load(&store)?;
                if record.oxide.as_ref().is_some_and(|o| self::intact(&dir, o)) { return Ok(format!("[Panel] Oxide bleibt, wie es ist: {e}")); }
                if let Some(o) = record.oxide.take_if(|o| !o.own) { put_back(&dir, &store, &o.files)?; }
                record.note = e.clone();
                record.save(&store)?;
                Ok(format!("[Panel] Der Server läuft ohne Plugins: {e}"))
            }).await?;
            live.log(line);
            return Ok(());
        }
    }
    record.save(&store)
}

/// Oxide auspacken. Vorher wandern die Dateien, die es ersetzt, in den Datenordner des Panels.
fn place(dir: &ServerDir, store: &Path, zip: std::fs::File, version: String) -> Result<()> {
    let mut record = Record::load(store)?;
    let mut zip = Archive::open(zip, LIMITS)?;
    let names: Vec<String> = zip.names().filter(|n| n.starts_with(MANAGED)).map(Into::into).collect();
    let game = dir.read(GAME, MAX_DLL)?;
    let ours = zip.read(GAME, MAX_DLL)?;
    if build(&game).is_none() || ours.as_deref().and_then(build) != build(&game) {
        return Err(Error::bad("Für diese Fassung von Rust gibt es noch kein passendes Oxide. Nach einem Update von Rust dauert das meist einige Stunden"));
    }
    let mut o = record.oxide.take().unwrap_or_default();
    let known = |o: &Oxide, path: &str, data: &[u8]| o.files.get(path).is_some_and(|s| s.contains(&sha1(data)));
    o.own |= !known(&o, GAME, &game) && find(&game, 0, b"Oxide.Core\0").is_some();
    std::fs::create_dir_all(store.join(ORIGINALS).join(MANAGED))?;
    let originals = ServerDir::open(&store.join(ORIGINALS))?;
    let mut new = Vec::new();
    for name in names {
        let Some(data) = zip.read(&name, MAX_DLL)? else { continue };
        if !o.own && let Some(old) = dir.read_opt(&name, MAX_DLL)? && !known(&o, &name, &old) {
            if let Some((parent, _)) = name.rsplit_once('/') { originals.create_dir(parent)?; }
            originals.write(&name, &old)?;
        }
        new.push((name, data));
    }
    // Bricht das Schreiben ab, ist so trotzdem jede Datei bekannt
    for (name, data) in &new { o.files.entry(name.clone()).or_default().push(sha1(data)); }
    record.oxide = Some(o.clone());
    record.save(store)?;
    for (name, data) in &new {
        if let Some((parent, _)) = name.rsplit_once('/') { dir.create_dir(parent)?; }
        dir.write(name, data)?;
    }
    let old: BTreeMap<_, _> = o.files.iter().filter(|(path, _)| !new.iter().any(|(n, _)| n == *path)).map(|(p, s)| (p.clone(), s.clone())).collect();
    if !o.own { restore(dir, &originals, &old)?; }
    o.files = new.iter().map(|(name, data)| (name.clone(), vec![sha1(data)])).collect();
    o.version = version;
    (record.oxide, record.renew) = (Some(o), false);
    record.note.clear();
    record.save(store)
}

/// Dateien von Oxide wieder gegen die des Spiels tauschen. Was Steam inzwischen ersetzt hat, bleibt.
fn restore(dir: &ServerDir, originals: &ServerDir, files: &BTreeMap<String, Vec<String>>) -> Result<()> {
    for (path, sums) in files {
        if !dir.read_opt(path, MAX_DLL)?.is_some_and(|d| sums.contains(&sha1(&d))) { continue; }
        match originals.read_opt(path, MAX_DLL)? {
            Some(old) => dir.write(path, &old)?,
            None => dir.remove(path)?,
        }
        if let Some((parent, _)) = path.rsplit_once('/') && dir.list(parent)?.is_empty() { dir.remove(parent)?; }
    }
    Ok(())
}
/// Oxide ganz wegnehmen. Plugins, ihre Einstellungen und Daten unter `oxide` bleiben.
fn put_back(dir: &ServerDir, store: &Path, files: &BTreeMap<String, Vec<String>>) -> Result<()> {
    let at = store.join(ORIGINALS);
    std::fs::create_dir_all(&at)?;
    restore(dir, &ServerDir::open(&at)?, files)?;
    // Schreibt Oxide beim ersten Start selbst dazu
    let extra = format!("{MANAGED}Oxide.References.dll.config");
    if dir.is_file(&extra) { dir.remove(&extra)?; }
    Ok(std::fs::remove_dir_all(at)?)
}

#[cfg(test)]
mod tests;
