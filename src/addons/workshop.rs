//! Steam-Workshop. Das Panel lädt die Einträge ohne Anmeldung mit SteamCMD in den Serverordner, dorthin, wo auch das
//! Spiel sie sucht, und trägt sie dann so ein, wie das Spiel es braucht (`Layout`). Titel und Bild kommen von der
//! öffentlichen Schnittstelle von Steam, die ohne Schlüssel auskommt. Beschrieben wird der Ordner nur bei gestopptem Server.
use super::{Change, Item, Part};
use crate::{
    error::{Error, Result},
    fetch::{Fetch, gateway},
    files::ServerDir,
    games::{self, Layout, Mods},
    model::{ServerSpec, State as Phase},
    servers::{self, Live, Reserved, container},
    state::AppState,
    steam,
};
use axum::http::{Method, StatusCode, header::CONTENT_TYPE};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::{HashMap, HashSet}, path::Path, sync::Mutex};

mod ark;
mod arma3;
mod dayz;

const HOST: &str = "api.steampowered.com";
/// So viele Einträge fragt das Panel je Anfrage ab.
const BATCH: usize = 100;
const MAX_ITEMS: usize = 500;
const LUA: &str = "garrysmod/lua/autorun/server/instanceforge_workshop.lua";

/// Der Server von Garry's Mod lädt Addons nur als Ordner. Die geladene GMA-Datei packt sein eigenes Werkzeug aus, danach
/// wird sie nicht mehr gebraucht. Ältere kommen als `…_legacy.bin` an, das ist eine mit LZMA gepackte GMA-Datei. All das
/// passiert im Container, denn der Inhalt ist fremd.
const RUN: &str = r#"
app=$1 content=/server/steamapps/workshop/content/$1; shift
while [ "$1" != -- ]; do ids+=("$1"); shift; done; shift
steamcmd "$@"; exit=$?
[ "$app" = 4000 ] || exit $exit
ulimit -f 33554432
cd /server
for id in "${ids[@]}"; do for file in "$content/$id/"*.gma "$content/$id/"*_legacy.bin; do
  [ -f "$file" ] && [ ! -L "$file" ] || continue
  gma=$file to=garrysmod/addons/workshop_$id
  if [[ $file == *.bin ]]; then
    gma=$content/$id/panel.gma
    # Steam hängt acht Bytes an, die xz als Fehler meldet. Es zählt die Größe, die im Kopf steht
    xz --format=lzma -dc -- "$file" > "$gma" 2> /dev/null
    [ "$(od -An -t u8 -j 5 -N 8 -- "$file" | tr -d ' ')" = "$(stat -c %s -- "$gma")" ] || { echo "ERROR! Addon $id ist beschädigt"; continue; }
  fi
  rm -rf -- "$to.neu"
  if LD_LIBRARY_PATH=bin ./bin/gmad_linux extract -file "$gma" -out "/server/$to.neu" > /dev/null && [ -d "$to.neu" ]
  then rm -rf -- "$to" && mv -- "$to.neu" "$to" && rm -rf -- "$content/$id"
  else rm -rf -- "$to.neu"; echo "ERROR! Addon $id ließ sich nicht auspacken. Sind die Serverdateien vollständig?"; fi
  break
done; done
exit $exit
"#;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    id: String,
    title: String,
    icon: String,
    /// Stand bei Steam, zuletzt gesehen und zuletzt geladen (Unixzeit). 0: noch nicht geladen.
    #[serde(default)]
    time: u64,
    #[serde(default)]
    loaded: u64,
    #[serde(default)]
    mods: Vec<Mod>,
    /// Nur auf dem Server laden, Spieler brauchen die Mod nicht (Arma 3).
    #[serde(default)]
    server: bool,
    /// Hinweis, warum der Eintrag so nicht läuft.
    #[serde(default)]
    note: String,
    /// Dateiname laut Steam, nur bei Szenarien für Arma 3.
    #[serde(default)]
    file: String,
    /// Arma 3: das Szenario in `mpmissions` und die Schlüssel in `keys`, die das Panel angelegt hat.
    #[serde(default)]
    mission: String,
    #[serde(default)]
    keys: Vec<String>,
    #[serde(default)]
    dayz: dayz::Info,
    /// Muss im Startbefehl stehen, damit der Server den Eintrag benutzt (Karten für ARK).
    #[serde(default)]
    start: String,
}
/// Mod für Project Zomboid, aus ihrer `mod.info`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Mod {
    id: String, name: String, require: Vec<String>, maps: Vec<String>,
    /// Nur für Build 41: Ab Build 42 übergeht der Server Mods ohne Unterordner `42` oder `common` stillschweigend.
    #[serde(default)]
    old: bool,
}
/// Build 41 gibt es nur noch als eigenen Zweig, den man bei Steam als „Beta“ auswählt.
fn build_41(spec: &ServerSpec) -> bool { spec.steam.beta.as_ref().is_some_and(|b| b.contains("41")) }

