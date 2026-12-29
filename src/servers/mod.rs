//! Server anlegen, bedienen und löschen.
mod backups;
pub mod disk;
mod download;
mod files_api;
mod manager;
mod stats;
#[cfg(test)]
pub mod tests;
pub use backups::schedule;
pub use manager::{Live, Manager, Reserved, container, dir, install_files, public, resume, save_spec, spec, store};

use crate::{
    audit,
    auth::{Access, Right, Rights, User, of_user},
    error::{Error, Result},
    games,
    minecraft::{players, properties, version_text, versions},
    model::{Kind, ServerSpec, SteamSpec, State as Phase, extra_ports, valid_server_name},
    modpacks, modrinth,
    state::AppState,
    steam,
};
use axum::{Json, Router, extract::{Path, State}, routing::{get, post}};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, time::Duration};

type Answer = Result<Json<Value>>;
type Input = Map<String, Value>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/stats", get(stats::stats))
        .route("/api/versions/{kind}", get(version_list))
        .route("/api/servers", get(list).post(create))
        .route("/api/servers/{n}/log", get(log))
        .route("/api/servers/{n}/config", get(config).post(set_config))
        .route("/api/servers/{n}/players", get(player_lists).post(set_player))
        .merge(files_api::routes())
        .merge(download::routes())
        .merge(backups::routes())
        .route("/api/servers/{n}/{action}", post(action))
}

fn text(j: &Input, key: &str) -> String {
    match j.get(key) { Some(Value::String(s)) => s.trim().to_owned(), Some(Value::Number(n)) => n.to_string(), _ => String::new() }
}
/// Feld aus der Oberfläche: leer oder ganze Zahl über 0.
fn whole(j: &Input, key: &str) -> Result<Option<u32>> {
    let v = text(j, key);
    if v.is_empty() { return Ok(None); }
    v.parse().ok().filter(|n| (1..=4096).contains(n)).map(Some).ok_or_else(|| Error::bad("RAM und Kerne als ganze Zahl"))
}
/// Speicherplatz in GB, leer: keine eigene Grenze.
fn disk_limit(j: &Input) -> Result<Option<u32>> {
    let v = text(j, "disk");
    if v.is_empty() { return Ok(None); }
    v.parse().ok().filter(|n| (1..=1_000_000).contains(n)).map(Some).ok_or_else(|| Error::bad("Speicherplatz als ganze Zahl in GB, mindestens 1"))
}
/// Steam-Spiele, deren Port in ihrer eigenen Config steht, dürfen ohne auskommen: 0 heißt keiner.
fn port(j: &Input, kind: Kind) -> Result<u16> {
    if kind == Kind::Steam && text(j, "port").is_empty() { return Ok(0); }
    text(j, "port").parse().ok().filter(|p| *p > 0).ok_or_else(|| Error::bad("Port: 1 bis 65535"))
}
fn kind(s: &str) -> Result<Kind> { serde_json::from_value(s.into()).map_err(|_| Error::bad("Unbekannter Typ")) }

fn more_ports(j: &Input, port: u16) -> Result<String> {
    let v = text(j, "ports");
    extra_ports(&v, port).map(|_| v).ok_or_else(|| Error::bad("Weitere Ports: Zahlen mit Komma getrennt, z. B. 27016 oder +1 für den Port nach dem Hauptport"))
}

/// Bis zum Ende ausführen, auch wenn der Browser die Verbindung trennt. Sonst bliebe ein Server in einem Zwischenzustand
/// oder der Eintrag im Protokoll fehlte.
pub async fn detached<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
    tokio::spawn(work).await.map_err(Error::internal)?
}

async fn version_list(State(state): State<AppState>, user: User, Path(k): Path<String>) -> Result<Json<Vec<String>>> {
    user.require_admin()?;
    Ok(Json(versions::versions(&state.http, kind(&k).map_err(|_| Error::not_found("Unbekannter Typ"))?).await?))
}