// ---------- Merkliste ----------

fn file(state: &AppState, name: &str) -> std::path::PathBuf { servers::store(state, name).join("workshop.json") }
fn load(path: &Path) -> Result<Vec<Entry>> {
    match std::fs::read(path) {
        Ok(d) => serde_json::from_slice(&d).map_err(Error::internal),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}
fn save(path: &Path, all: &[Entry]) -> Result<()> {
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, serde_json::to_vec(all).map_err(Error::internal)?)?;
    Ok(std::fs::rename(temp, path)?)
}

// ---------- Angaben von Steam ----------

/// Nummer aus `123` oder `https://steamcommunity.com/sharedfiles/filedetails/?id=123`.
fn number(text: &str) -> Result<String> {
    let text = text.trim();
    let id = match Url::parse(text) {
        Ok(u) if u.host_str() == Some("steamcommunity.com") => u.query_pairs().find(|q| q.0 == "id").map(|q| q.1.into_owned()).unwrap_or_default(),
        Ok(_) => String::new(),
        Err(_) => text.to_owned(),
    };
    if valid(&id) { Ok(id) } else { Err(Error::bad("Bitte einen Link aus dem Steam-Workshop oder die Nummer eines Eintrags angeben")) }
}
/// Nummern landen in Pfaden und Befehlen.
fn valid(id: &str) -> bool { (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) }

async fn ask(fetch: &Fetch, method: &str, count: &str, ids: &[String]) -> Result<Vec<Value>> {
    let url = Url::parse(&format!("https://{HOST}/ISteamRemoteStorage/{method}/v1/")).map_err(Error::internal)?;
    let list: String = ids.iter().enumerate().map(|(i, id)| format!("&publishedfileids%5B{i}%5D={id}")).collect();
    let request = fetch.request(Method::POST, url).header(CONTENT_TYPE, "application/x-www-form-urlencoded").body(format!("{count}={}{list}", ids.len()));
    let (status, mut j) = fetch.json(HOST, request).await?;
    if !status.is_success() { return Err(gateway(format!("Steam antwortet mit Fehler {}", status.as_u16()))); }
    let key = if method == "GetCollectionDetails" { "collectiondetails" } else { "publishedfiledetails" };
    Ok(match j["response"][key].take() { Value::Array(a) => a, _ => Vec::new() })
}

/// Aus Sammlungen ihre Einträge machen, auch aus Sammlungen darin. Alles andere bleibt, wie es ist.
async fn expand(fetch: &Fetch, mut todo: Vec<String>) -> Result<Vec<String>> {
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    todo.retain(|id| seen.insert(id.clone()));
    // Erst ab der dritten Ebene ist Schluss, tiefer verschachtelt niemand
    for _ in 0..3 {
        if todo.is_empty() { break; }
        let mut next = Vec::new();
        for ids in todo.chunks(BATCH) {
            for c in ask(fetch, "GetCollectionDetails", "collectioncount", ids).await? {
                let id = c["publishedfileid"].as_str().unwrap_or_default().to_owned();
                let Some(children) = c["children"].as_array() else { out.push(id); continue };
                for child in children {
                    let id = child["publishedfileid"].as_str().unwrap_or_default();
                    if !valid(id) || !seen.insert(id.to_owned()) { continue; }
                    if child["filetype"] == 2 { next.push(id.to_owned()); } else { out.push(id.to_owned()); }
                }
            }
        }
        if out.len() + next.len() > MAX_ITEMS { return Err(Error::bad(format!("Die Sammlung hat mehr als {MAX_ITEMS} Einträge"))); }
        todo = next;
    }
    Ok(out)
}

/// Aktuelle Angaben zu Einträgen dieses Spiels. Was es nicht (mehr) gibt oder zu einem anderen Spiel gehört, fehlt.
async fn details(fetch: &Fetch, app: u32, ids: &[String]) -> Result<HashMap<String, Entry>> {
    let mut out = HashMap::new();
    for ids in ids.chunks(BATCH) {
        for d in ask(fetch, "GetPublishedFileDetails", "itemcount", ids).await? {
            let text = |k: &str| d[k].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(300).collect::<String>();
            if d["result"] != 1 || d["consumer_app_id"] != app { continue; }
            let icon = Some(text("preview_url")).filter(|u| u.starts_with("https://")).unwrap_or_default();
            let id = text("publishedfileid");
            out.insert(id.clone(), Entry { id, title: text("title"), icon, file: text("filename"), time: d["time_updated"].as_u64().unwrap_or(1), ..Entry::default() });
        }
    }
    Ok(out)
}

// ---------- Vorgänge ----------

/// Schon weg ist auch gut.
fn gone(r: Result<()>) -> Result<()> { match r { Err(Error::User(StatusCode::NOT_FOUND, _)) => Ok(()), r => r } }
/// Buchführung von Steam. Sie muss weg, wenn das Panel Einträge löscht: Steam hält sie sonst für vorhanden, bedient sich
/// an ihren Dateien und bricht mit „Failure“ ab. Was noch da ist, stört das nicht.
fn books(app: u32) -> String { format!("steamapps/workshop/appworkshop_{app}.acf") }
fn folder(app: u32, id: &str) -> String { format!("steamapps/workshop/content/{app}/{id}") }

/// Was der Benutzer noch selbst tun muss.
fn hint(e: &Entry, cmd: &str) -> String {
    let start = &e.start;
    if !e.note.is_empty() || start.is_empty() || cmd.split(['?', ' ', '\'', '"']).any(|w| w == start) { e.note.clone() }
    else if start.starts_with('-') { format!("Baut das ganze Spiel um. Der Server lädt es erst, wenn im Startbefehl steht: {start}") }
    else { format!("Das ist eine Karte. Der Server lädt sie erst, wenn du im Reiter „Config“ bei „Karte“ einträgst: {start}") }
}

pub async fn list(state: &AppState, spec: &ServerSpec) -> Result<Vec<Item>> {
    let (state, spec) = (state.clone(), spec.clone());
    tokio::task::spawn_blocking(move || {
        let mut all = load(&file(&state, &spec.name))?;
        let set = Set::read(&state, &spec)?;
        let layout = match games::of(&spec).and_then(|g| g.mods.as_ref()) { Some(Mods::Workshop { layout, .. }) => Some(*layout), _ => None };
        set.adopt(&mut all);
        if set.ark { ark::check(&servers::dir(&state, &spec.name)?, &mut all); }
        let mut needs = dayz::missing(&state, &spec, &all)?;
        Ok(all.into_iter().map(|e| Item {
            url: format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", e.id),
            missing: e.loaded == 0,
            update: e.loaded != 0 && e.time > e.loaded,
            needs: needs.remove(&e.id).unwrap_or_else(|| set.missing(&e)),
            version: e.mission.clone(),
            note: if layout == Some(Layout::Dayz) { dayz::note(&e) } else if !set.old && !e.mods.is_empty() && e.mods.iter().all(|m| m.old) { "Nur für Build 41 gemacht. Der Server läuft mit Build 42 und lädt diese Mod nicht.".into() } else { hint(&e, spec.cmd.as_deref().unwrap_or_default()) },
            parts: match layout {
                Some(Layout::Dayz) => dayz::parts(&e),
                Some(Layout::Arma3) if e.loaded != 0 && e.mission.is_empty() => vec![Part { id: "server".into(), name: "Nur auf dem Server laden, Spieler brauchen sie nicht".into(), on: e.server }],
                _ => e.mods.iter().map(|m| Part { id: m.id.clone(), name: m.name.clone(), on: set.has(&m.id) }).collect(),
            },
            id: e.id, title: e.title, icon: e.icon, ..Item::default()
        }).collect())
    }).await.map_err(Error::internal)?
}