/// Laufende Werte eines Servers für die Oberfläche. `admin`: Ohne eigene Grenze den RAM des Rechners nennen.
fn status(state: &AppState, spec: &ServerSpec, admin: bool) -> Value {
    let live = state.servers.get(&spec.name);
    let cores = spec.cores.unwrap_or_else(stats::cores);
    let usage = live.usage();
    let ver = dir(state, &spec.name).map(|d| {
        let version = live.version();
        if spec.kind == Kind::Steam { steam::install::version_text(&d, spec, version.as_deref()) } else { version_text::version_text(&d, spec, version.as_deref()) }
    }).unwrap_or_default();
    let phase = live.state();
    let problem = disk::over(spec, &live).or(live.problem().filter(|p| !disk::own_limit(p)));
    let no_room = problem.as_ref().is_some_and(|p| disk::own_limit(p) || live.no_room());
    json!({
        "players": live.players(), "problem": problem, "no_room": no_room, "warning": disk::warning(state, spec, &live),
        "stored": live.disk().bytes(), "stored_limit": spec.disk.map(|gb| u64::from(gb) * disk::GB), "fixed_ports": games::fixed_ports(spec),
        "state": phase, "ver": ver, "backup": live.backing_up(), "cpucores": cores,
        "cpu": usage.map(|u| (u.cpu_percent / f64::from(cores)).clamp(0.0, 100.0)),
        "used": usage.map(|u| u.memory_bytes),
        "limit": usage.and_then(|_| manager::memory_limit(spec).or_else(|| stats::memory().filter(|_| admin).map(|m| m.1))),
    })
}

async fn list(State(state): State<AppState>, user: User) -> Answer {
    let mut mine = of_user(&state, &user.name)?;
    let mut out = Vec::new();
    for s in &manager::all(&state)? {
        let Some(rights) = (if user.is_admin() { Some(Rights::all()) } else { mine.remove(&s.name) }) else { continue };
        let mut v = serde_json::to_value(s).map_err(Error::internal)?;
        let Value::Object(o) = &mut v else { continue };
        o.remove("account");
        o.insert("rights".into(), json!(rights.keys()));
        if s.port == 0 { o.insert("port".into(), "".into()); }
        if user.is_admin() {
            o.insert("steam".into(), s.steam.account.as_ref().map_or("", |a| if *a == user.name { "own" } else { "other" }).into());
        } else { o.remove("cmd"); }
        if s.kind == Kind::Steam { o.insert("mem".into(), json!(s.ram)); }
        if let Some(p) = modpacks::info(&state, &s.name) { o.insert("pack".into(), p); }
        if let Value::Object(live) = status(&state, s, user.is_admin()) { o.extend(live); }
        out.push(v);
    }
    Ok(Json(out.into()))
}

async fn log(State(state): State<AppState>, a: Access) -> Answer {
    let mut v = status(&state, &spec(&state, &a.server)?, a.user.is_admin());
    let rights = a.rights()?;
    v["log"] = if rights.has(Right::Console) { state.servers.get(&a.server).text() } else { String::new() }.into();
    v["rights"] = json!(rights.keys());
    Ok(Json(v))
}

async fn create(State(state): State<AppState>, user: User, Json(j): Json<Input>) -> Answer {
    let name: String = text(&j, "name").chars().take(32).collect();
    let version = if text(&j, "type") == "steam" { String::new() } else { format!(" {}", text(&j, "version")) };
    let game = Some(text(&j, "game")).filter(|g| !g.is_empty()).unwrap_or_else(|| text(&j, "type"));
    let what = format!("Server erstellt ({})", format!("{game}{version}").trim());
    detached(async move {
        let result = create_server(&state, &user, &j).await;
        audit::record_result(&state, &user.name, &name, &what, result)
    }).await
}