pub async fn change(state: &AppState, spec: &ServerSpec, app: u32, layout: Layout, who: &str, change: Change) -> Result<Value> {
    let live = state.servers.get(&spec.name);
    if let Change::Parts { id, on, .. } = change {
        if matches!(live.state(), Phase::Installing | Phase::Updating | Phase::Restoring) { return Err(Error::conflict("Bitte warten, der Server arbeitet gerade")); }
        let path = file(state, &spec.name);
        let mut all = load(&path)?;
        let entry = all.iter_mut().find(|e| e.id == id).ok_or_else(|| Error::not_found("Diese Mod ist nicht installiert"))?;
        if layout == Layout::Arma3 {
            entry.server = on.iter().any(|p| p == "server");
            let restart = arma3::enroll(state, spec, &all, live.state() == Phase::Stopped).await?;
            let _files = live.files.lock().await;
            arma3::keys(&servers::dir(state, &spec.name)?, &mut all)?;
            save(&path, &all)?;
            return Ok(json!({ "restart": restart, "missing": [] }));
        }
        if layout == Layout::Dayz {
            let restart = dayz::switch(state, spec, &mut all, &id, &on, live.state() == Phase::Stopped).await?;
            save(&path, &all)?;
            return Ok(json!({ "restart": restart, "missing": [] }));
        }
        let mut set = Set::read(state, spec)?;
        for m in &entry.mods { set.switch(m, on.contains(&m.id)); }
        let restart = set.write(state, spec, live.state() == Phase::Stopped).await?;
        return Ok(json!({ "restart": restart, "missing": [] }));
    }
    let mut reserved = live.reserve(Phase::Installing).map_err(|_| Error::conflict("Zum Ändern der Mods muss der Server gestoppt sein"))?;
    if layout.needs_account() && !matches!(change, Change::Remove { .. }) {
        if spec.steam.account.is_none() { return Err(Error::bad("Steam gibt diese Mods nur einem Konto, dem das Spiel gehört. Stell den Server unter Einstellungen auf dein Steam-Konto um")); }
        reserved.1 = steam::account_for(state, spec, who)?;
    }
    let path = file(state, &spec.name);
    let mut all = load(&path)?;
    let mut missing = Vec::new();
    match change {
        Change::Remove { id, .. } => {
            if !valid(&id) { return Err(Error::bad("Ungültige Nummer")); }
            let mut set = Set::read(state, spec)?;
            let old = all.iter().position(|e| e.id == id).map(|i| all.remove(i));
            for m in old.iter().flat_map(|e| &e.mods) {
                if !all.iter().any(|e| e.mods.iter().any(|x| x.id == m.id)) { set.switch(m, false); }
            }
            set.items.retain(|i| *i != id);
            {
                let _files = live.files.lock().await;
                let dir = servers::dir(state, &spec.name)?;
                gone(dir.remove(&folder(app, &id)))?;
                gone(dir.remove(&books(app)))?;
                if layout == Layout::Gmod { gone(dir.remove(&addon(&id)))?; gmod(&dir, &all)?; }
                // Von Hand eingetragene Nummern kennt die Merkliste nicht, Dateien können trotzdem da sein
                let e = old.unwrap_or_else(|| Entry { id, ..Entry::default() });
                match layout { Layout::Ark => ark::remove(&dir, &e)?, Layout::Arma3 => arma3::remove(&dir, &e, &mut all)?, Layout::Dayz => dayz::remove(&dir, &e, &all)?, Layout::Gmod | Layout::Zomboid => {} }
            }
            enroll(state, spec, layout, set, &all).await?;
            save(&path, &all)?;
            return Ok(json!({ "restart": false, "missing": [] }));
        }
        Change::Add { id, .. } => {
            let fetch = Fetch::new()?;
            // Auch mehrere Links auf einmal, so wie sie in der Vorlage des Arma-3-Launchers stehen
            let ids = id.split_whitespace().map(number).collect::<Result<Vec<_>>>()?;
            if ids.is_empty() { number("")?; }
            if ids.len() > MAX_ITEMS { return Err(Error::bad(format!("Mehr als {MAX_ITEMS} Einträge gehen nicht"))); }
            let ids = expand(&fetch, ids).await?;
            let mut found = details(&fetch, app, &ids).await?;
            if found.is_empty() { return Err(Error::not_found("Diesen Eintrag gibt es im Workshop dieses Spiels nicht, oder er ist nicht öffentlich")); }
            for id in ids {
                let Some(new) = found.remove(&id) else { missing.push(id); continue };
                match all.iter_mut().find(|e| e.id == id) {
                    Some(e) => (e.title, e.icon, e.file, e.time) = (new.title, new.icon, new.file, new.time),
                    None => all.push(new),
                }
            }
            if all.len() > MAX_ITEMS { return Err(Error::bad(format!("Mehr als {MAX_ITEMS} Einträge gehen nicht"))); }
            save(&path, &all)?;
        }
        // Holt auch Einträge dazu, die jemand von Hand in die Config geschrieben hat
        Change::Update => {
            Set::read(state, spec)?.adopt(&mut all);
            look(app, &mut all).await?;
            save(&path, &all)?;
        }
        Change::Parts { .. } => {}
    }
    download(state.clone(), spec.clone(), app, layout, reserved);
    Ok(json!({ "restart": false, "missing": missing, "loading": true }))
}

/// Neue Angaben von Steam holen.
async fn look(app: u32, all: &mut [Entry]) -> Result<()> {
    let ids: Vec<String> = all.iter().map(|e| e.id.clone()).collect();
    let mut found = details(&Fetch::new()?, app, &ids).await?;
    for e in all { if let Some(new) = found.remove(&e.id) { (e.title, e.icon, e.file, e.time) = (new.title, new.icon, new.file, new.time); } }
    Ok(())
}

/// Im Hintergrund laden, was fehlt oder veraltet ist. `reserved` hält den Server so lange belegt.
fn download(state: AppState, spec: ServerSpec, app: u32, layout: Layout, reserved: Reserved) {
    tokio::spawn(async move {
        let live = state.servers.get(&spec.name);
        match bring(&state, &spec, app, layout, &live, reserved.1.as_ref()).await {
            Ok(0) => live.log("[Panel] Mods sind bereit."),
            Ok(n) => {
                live.log(format!("[Panel] {n} Mods ließen sich nicht laden, Einzelheiten stehen darüber."));
                if layout.needs_account() { live.log("[Panel] Steam gibt Mods für dieses Spiel nur einem Konto, das es gekauft hat. Meldet Steam „Failure“, fehlt das Spiel meist auf dem Steam-Konto dieses Servers."); }
            }
            Err(e) => live.log(format!("[Panel] Fehler bei den Mods: {}", servers::public(&e))),
        }
        drop(reserved);
    });
}

/// Vor dem Start, zusammen mit dem Update des Servers.
pub async fn refresh(state: &AppState, spec: &ServerSpec, live: &Live, account: Option<&steam::InUse>) {
    let Some(Mods::Workshop { app, layout }) = games::of(spec).and_then(|g| g.mods.as_ref()) else { return };
    let path = file(state, &spec.name);
    let result = async {
        let mut all = load(&path)?;
        // Project Zomboid lädt selbst, was nur in der Config steht
        if *layout == Layout::Ark { Set::read(state, spec)?.adopt(&mut all); ark::check(&servers::dir(state, &spec.name)?, &mut all); }
        if all.is_empty() { return Ok(()); }
        look(*app, &mut all).await?;
        save(&path, &all)?;
        if all.iter().any(|e| e.loaded < e.time) { live.log("[Panel] Lade neue Fassungen der Mods ..."); bring(state, spec, *app, *layout, live, account).await?; }
        Ok(())
    }.await;
    if let Err(e) = result { live.log(format!("[Panel] Mods nicht aktualisiert: {}", servers::public(&e))); }
}

/// Den Dateinamen älterer Einträge bestimmt ihr Autor, und DepotDownloader legt die Datei ungeprüft darunter ab. Beim Laden
/// mit Konto läge sie sonst womöglich in dessen Ordner.
fn leads_outside(file: &str) -> bool { file.starts_with(['/', '\\']) || file.split(['/', '\\']).any(|p| p == "..") }