async fn create_server(state: &AppState, user: &User, j: &Input) -> Answer {
    user.require_admin()?;
    // Name unverändert prüfen, nicht still zurechtstutzen
    let name = j.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut kind = kind(&text(j, "type"))?;
    if !valid_server_name(&name) { return Err(Error::bad("Ungültiger Name")); }
    let steam = if kind == Kind::Steam { steam_spec(user, j)? } else { SteamSpec::default() };
    if (kind.java() || kind == Kind::Bedrock) && j.get("eula") != Some(&true.into()) { return Err(Error::bad("Bitte der Minecraft-EULA zustimmen")); }
    let (mut version, pack) = if kind == Kind::Steam { Default::default() } else { (text(j, "version"), text(j, "pack")) };
    if kind != Kind::Steam && pack.is_empty() && (kind != Kind::Manual || !version.is_empty()) && !versions::valid_version(&version) { return Err(Error::bad("Version z. B. 1.21.1")); }
    let mut game: String = Some(text(j, "game")).filter(|g| !g.is_empty() && g.len() <= 32 && g.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).unwrap_or_else(|| text(j, "type"));
    let ram = whole(j, if kind == Kind::Steam && j.contains_key("mem") { "mem" } else { "ram" })?;
    if kind.java() && ram.is_none() { return Err(Error::bad("Minecraft braucht eine RAM-Angabe")); }
    let cmd = Some(text(j, "cmd")).filter(|c| matches!(kind, Kind::Manual | Kind::Steam) && !c.is_empty());
    if kind == Kind::Steam && cmd.is_none() { return Err(Error::bad("Startbefehl fehlt")); }
    let java = text(j, "java").parse().ok().filter(|v| kind == Kind::Manual && [17, 21, 25].contains(v));
    let (port, cores) = (if kind != Kind::Steam && text(j, "port").is_empty() { if kind == Kind::Bedrock { 19132 } else { 25565 } } else { port(j, kind)? }, whole(j, "cores")?);
    if manager::root(state).join(&name).exists() { return Err(Error::conflict("Name existiert schon")); }
    let pack = if pack.is_empty() { None } else { Some(modpacks::choose(state, &pack, None).await?) };
    // Das Modpack legt Art und Version fest, die genauen Angaben kommen beim Einrichten aus dem Pack selbst
    if let Some(p) = &pack { (kind, game, version) = (p.kind, modrinth::slug(p.kind), p.game.clone()); }
    let mut spec = ServerSpec { name: name.clone(), kind, game, version, port, ram, cores, disk: disk_limit(j)?, installed: None, loader: None, cmd, java, ports: more_ports(j, port)?, autostart: None, steam };
    // Ohne Angabe gilt, was die Beschreibung des Spiels vorsieht. `+1` passt nur zu einem Hauptport
    if !j.contains_key("ports") && let Some(ports) = games::of(&spec).and_then(|g| g.ports.as_ref()).filter(|p| extra_ports(p, port).is_some()) { spec.ports = ports.clone(); }


    let json = serde_json::to_string(&spec).map_err(Error::internal)?;
    let mut reserved = state.servers.get(&name).reserve(Phase::Installing).map_err(|_| Error::conflict("Name existiert schon"))?;
    reserved.1 = steam::account_for(state, &spec, &user.name)?;
    // Der Ordner entscheidet zuerst: Reste eines anderen Servers dürfen nie übernommen werden
    std::fs::create_dir_all(manager::root(state))?;
    std::fs::create_dir(manager::root(state).join(&name)).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { Error::conflict("Name existiert schon") } else { e.into() })?;
    state.db.lock().execute("INSERT INTO servers (name, spec) VALUES (?1, ?2)", [&name, &json])?;
    if kind.java() { dir(state, &name)?.write("eula.txt", b"eula=true\n")?; }
    match pack {
        Some(p) => modpacks::start(state, &name, &user.name, p, reserved),
        None if kind != Kind::Manual => manager::install(state, spec, reserved),
        None => {}
    }
    Ok(Json(json!({})))
}