/// Laden und eintragen. Rückgabe: wie viele fehlen.
async fn bring(state: &AppState, spec: &ServerSpec, app: u32, layout: Layout, live: &Live, account: Option<&steam::InUse>) -> Result<usize> {
    let path = file(state, &spec.name);
    let mut all = load(&path)?;
    let mut set = Set::read(state, spec)?;
    if set.ark { ark::check(&servers::dir(state, &spec.name)?, &mut all); }
    let mut left: Vec<String> = all.iter().filter(|e| e.loaded == 0 || e.loaded < e.time).map(|e| e.id.clone()).collect();
    let mut refused = 0;
    for e in all.iter().filter(|e| leads_outside(&e.file)) {
        let before = left.len();
        left.retain(|id| *id != e.id);
        if left.len() == before { continue; }
        refused += 1;
        live.log(format!("[Panel] {}: Der Dateiname bei Steam führt aus dem Ordner der Mod hinaus. Das Panel lädt den Eintrag nicht.", e.title));
    }
    {
        let _files = live.files.lock().await;
        // Dort löscht `RUN` nach dem Auspacken, was Steam geladen hat
        if layout == Layout::Gmod { gone(servers::dir(state, &spec.name)?.remove(&books(app)))?; }
        // SteamCMD bricht große Einträge manchmal ab, der zweite Anlauf macht dort weiter
        for turn in 0..2 {
            if left.is_empty() { break; }
            if turn == 1 { live.log("[Panel] Zweiter Versuch für die fehlenden Mods ..."); }
            let done = steamcmd(state, spec, app, &left, live, account.filter(|_| layout.needs_account())).await?;
            for e in &mut all { if done.contains(&e.id) { e.loaded = e.time.max(1); } }
            left.retain(|id| !done.contains(id));
        }
        let dir = servers::dir(state, &spec.name)?;
        match layout {
            Layout::Gmod => {
                for e in all.iter_mut().filter(|e| e.loaded != 0 && (!dir.is_dir(&addon(&e.id)) || dir.is_dir(&folder(app, &e.id)))) { e.loaded = 0; left.push(e.id.clone()); }
                left.sort(); left.dedup();
                gmod(&dir, &all)?
            }
            Layout::Zomboid => for e in all.iter_mut().filter(|e| e.loaded != 0) {
                let new = mods(&dir, &folder(app, &e.id))?;
                // Bietet ein Eintrag mehrere Mods an, sind das oft Varianten, die sich ausschließen: Das entscheidet der Benutzer
                if e.mods.is_empty() && let [only] = new.as_slice() && (set.old || !only.old) { set.switch(only, true); }
                for old in e.mods.iter().filter(|m| !new.iter().any(|n| n.id == m.id)) { set.switch(old, false); }
                e.mods = new;
                if !set.items.contains(&e.id) { set.items.push(e.id.clone()); }
            },
            Layout::Ark | Layout::Arma3 | Layout::Dayz => {
                let place = match layout { Layout::Ark => ark::place, Layout::Arma3 => arma3::place, _ => dayz::place };
                // Auspacken kann Minuten dauern
                let (list, failed) = tokio::task::spawn_blocking(move || { let f = place(&dir, &mut all); (all, f) }).await.map_err(Error::internal)?;
                all = list;
                for id in failed? {
                    if let Some(e) = all.iter_mut().find(|e| e.id == id) {
                        e.loaded = 0;
                        if !e.note.is_empty() { live.log(format!("[Panel] {}: {}", e.title, e.note)); }
                    }
                    left.push(id);
                }
                left.sort(); left.dedup();
            }
        }
        save(&path, &all)?;
    }
    enroll(state, spec, layout, set, &all).await?;
    Ok(left.len() + refused)
}

/// Dem Spiel sagen, welche Mods es laden soll.
async fn enroll(state: &AppState, spec: &ServerSpec, layout: Layout, set: Set, all: &[Entry]) -> Result<()> {
    match layout {
        Layout::Gmod => Ok(()),
        Layout::Zomboid => set.write(state, spec, true).await.map(drop),
        Layout::Ark => ark::enroll(state, spec, set, all).await,
        Layout::Arma3 => arma3::enroll(state, spec, all, true).await.map(drop),
        Layout::Dayz => dayz::enroll(state, spec, all, true).await.map(drop),
    }
}