/// Angaben zu einem neuen Steam-Server.
fn steam_spec(user: &User, j: &Input) -> Result<SteamSpec> {
    // Landet in der Befehlszeile von SteamCMD: ein führendes + oder - wäre dort ein weiterer Befehl
    let word = |key: &str| {
        let v = text(j, key);
        let ok = v.len() <= 41 && !v.starts_with(['.', '-']) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
        if ok { Ok(Some(v).filter(|v| !v.is_empty())) } else { Err(Error::bad(format!("Ungültiger Wert: {key}"))) }
    };
    Ok(SteamSpec {
        appid: Some(text(j, "appid").parse().ok().filter(|id| *id > 0).ok_or_else(|| Error::bad("Server-App-ID fehlt"))?),
        mod_: word("mod")?,
        beta: word("beta")?,
        autoupdate: None,
        account: (j.get("account") == Some(&true.into())).then(|| user.name.clone()),
    })
}

async fn action(State(state): State<AppState>, a: Access, Path(path): Path<HashMap<String, String>>, body: Option<Json<Input>>) -> Answer {
    let (name, action, j) = (a.server.clone(), path.get("action").cloned().unwrap_or_default(), body.map(|b| b.0).unwrap_or_default());
    let old = spec(&state, &name)?;
    let what = match action.as_str() {
        "start" => "Server gestartet".into(),
        "stop" => "Server gestoppt".into(),
        "restart" => "Server neu gestartet".into(),
        "kill" => "Server abgewürgt".into(),
        "install" => "Serverdateien neu geladen".into(),
        "delete" => "Server gelöscht".into(),
        "cmd" => format!("Konsolenbefehl: {}", text(&j, "cmd")),
        "command" => "Startbefehl geändert".into(), // ohne Inhalt, darin stehen Passwörter
        "version" => format!("Version geändert: {} → {}", old.version, text(&j, "version")),
        "port" => {
            let show = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
            let ram = if old.kind == Kind::Steam { "mem" } else { "ram" };
            let ram = if j.contains_key(ram) { ram } else { "ram" };
            let mut list = vec![("Port", if old.port == 0 { String::new() } else { old.port.to_string() }, text(&j, "port")), ("RAM", show(old.ram), text(&j, ram)), ("Kerne", show(old.cores), text(&j, "cores"))];
            if j.contains_key("disk") { list.push(("Speicherplatz in GB", show(old.disk), text(&j, "disk"))); }
            if j.contains_key("ports") { list.push(("Weitere Ports", old.ports.clone(), text(&j, "ports"))); }
            let word = |on: bool| if on { "an" } else { "aus" }.to_owned();
            if let Some(new) = j.get("autostart").and_then(Value::as_bool) { list.push(("Autostart", word(old.autostart != Some(false)), word(new))); }
            if let Some(new) = j.get("autoupdate").and_then(Value::as_bool).filter(|_| old.kind == Kind::Steam) {
                list.push(("Update beim Start", word(old.steam.autoupdate != Some(false)), word(new)));
            }
            changes(list, "Einstellungen geändert")
        }
        "steam" if j.get("use") == Some(&true.into()) => "Server auf eigenes Steam-Konto umgestellt".into(),
        "steam" => "Server auf Laden ohne Steam-Konto umgestellt".into(),
        _ => return Err(Error::not_found("Diese Aktion gibt es nicht")),
    };
    detached(async move {
        let result = run_action(&state, &a, &action, &j).await;
        audit::record_result(&state, &a.user.name, &name, &what, result)
    }).await
}

/// „Titel: Feld: alt → neu, …“ für das Protokoll.
fn changes(list: impl IntoIterator<Item = (impl AsRef<str>, String, String)>, title: &str) -> String {
    let show = |s: &str| if s.is_empty() { "–".to_owned() } else { s.to_owned() };
    let diff: Vec<_> = list.into_iter().filter(|(_, a, b)| a != b).map(|(k, a, b)| format!("{}: {} → {}", k.as_ref(), show(&a), show(&b))).collect();
    format!("{title}: {}", if diff.is_empty() { "nichts geändert".into() } else { diff.join(", ") })
}

/// Recht für eine Aktion. `None`: nur Admins, das gilt auch für jede, die hier fehlt.
fn needed(action: &str) -> Option<Right> {
    Some(match action {
        "start" => Right::Start,
        "stop" => Right::Stop,
        "restart" => Right::Restart, // startet auch einen gestoppten Server
        "kill" => Right::Kill,
        "cmd" => Right::Command,
        _ => return None,
    })
}

/// Beendet dieser Konsolenbefehl den Server? Dann verlangt er zusätzlich das Recht `stop`. Erkannt werden die üblichen
/// Befehle, auch mit `/`, `minecraft:`, in Großbuchstaben und hinter `execute … run`. Vollständig kann das nicht sein:
/// Plugins und Spiele bringen eigene mit, und wer Konsolenbefehle eingeben darf, kann sich im Spiel zum OP machen.
/// `stop` ist der Befehl, mit dem das Panel dieses Spiel selbst beendet.
fn ends_server(kind: Kind, stop: Option<&str>, cmd: &str) -> bool {
    let word = |w: &str| w.rsplit(':').next().unwrap_or_default().to_owned();
    let ends = |w: &str| matches!(word(w).as_str(), "stop" | "restart" | "quit" | "exit" | "exit-nosave" | "shutdown");
    let split = |part: &str| -> Vec<String> { part.split(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '/' | '"')).filter(|w| !w.is_empty()).map(Into::into).collect() };
    // `shutdown 10` und `shutdown 5` sind derselbe Befehl
    let own: Vec<String> = split(&stop.unwrap_or_default().to_lowercase()).iter().filter(|w| w.parse::<f64>().is_err()).map(|w| word(w)).collect();
    let cmd = cmd.to_lowercase();
    // Die Konsole von Source-Spielen nimmt mehrere Befehle je Zeile
    let parts: Vec<&str> = if kind == Kind::Steam { cmd.split(';').collect() } else { vec![&cmd] };
    parts.into_iter().any(|part| {
        let words = split(part);
        if !own.is_empty() && words.len() >= own.len() && own.iter().zip(&words).all(|(a, b)| *a == word(b)) { return true; }
        let Some(first) = words.first() else { return false };
        ends(first) || matches!(word(first).as_str(), "execute" | "return") && words.windows(2).any(|w| w[0] == "run" && ends(&w[1]))
    })
}