/// Rückgabe: Nummern der geladenen Einträge.
async fn steamcmd(state: &AppState, spec: &ServerSpec, app: u32, ids: &[String], live: &Live, account: Option<&steam::InUse>) -> Result<HashSet<String>> {
    let mut job = container(state, spec, steam::image(), Vec::new());
    (job.ports, job.memory_bytes) = (Vec::new(), Some(2 << 30));
    job.env = vec![("HOME".into(), "/tmp/home".into())];
    job.command = ["bash", "-c", RUN, "bash", &app.to_string()].map(String::from).to_vec();
    job.command.extend(ids.iter().cloned());
    job.command.extend(["--", "+force_install_dir", "/server", "+login", "anonymous"].map(String::from));
    for id in ids { job.command.extend(["+workshop_download_item".into(), app.to_string(), id.clone()]); }
    job.command.push("+quit".into());
    if let Some(account) = account { job = steam::install::workshop_job(state, spec, account, app, ids)?; }
    let done = Mutex::new(HashSet::new());
    let log = |line: String| {
        let line = steam::plain(&line);
        // SteamCMD setzt zwischen zwei Einträgen nicht immer einen Zeilenumbruch
        for part in line.split("Success. Downloaded item ").skip(1) {
            let id: String = part.chars().take_while(char::is_ascii_digit).collect();
            done.lock().unwrap_or_else(|e| e.into_inner()).insert(id);
        }
        if ["Success. Downloaded item", "Downloading item", "ERROR!"].iter().any(|x| line.contains(x)) { live.log(steam::install::anonymous(&line)); }
    };
    live.log(format!("[Panel] Lade {} Mods aus dem Steam-Workshop ...", ids.len()));
    let ran = servers::disk::run_job(state, live, &job, &log).await;
    if ran.as_ref().is_err_and(servers::disk::is_no_room) { steam::install::tidy(state, spec).await; }
    ran?;
    Ok(done.into_inner().unwrap_or_else(|e| e.into_inner()))
}

// ---------- Garry's Mod ----------

fn addon(id: &str) -> String { format!("garrysmod/addons/workshop_{id}") }

/// Den Spielern die Addons beim Beitritt mitgeben.
fn gmod(dir: &ServerDir, all: &[Entry]) -> Result<()> {
    if all.is_empty() { return gone(dir.remove(LUA)); }
    let mut lua = String::from("-- Vom Panel geschrieben, Änderungen gehen verloren. Spieler laden diese Addons beim Beitritt aus dem Workshop.\n");
    for e in all.iter().filter(|e| dir.is_dir(&addon(&e.id))) { lua += &format!("resource.AddWorkshop(\"{}\")\n", e.id); }
    dir.create_dir("garrysmod/lua/autorun/server")?;
    dir.write(LUA, lua.as_bytes())
}

// ---------- Project Zomboid ----------

/// Alle Mods eines Eintrags. `mod.info` liegt in `mods/<Name>/`, ab Build 42 auch darunter in `42/` oder `common/`.
fn mods(dir: &ServerDir, folder: &str) -> Result<Vec<Mod>> {
    let mut out: Vec<Mod> = Vec::new();
    let root = format!("{folder}/mods");
    if !dir.is_dir(&root) { return Ok(out); }
    for m in dir.list(&root)?.into_iter().filter(|m| m.dir) {
        let base = format!("{root}/{}", m.name);
        let mut places = vec![base.clone()];
        places.extend(dir.list(&base)?.into_iter().filter(|d| d.dir && d.name != "media").map(|d| format!("{base}/{}", d.name)));
        let old = !dir.list(&base)?.iter().any(|d| d.dir && (d.name == "common" || d.name.starts_with("42")));
        let maps: Vec<String> = places.iter().map(|p| format!("{p}/media/maps")).filter(|p| dir.is_dir(p)).map(|p| dir.list(&p)).collect::<Result<Vec<_>>>()?
            .into_iter().flatten().filter(|d| d.dir && sound(&d.name)).map(|d| d.name).collect();
        for place in places {
            let Some(text) = dir.read_opt(&format!("{place}/mod.info"), 1 << 20)? else { continue };
            let text = String::from_utf8_lossy(&text);
            let get = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim_start_matches('\u{feff}').trim() == key).map(|(_, v)| v.trim().to_owned())).unwrap_or_default();
            let id = get("id");
            if !sound(&id) || out.iter().any(|x| x.id == id) { continue; }
            let name = Some(get("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone()).chars().take(200).collect();
            let require = get("require").split([',', ';']).map(|r| r.trim().trim_start_matches('\\').to_owned()).filter(|r| !r.is_empty()).collect();
            let mut maps = maps.clone();
            (maps.sort(), maps.dedup());
            out.push(Mod { id, name, require, maps, old });
        }
    }
    Ok(out)
}
/// Namen landen in einer Liste mit `;` in der Config.
fn sound(name: &str) -> bool { (1..=200).contains(&name.len()) && !name.contains([';', '=', '\\', '"']) && !name.contains(char::is_control) }