async fn run_action(state: &AppState, a: &Access, action: &str, j: &Input) -> Answer {
    match needed(action) { Some(right) => a.require(right)?, None => a.require_admin()? }
    let (user, name) = (&a.user, a.server.as_str());
    if action == "cmd" {
        let s = spec(state, name)?;
        if ends_server(s.kind, games::of(&s).and_then(|g| g.stop.as_deref()), &text(j, "cmd")) { a.require(Right::Stop)?; }
    }
    let live = state.servers.get(name);
    match action {
        "start" => manager::start(state, name, &user.name).await?,
        "stop" => manager::stop(state, name).await?,
        "restart" => manager::restart(state, name, &user.name).await?,
        "kill" => manager::kill(state, name).await?,
        "cmd" => manager::command(state, name, &text(j, "cmd")).await?,
        "port" => {
            let _files = live.files.lock().await;
            a.require_admin()?; // das Warten kann dauern
            let mut s = spec(state, name)?;
            (s.port, s.ram, s.cores) = (port(j, s.kind)?, whole(j, "ram")?, whole(j, "cores")?);
            if j.contains_key("ports") { s.ports = more_ports(j, s.port)?; }
            if j.contains_key("disk") { s.disk = disk_limit(j)?; }
            if let Some(on) = j.get("autostart").and_then(Value::as_bool) { s.autostart = Some(on); }
            if s.kind == Kind::Steam && let Some(on) = j.get("autoupdate").and_then(Value::as_bool) { s.steam.autoupdate = Some(on); }
            if s.kind.java() && s.ram.is_none() { return Err(Error::bad("Minecraft braucht eine RAM-Angabe")); }
            manager::save_spec(state, &s)?;
        }
        "command" => {
            let _files = live.files.lock().await;
            a.require_admin()?; // das Warten kann dauern
            let (mut s, cmd) = (spec(state, name)?, text(j, "cmd"));
            if !matches!(s.kind, Kind::Manual | Kind::Steam) { return Err(Error::bad("Nur für Steam-Server und eigene Server")); }
            if cmd.is_empty() { return Err(Error::bad("Startbefehl fehlt")); }
            s.cmd = Some(cmd);
            manager::save_spec(state, &s)?;
        }
        "install" => {
            let mut reserved = live.reserve(Phase::Installing)?;
            let s = spec(state, name)?;
            reserved.1 = steam::account_for(state, &s, &user.name)?;
            if s.kind != Kind::Manual { manager::install(state, s, reserved); }
        }
        "version" => {
            let (mut s, v) = (spec(state, name)?, text(j, "version"));
            if s.kind == Kind::Manual || !versions::versions(&state.http, s.kind).await?.contains(&v) { return Err(Error::bad("Version nicht verfügbar")); }
            let reserved = live.reserve(Phase::Installing)?;
            (s.version, s.installed, s.loader) = (v, None, None);
            manager::save_spec(state, &s)?;
            modpacks::forget(state, name)?;
            manager::install(state, s, reserved);
        }
        "steam" => {
            if spec(state, name)?.kind != Kind::Steam { return Err(Error::bad("Nur für Steam-Server")); }
            let _reserved = live.reserve(Phase::Updating)?;
            let _files = live.files.lock().await;
            a.require_admin()?; // das Warten kann dauern
            let mut s = spec(state, name)?;
            s.steam.account = (j.get("use") == Some(&true.into())).then(|| user.name.clone());
            manager::save_spec(state, &s)?;
        }
        "delete" => {
            let _reserved = live.reserve(Phase::Stopping)?;
            let _files = live.files.lock().await;
            a.require_admin()?; // das Warten kann dauern
            state.runtime.remove(name).await?;
            let (root, store, n) = (manager::root(state), store(state, name), name.to_owned());
            tokio::task::spawn_blocking(move || {
                match crate::files::ServerDir::open(&root)?.remove(&n) { Err(Error::User(axum::http::StatusCode::NOT_FOUND, _)) => {} r => r? }
                match std::fs::remove_dir_all(store) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::from(e)), _ => Ok(()) }
            }).await.map_err(Error::internal)??;
            state.db.lock().execute("DELETE FROM servers WHERE name = ?1", [name])?;
            state.servers.forget(name);
        }
        _ => return Err(Error::not_found("Diese Aktion gibt es nicht")),
    }
    Ok(Json(json!({})))
}

async fn config(State(state): State<AppState>, a: Access) -> Answer {
    a.require(Right::Config)?;
    if !spec(&state, &a.server)?.kind.java() { return Ok(Json(games::api::config(&state, &a.server).await?)); }
    let c = properties::config(&dir(&state, &a.server)?, &store(&state, &a.server), &spec(&state, &a.server)?)?;
    Ok(Json(serde_json::to_value(c).map_err(Error::internal)?))
}

async fn set_config(State(state): State<AppState>, a: Access, Json(j): Json<Input>) -> Answer {
    let plain = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    // Fehler meldet erst `save_config`, nach der Prüfung der Rechte und mit Eintrag im Protokoll
    let what = if !spec(&state, &a.server)?.kind.java() { games::api::describe(&state, &a.server, &j).await? } else {
        let old: HashMap<_, _> = properties::config(&dir(&state, &a.server)?, &store(&state, &a.server), &spec(&state, &a.server)?).unwrap_or_default().into_iter().map(|s| (s.key, s.value.unwrap_or_default())).collect();
        changes(j.iter().map(|(k, v)| (k, old.get(k.as_str()).cloned().unwrap_or_default(), plain(v))), "Config geändert")
    };
    detached(async move {
        let result = save_config(&state, &a, &j).await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

async fn save_config(state: &AppState, a: &Access, j: &Input) -> Answer {
    // Der Schalter der Whitelist gehört in der Oberfläche zu den Spielerlisten
    let whitelist = !j.is_empty() && j.keys().all(|k| k == "white-list");
    let right = if whitelist && a.rights()?.has(Right::Players) { Right::Players } else { Right::Config };
    a.require(right)?;
    if !spec(state, &a.server)?.kind.java() { return games::api::save(state, a, j).await; }
    let live = state.servers.get(&a.server);
    let (d, store) = (dir(state, &a.server)?, store(state, &a.server));
    {
        // Nicht auf das Ende der Installation warten: vormerken, der nächste Start trägt es ein
        let _notes = live.notes.lock().await;
        if live.loading() {
            a.require(right)?; // das Warten kann dauern
            properties::defer(&d, &store, &properties::check(&d, &spec(state, &a.server)?, j)?)?;
            return Ok(Json(json!({ "restart": false })));
        }
    }
    let _files = live.files.lock().await;
    let _notes = live.notes.lock().await;
    a.require(right)?; // das Warten kann dauern
    let new = properties::check(&d, &spec(state, &a.server)?, j)?;
    if live.state() == Phase::Stopped {
        properties::save(&d, &store, &new)?;
        return Ok(Json(json!({ "restart": false })));
    }
    if live.state() == Phase::Running && let Some(cmd) = properties::whitelist_command(&d, &new)? {
        state.runtime.input(&a.server, cmd).await?;
        wait_for(|| properties::whitelist_applied(&d, &new)).await?;
    }
    Ok(Json(json!({ "restart": properties::defer(&d, &store, &new)? })))
}

async fn wait_for(check: impl Fn() -> Result<bool>) -> Result<bool> {
    for _ in 0..30 {
        if check()? { return Ok(true); }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(false)
}

fn minecraft_only(state: &AppState, name: &str) -> Result<()> {
    if spec(state, name)?.kind.java() { Ok(()) } else { Err(Error::bad("Nur für Minecraft-Server")) }
}

async fn player_lists(State(state): State<AppState>, a: Access) -> Answer {
    a.require(Right::Players)?;
    minecraft_only(&state, &a.server)?;
    let p = players::players(&dir(&state, &a.server)?, &store(&state, &a.server))?;
    Ok(Json(serde_json::to_value(p).map_err(Error::internal)?))
}

async fn set_player(State(state): State<AppState>, a: Access, Json(r): Json<players::Request>) -> Answer {
    let list = match r.list.as_str() { "whitelist" => "Whitelist", "banned" => "Blacklist", _ => "Liste" };
    let reason = r.reason.as_deref().filter(|x| !x.is_empty()).map_or(String::new(), |x| format!(" ({x})"));
    let what = format!("{list}: {} {}{reason}", r.name, if r.remove { "entfernt" } else { "hinzugefügt" });
    detached(async move {
        let result = change_player(&state, &a, &r).await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

async fn change_player(state: &AppState, a: &Access, r: &players::Request) -> Answer {
    a.require(Right::Players)?;
    minecraft_only(state, &a.server)?;
    let live = state.servers.get(&a.server);
    let _files = live.files.lock().await;
    a.require(Right::Players)?; // das Warten kann dauern
    let d = dir(state, &a.server)?;
    let change = players::Change::new(&d, r)?;
    match live.state() {
        Phase::Stopped => change.save(&state.http, &d, &store(state, &a.server)).await?,
        Phase::Running => {
            state.runtime.input(&a.server, &change.command()).await?;
            if !wait_for(|| change.applied(&d)).await? { return Err(players::Change::not_applied()); }
        }
        _ => return Err(Error::conflict("Bitte warten, bis der Server fertig gestartet oder gestoppt ist")),
    }
    Ok(Json(json!({})))
}