/// Die drei Listen in der Config von Project Zomboid. ARK hat nur `items`, andere Spiele nichts davon.
#[derive(Default)]
struct Set { items: Vec<String>, mods: Vec<String>, maps: Vec<String>, old: bool, ark: bool }

impl Set {
    fn read(state: &AppState, spec: &ServerSpec) -> Result<Self> {
        let Some(game) = games::of(spec) else { return Ok(Self::default()) };
        let ark = match game.mods { Some(Mods::Workshop { layout: Layout::Ark, .. }) => true, Some(Mods::Workshop { layout: Layout::Zomboid, .. }) => false, _ => return Ok(Self::default()) };
        let all = games::config(&servers::dir(state, &spec.name)?, &servers::store(state, &spec.name), spec, game)?;
        let get = |key: &str| -> Vec<String> {
            let s = all.iter().find(|s| s.key == key);
            let v = s.and_then(|s| s.value.clone().or_else(|| s.default.clone())).unwrap_or_default();
            v.split(if ark { ',' } else { ';' }).map(str::trim).filter(|v| !v.is_empty()).map(Into::into).collect()
        };
        if ark { return Ok(Self { items: get("ActiveMods"), ark, ..Self::default() }); }
        Ok(Self { items: get("WorkshopItems"), mods: get("Mods"), maps: get("Map"), old: build_41(spec), ark })
    }
    /// Von Hand eingetragene Nummern in die Merkliste übernehmen.
    fn adopt(&self, all: &mut Vec<Entry>) {
        for id in self.items.iter().filter(|i| valid(i)) {
            if !all.iter().any(|e| e.id == *id) { all.push(Entry { id: id.clone(), title: format!("Workshop-Eintrag {id}"), ..Entry::default() }); }
        }
    }
    /// Build 42 schreibt `\` vor die Mod-ID.
    fn has(&self, id: &str) -> bool { self.mods.iter().any(|m| m.trim_start_matches('\\') == id) }
    fn missing(&self, e: &Entry) -> Vec<String> {
        let mut out: Vec<String> = e.mods.iter().filter(|m| self.has(&m.id)).flat_map(|m| &m.require).filter(|r| !self.has(r)).cloned().collect();
        (out.sort(), out.dedup());
        out
    }
    fn switch(&mut self, m: &Mod, on: bool) {
        if on {
            if !self.has(&m.id) { self.mods.push(if self.old { m.id.clone() } else { format!("\\{}", m.id) }); }
            // Karten aus Mods müssen vor der Grundkarte stehen
            for map in &m.maps { if !self.maps.contains(map) { self.maps.insert(0, map.clone()); } }
        } else {
            self.mods.retain(|x| x.trim_start_matches('\\') != m.id);
            self.maps.retain(|x| !m.maps.contains(x));
        }
    }
    async fn write(self, state: &AppState, spec: &ServerSpec, stopped: bool) -> Result<bool> {
        let values: Map<String, Value> = [("WorkshopItems", self.items), ("Mods", self.mods), ("Map", self.maps)].into_iter().map(|(k, v)| (k.to_owned(), v.join(";").into())).collect();
        games::api::write(state, &spec.name, &values, stopped).await
    }
}

#[cfg(test)]
pub mod tests;
