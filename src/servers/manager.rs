//! Zustände, Start, Stopp und Konsole. Je Server gibt es genau einen Zustand hinter einem Mutex; jeder Übergang
//! prüft und setzt ihn in einem Schritt, damit sich gleichzeitige Klicks nicht überholen.
use super::disk;
use crate::{
    addons, audit,
    error::{Error, Result},
    files::ServerDir,
    games::{self, query::{self, Players}},
    minecraft::{self, install, native, properties, version_text},
    model::{Kind, ServerSpec, State},
    runtime::{ContainerSpec, Usage},
    state::AppState,
    steam,
};
use axum::http::StatusCode;
use futures_util::StreamExt;
use rusqlite::OptionalExtension;
use std::{collections::{HashMap, VecDeque}, path::PathBuf, sync::{Arc, Mutex, MutexGuard}, time::Duration};
use tokio::sync::oneshot;

const LOG_LINES: usize = 400;
const GIB: u64 = 1 << 30;
/// So lange darf ein Spiel nach seinem eigenen Befehl zum Beenden brauchen, dann folgt Strg-C.
const STOP_TIME: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// Endet ein Server von selbst, gilt er erst nach dieser Zeit als absichtlich beendet: Fährt der Rechner herunter, endet vorher auch das Panel.
const SETTLE: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 20_000 });
const QUERY_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

#[derive(Default)]
pub struct Manager {
    live: Mutex<HashMap<String, Arc<Live>>>,
    pub steam: steam::Accounts,
    pub space: disk::Space,
}

/// Was das Panel über einen Server im Speicher hält.
pub struct Live {
    inner: Mutex<Inner>,
    /// Schützt die Serverdateien vor gleichzeitigen Änderungen durch Panel und Start.
    pub files: tokio::sync::Mutex<()>,
    /// Schützt die vorgemerkten Einstellungen. Wer beide Sperren braucht, nimmt zuerst `files`.
    pub notes: tokio::sync::Mutex<()>,
    disk: Mutex<disk::Track>,
    /// Bricht einen laufenden Auftrag ab, dem der Platz ausgeht.
    pub halted: tokio::sync::Notify,
}
struct Inner {
    state: State,
    /// Der Container läuft und nimmt Eingaben an.
    up: bool,
    /// Bricht das laufende Laden der Serverdateien ab.
    cancel: Option<oneshot::Sender<()>>,
    log: VecDeque<String>,
    version: Option<String>,
    usage: Option<Usage>,
    /// Antwort der letzten Abfrage, `None`: unbekannt.
    players: Option<Players>,
    /// Java hat gemeldet, dass sein Speicher voll ist.
    heap_full: bool,
    /// Warum der letzte Lauf ungewollt endete, soweit bekannt. Gilt bis zum nächsten Start.
    problem: Option<String>,
    /// Das Panel hat ihn angehalten, weil der Platz ausging. Wird `problem`, sobald er beendet ist.
    no_room: Option<String>,
    /// Ein Auftrag im Container schreibt gerade in den Serverordner.
    working: bool,
    /// Zählt die Starts, damit eine alte Wartezeit keinen neuen Lauf trifft.
    run: u64,
    /// Ein Backup oder eine Wiederherstellung läuft. Eigener Schalter, weil der Server dabei weiterlaufen darf.
    backup: bool,
    /// Für ein Backup wurde das automatische Speichern angehalten. Endet der Server, gilt das nicht mehr.
    save_off: bool,
    saved: bool,
    last_backup: Option<BackupResult>,
    /// Wer zuletzt gestartet hat: Ein Update beim Start läuft nur über das eigene Steam-Konto.
    by: String,
}

/// Ergebnis des letzten Backups oder der letzten Wiederherstellung für die Oberfläche.
#[derive(Clone, serde::Serialize)]
pub struct BackupResult { pub ok: bool, pub text: String }

impl Live {
    fn lock(&self) -> MutexGuard<'_, Inner> { self.inner.lock().unwrap_or_else(|e| e.into_inner()) }
    pub fn state(&self) -> State { self.lock().state }
    pub fn version(&self) -> Option<String> { self.lock().version.clone() }
    pub fn usage(&self) -> Option<Usage> { self.lock().usage }
    pub fn players(&self) -> Option<Players> { self.lock().players.clone() }
    /// Das Panel lädt oder ersetzt gerade selbst Serverdateien und hält dafür `files`, oft minutenlang.
    pub fn loading(&self) -> bool { matches!(self.state(), State::Installing | State::Updating | State::Restoring) }
    pub fn problem(&self) -> Option<String> { self.lock().problem.clone() }
    pub fn no_room(&self) -> bool { self.lock().no_room.is_some() }
    pub fn disk(&self) -> MutexGuard<'_, disk::Track> { self.disk.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Schreibt gerade ein Container in den Serverordner?
    pub fn active(&self) -> bool { let i = self.lock(); i.up || i.working }
    pub fn working(&self) -> Working<'_> { self.lock().working = true; Working(self) }
    pub fn text(&self) -> String { self.lock().log.iter().map(String::as_str).collect::<Vec<_>>().join("\n") }
    pub fn log(&self, line: impl Into<String>) {
        let mut i = self.lock();
        if i.log.len() == LOG_LINES { i.log.pop_front(); }
        i.log.push_back(line.into());
    }
    pub fn need_stopped(&self) -> Result<()> {
        if self.state() == State::Stopped { Ok(()) } else { Err(Error::conflict("Der Server muss dafür gestoppt sein")) }
    }
    /// Gestoppten Server für eine längere Arbeit belegen. Beim Verwerfen ist er wieder gestoppt.
    pub fn reserve(self: &Arc<Self>, state: State) -> Result<Reserved> {
        let mut i = self.lock();
        if i.state != State::Stopped { return Err(Error::conflict("Der Server muss dafür gestoppt sein")); }
        i.state = state;
        if state == State::Installing { (i.problem, i.no_room) = (None, None); }
        Ok(Reserved(self.clone(), None))
    }
}

pub struct Working<'a>(&'a Live);
impl Drop for Working<'_> { fn drop(&mut self) { self.0.lock().working = false; } }

/// Backups. Ein laufender Server bleibt dabei im Zustand Running, ein gestoppter ist so lange belegt.
impl Live {
    pub fn backing_up(&self) -> bool { self.lock().backup }
    pub fn last_backup(&self) -> Option<BackupResult> { self.lock().last_backup.clone() }

    /// Backup (`State::Backup`) oder Wiederherstellung (`State::Restoring`) beginnen. Rückgabe: Läuft der Server?
    pub fn begin_backup(self: &Arc<Self>, what: State) -> Result<(BackingUp, bool)> {
        let mut i = self.lock();
        if i.backup { return Err(Error::conflict("Es läuft schon ein Backup")); }
        let running = i.state == State::Running;
        match i.state {
            State::Stopped => i.state = what,
            _ if what == State::Restoring => return Err(Error::conflict("Der Server muss dafür gestoppt sein")),
            State::Running => {}
            _ => return Err(Error::conflict("Bitte warten, bis der Server fertig gestartet oder gestoppt ist")),
        }
        (i.backup, i.last_backup) = (true, None);
        Ok((BackingUp(self.clone()), running))
    }
    /// Vor dem Anhalten des Speicherns aufrufen, danach meldet `saved` die nächste vollständige Speicherung.
    pub fn expect_save(&self) { let mut i = self.lock(); (i.save_off, i.saved) = (true, false); }
    pub fn saved(&self) -> bool { self.lock().saved }
    /// Steht das Speichern noch still? Nein heißt: Der Server ist inzwischen zu Ende oder neu gestartet.
    pub fn save_off(&self) -> bool { self.lock().save_off }
}

pub struct BackingUp(Arc<Live>);
impl BackingUp {
    pub fn finish(self, result: BackupResult) {
        self.0.log(format!("[Panel] {}", result.text));
        self.0.lock().last_backup = Some(result);
    }
}
impl Drop for BackingUp {
    fn drop(&mut self) {
        let mut i = self.0.lock();
        (i.backup, i.save_off) = (false, false);
        if matches!(i.state, State::Backup | State::Restoring) { i.state = State::Stopped; }
        drop(i);
        self.0.disk().touch();
    }
}

/// Belegter Server, bei der Arbeit mit einem Steam-Konto samt diesem.
pub struct Reserved(Arc<Live>, pub Option<steam::InUse>);
impl Drop for Reserved { fn drop(&mut self) { self.0.lock().state = State::Stopped; self.0.disk().touch(); } }

impl Manager {
    pub fn get(&self, name: &str) -> Arc<Live> {
        let mut all = self.live.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(name.to_owned()).or_insert_with(|| Arc::new(Live {
            inner: Mutex::new(Inner { state: State::Stopped, up: false, cancel: None, log: VecDeque::new(), version: None, usage: None, players: None, heap_full: false, problem: None, no_room: None, working: false, run: 0, backup: false, save_off: false, saved: false, last_backup: None, by: String::new() }),
            files: Default::default(),
            notes: Default::default(),
            disk: Default::default(),
            halted: Default::default(),
        })).clone()
    }
    pub fn forget(&self, name: &str) { self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(name); }
}

pub fn root(state: &AppState) -> PathBuf { state.config.data.join("servers") }
pub fn dir(state: &AppState, name: &str) -> Result<ServerDir> { ServerDir::open(&root(state).join(name)) }
/// Panel-Daten zu einem Server, für ihn selbst nicht erreichbar.
pub fn store(state: &AppState, name: &str) -> PathBuf { state.config.data.join("state").join(name) }

pub fn all(state: &AppState) -> Result<Vec<ServerSpec>> {
    let c = state.db.lock();
    let rows = c.prepare("SELECT spec FROM servers ORDER BY name")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    rows.iter().map(|x| serde_json::from_str(x).map_err(Error::internal)).collect()
}
pub fn spec(state: &AppState, name: &str) -> Result<ServerSpec> {
    let row: Option<String> = state.db.lock().query_row("SELECT spec FROM servers WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    serde_json::from_str(&row.ok_or_else(|| Error::not_found("Server nicht gefunden"))?).map_err(Error::internal)
}
pub fn save_spec(state: &AppState, spec: &ServerSpec) -> Result<()> {
    let json = serde_json::to_string(spec).map_err(Error::internal)?;
    state.db.lock().execute("UPDATE servers SET spec = ?2 WHERE name = ?1", [&spec.name, &json])?;
    Ok(())
}

/// Obergrenze des Containers. Java braucht neben dem Heap noch Speicher für Klassen, Threads und Netzwerk.
pub fn memory_limit(spec: &ServerSpec) -> Option<u64> {
    let gb = u64::from(spec.ram?) * GIB;
    Some(if !spec.kind.java() { gb } else { gb + (gb / 4).max(GIB) })
}

const NATIVE_IMAGE: &str = "instanceforge/native:latest";
/// Befehle an der Konsole, damit sich die Welt eines laufenden Servers sichern lässt: Speichern anhalten, alles schreiben
/// lassen, wieder freigeben. `None`: Das Spiel kennt so etwas nicht.
pub fn saving(kind: Kind) -> Option<[&'static str; 3]> {
    match kind { Kind::Steam => None, Kind::Bedrock => Some(["save hold", "save query", "save resume"]), _ => Some(["save-off", "save-all flush", "save-on"]) }
}

fn java_image(java: u32) -> String { format!("instanceforge/java:{java}") }

pub fn container(state: &AppState, spec: &ServerSpec, image: String, command: Vec<String>) -> ContainerSpec {
    ContainerSpec {
        server: spec.name.clone(),
        image,
        command,
        env: Vec::new(),
        files: root(state).join(&spec.name),
        account: None,
        ports: spec.all_ports(),
        memory_bytes: memory_limit(spec),
        cores: spec.cores,
    }
}

pub async fn start(state: &AppState, name: &str, by: &str) -> Result<()> {
    let live = state.servers.get(name);
    {
        let mut i = live.lock();
        if i.state != State::Stopped { return Err(Error::conflict("Server läuft oder arbeitet gerade")); }
        (i.state, i.by) = (State::Starting, by.to_owned());
        (i.problem, i.no_room) = (None, None);
    }
    begin(state, name, &live).await
}

/// Bei Steam-Servern auf Wunsch zuerst aktualisieren, das läuft im Hintergrund weiter. Dann `launch`.
async fn begin(state: &AppState, name: &str, live: &Arc<Live>) -> Result<()> {
    // Fehlt der Server inzwischen, meldet das `launch`
    let Some(spec) = spec(state, name).ok().filter(|s| s.kind == Kind::Steam && s.steam.autoupdate != Some(false)) else { return launch(state, name, live).await };
    let by = {
        let mut i = live.lock();
        let still = i.state == State::Starting; // sonst inzwischen auf Stoppen geklickt, das regelt `launch`
        if still { i.state = State::Updating; }
        still.then(|| i.by.clone())
    };
    let Some(by) = by else { return launch(state, name, live).await };
    let account = steam::account_for(state, &spec, &by);
    let (state, name, live) = (state.clone(), name.to_owned(), live.clone());
    tokio::spawn(async move {
        match account {
            Ok(account) => {
                live.log("[Panel] Suche nach Updates ...");
                let full = match steam::install::install(&state, &spec, &live, account.as_ref(), false).await {
                    Ok(()) => { live.log("[Panel] Update fertig."); false }
                    Err(e) => { live.log(format!("[Panel] Fehler: {}", public(&e))); disk::is_no_room(&e) }
                };
                if !full { addons::refresh(&state, &spec, &live, account.as_ref()).await; }
                // Sonst füllte er den Platz gleich weiter
                if full || live.no_room() {
                    let mut i = live.lock();
                    i.state = State::Stopped;
                    return;
                }
            }
            Err(Error::User(StatusCode::CONFLICT, _)) => live.log("[Panel] Update übersprungen: Das Steam-Konto wird gerade benutzt."),
            Err(_) => live.log("[Panel] Update übersprungen: Es läuft über das Steam-Konto eines anderen Profils."),
        }
        live.lock().state = State::Starting;
        let _ = launch(&state, &name, &live).await; // steht schon in der Konsole
    });
    Ok(())
}

/// Container starten. Der Zustand muss schon Starting sein; bei einem Fehler ist er danach Stopped.
async fn launch(state: &AppState, name: &str, live: &Arc<Live>) -> Result<()> {
    let result = async {
        let _files = live.files.lock().await;
        let mut spec = spec(state, name)?;
        disk::check(state, &spec).await?;
        for other in all(state)? {
            if other.name == name || !state.servers.get(&other.name).lock().up { continue; }
            if let Some(port) = other.all_ports().iter().find(|p| spec.all_ports().contains(p)) {
                return Err(Error::conflict(format!("Port {port} wird gerade von einem anderen Server benutzt")));
            }
        }
        let d = dir(state, name)?;
        if !spec.kind.java() {
            let steam = spec.kind == Kind::Steam;
            if steam {
                steam::install::start_command(&spec)?;
                addons::before_start(state, &spec, live, spec.steam.autoupdate != Some(false)).await;
            } else { native::start_command(&d, &spec)?; }
            if let Some(game) = games::of(&spec) {
                let _notes = live.notes.lock().await;
                let (store, before) = (store(state, name), spec.cmd.clone());
                let d = dir(state, name)?;
                let (changed, trouble) = tokio::task::spawn_blocking(move || { let t = games::before_start(&d, &store, &mut spec, game); (spec, t) }).await.map_err(Error::internal)?;
                spec = changed;
                if spec.cmd != before { save_spec(state, &spec)?; }
                for t in trouble { live.log(format!("[Panel] Config nicht eingetragen: {t}")); }
            }
            if !steam {
                state.runtime.start(&container(state, &spec, NATIVE_IMAGE.into(), native::start_command(&d, &spec)?)).await?;
                return Ok(false);
            }
            let command = steam::install::start_command(&spec)?;
            if spec.all_ports().is_empty() { live.log("[Panel] Kein Port eingetragen: Von außen ist der Server so nicht erreichbar."); }
            state.runtime.start(&container(state, &spec, steam::image(), command)).await?;
            return Ok(true);
        }
        let command = match &spec.cmd {
            Some(cmd) => vec!["bash".into(), "-c".into(), format!("exec {}", cmd.replace("{PORT}", &spec.port.to_string()))],
            None => install::start_command(&d, &spec)?,
        };
        { let _notes = live.notes.lock().await; properties::before_start(&d, &store(state, name), spec.port)?; }
        state.runtime.start(&container(state, &spec, java_image(install::java_version(&spec)), command)).await?;
        Ok(false)
    }.await;
    let steam = match result {
        Ok(steam) => steam,
        Err(e) => {
            live.log(format!("[Panel] Start fehlgeschlagen: {}", public(&e)));
            live.lock().state = State::Stopped;
            return Err(e);
        }
    };
    live.disk().restart();
    let stop_now = {
        let mut i = live.lock();
        (i.up, i.version, i.usage, i.players) = (true, None, None, None);
        (i.heap_full, i.problem, i.no_room) = (false, None, None);
        i.run += 1;
        let stop = i.state != State::Starting; // inzwischen auf Stoppen oder Neu starten geklickt
        if !stop { set_wanted(state, name, true); }
        if steam && !stop { i.state = State::Running; } // Steam-Server melden nicht, wann sie fertig sind
        stop
    };
    tokio::spawn(follow(state.clone(), name.to_owned(), live.clone(), LOG_LINES));
    if stop_now { quit(state, name).await; }
    Ok(())
}

/// Text eines Fehlers ohne interne Einzelheiten.
pub fn public(e: &Error) -> String {
    match e {
        Error::User(_, m) => m.clone(),
        Error::Internal(e) => { tracing::error!("{e}"); "Interner Fehler, Einzelheiten stehen im Protokoll des Panels".into() }
    }
}

/// Sauber beenden lassen.
async fn quit(state: &AppState, name: &str) {
    let spec = spec(state, name).ok();
    let own = spec.as_ref().and_then(games::of).and_then(|g| g.stop.as_deref());
    let sent = match own {
        _ if spec.as_ref().is_none_or(|s| s.kind.java()) => state.runtime.input(name, "stop").await,
        None => state.runtime.interrupt(name).await,
        Some(stop) => match state.runtime.input(name, stop).await {
            Ok(()) => { interrupt_later(state, name); Ok(()) }
            Err(e) => { tracing::warn!("{name}: {e}"); state.runtime.interrupt(name).await }
        },
    };
    if let Err(e) = sent { tracing::warn!("{name}: Stoppen ging nicht: {e}"); }
}

/// Beachtet das Spiel seinen eigenen Befehl nicht, doch noch Strg-C schicken.
fn interrupt_later(state: &AppState, name: &str) {
    let (state, name, live) = (state.clone(), name.to_owned(), state.servers.get(name));
    let run = live.lock().run;
    tokio::spawn(async move {
        tokio::time::sleep(STOP_TIME).await;
        { let i = live.lock(); if !i.up || i.run != run || !matches!(i.state, State::Stopping | State::Restarting) { return; } }
        live.log("[Panel] Der Server reagiert nicht auf den Befehl zum Beenden, sende Strg-C");
        if let Err(e) = state.runtime.interrupt(&name).await { tracing::warn!("{name}: Stoppen ging nicht: {e}"); }
    });
}

/// Konsole mitlesen, bis der Container endet, und dann den Zustand weiterschalten.
async fn follow(state: AppState, name: String, live: Arc<Live>, mut tail: usize) {
    // Eine Änderung während des Laufs gilt erst ab dem nächsten Start
    let ram = spec(&state, &name).ok().and_then(|s| s.ram);
    let meter = tokio::spawn(measure(state.clone(), name.clone(), live.clone()));
    let count = tokio::spawn(count_players(state.clone(), name.clone(), live.clone()));
    let code = loop {
        match state.runtime.output(&name, tail).await {
            Ok(mut lines) => while let Some(line) = lines.next().await { let line = steam::plain(&line); seen(&live, &line); live.log(foreign(&line)); },
            Err(e) => tracing::warn!("{name}: Ausgabe nicht lesbar: {e}"),
        }
        // Reißt nur die Verbindung zur Laufzeit ab, läuft der Server weiter: neu verbinden
        match state.runtime.is_running(&name).await {
            Ok(false) => break state.runtime.wait(&name).await.ok(),
            Ok(true) => {}
            Err(e) => tracing::warn!("{name}: {e}"),
        }
        tail = 0;
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    meter.abort();
    count.abort();
    // Manche Spiele stürzen nach dem Speichern beim Aufräumen ab. War das Stoppen gewollt, sähe der Code nur nach einem Fehler aus
    let wanted = matches!(live.lock().state, State::Stopping | State::Restarting);
    live.log(match code { Some(c) if c != 0 && wanted => "[Panel] Beendet".into(), Some(c) => format!("[Panel] Beendet (Code {c})"), None => "[Panel] Beendet (Code unbekannt)".to_owned() });
    // Geplant beendet oder mit Code 0: Ein abgebrochener Nebenprozess war dann nicht der Grund
    let killed = !wanted && code != Some(0) && state.runtime.out_of_memory(&name).await.unwrap_or(false);
    let problem = (killed || !wanted && code != Some(0) && live.lock().heap_full).then(|| ram_text(ram));
    if let Some(text) = &problem { live.log(format!("[Panel] {text}")); }
    let again = {
        let mut i = live.lock();
        i.problem = i.no_room.clone().or(problem);
        (i.up, i.usage, i.players, i.version, i.save_off) = (false, None, None, None, false);
        let again = i.state == State::Restarting;
        i.state = if again { State::Starting } else if i.backup { State::Backup } else { State::Stopped };
        again
    };
    live.disk().touch();
    // Im Spiel beendet. Nach einem Absturz soll er dagegen beim nächsten Hochfahren wieder da sein
    if code == Some(0) && !again {
        let (state, name, live, run) = (state.clone(), name.clone(), live.clone(), live.lock().run);
        tokio::spawn(async move {
            tokio::time::sleep(SETTLE).await;
            let i = live.lock();
            if i.run == run && !i.up { set_wanted(&state, &name, false); }
        });
    }
    // Eigener Task, weil launch wieder follow startet
    if again { tokio::spawn(async move { let _ = relaunch(state, name, live).await; }); }
}
fn relaunch(state: AppState, name: String, live: Arc<Live>) -> futures_util::future::BoxFuture<'static, Result<()>> {
    Box::pin(async move { begin(&state, &name, &live).await })
}

fn ram_text(ram: Option<u32>) -> String {
    match ram {
        Some(gb) => format!("Dem Server ist der RAM ausgegangen, erlaubt sind {gb} GB. Mehr kann ein Admin in den Einstellungen des Servers eintragen."),
        None => "Dem Server ist der RAM ausgegangen, mehr hatte der Rechner nicht frei.".into(),
    }
}

/// Zeile des Servers für die Konsole. `[Panel]` gehört dem Panel: Sonst könnte eine Mod in seinem Namen etwa nach einem
/// Passwort fragen, und die Oberfläche übersetzte das sogar.
fn foreign(line: &str) -> String { line.replace("[Panel]", "[Server]") }

/// Meldungen des Servers auswerten.
fn seen(live: &Live, line: &str) {
    let mut i = live.lock();
    if i.version.is_none() { i.version = version_text::live_version(line).or_else(|| steam::install::live_version(line)).filter(|v| v.len() <= 60).map(Into::into); }
    if line.contains("java.lang.OutOfMemoryError") { i.heap_full = true; }
    if stored(line) { i.saved = true; }
    if i.state == State::Starting && started(line) { i.state = State::Running; }
}
/// `[12:00:00] [Server thread/INFO]: Done (3.123s)! For help, type "help"`. Chat hat vor dem Text immer einen Namen.
fn started(line: &str) -> bool {
    if line.ends_with(" INFO] Server started.") || line.contains(" INFO Started server; took ") { return true; } // Bedrock, Pumpkin
    line.split_once("]: Done (").and_then(|(_, x)| x.split_once("s)!")).is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b','))
}

/// `[12:00:00] [Server thread/INFO]: Saved the game`, vor 1.13 „the world“, bei Paper 26 mit „System chat: “ davor.
fn stored(line: &str) -> bool {
    if line == "Saved the game" || line.ends_with(" INFO] Data saved. Files are now ready to be copied.") { return true; } // Pumpkin, Bedrock
    line.split_once("]: ").is_some_and(|(_, x)| x.strip_prefix("System chat: ").unwrap_or(x).starts_with("Saved the "))
}

async fn measure(state: AppState, name: String, live: Arc<Live>) {
    loop {
        match state.runtime.usage(&name).await {
            Ok(u) => { let mut i = live.lock(); if i.up { i.usage = u; } }
            Err(e) => tracing::debug!("{name}: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Spielerzahl im Hintergrund abfragen. Port und Startbefehl gelten so, wie sie beim Start waren.
async fn count_players(state: AppState, name: String, live: Arc<Live>) {
    let Ok(spec) = spec(&state, &name) else { return };
    let game = games::of(&spec);
    if query::port(&spec, game).is_none() { return; }
    let mut missed = 0;
    loop {
        // Beim Starten antwortet noch niemand
        if live.state() == State::Running {
            let new = query::players(&*state.runtime, &spec, game).await;
            missed = if new.is_some() { 0 } else { missed + 1 };
            let mut i = live.lock();
            // Eine einzelne verlorene Antwort ändert nichts
            if i.up && (new.is_some() || missed >= 3) { i.players = new; }
        }
        tokio::time::sleep(QUERY_EVERY).await;
    }
}

pub async fn stop(state: &AppState, name: &str) -> Result<()> {
    let live = state.servers.get(name);
    let send = {
        let mut i = live.lock();
        set_wanted(state, name, false); // unter der Sperre, sonst setzt ein Start gleichzeitig wieder „läuft“
        let old = i.state;
        if !matches!(old, State::Starting | State::Running | State::Restarting | State::Stopping) { return Ok(()); }
        i.state = State::Stopping; // bricht auch einen laufenden Neustart ab
        i.up && !matches!(old, State::Stopping | State::Restarting)
    };
    if send { quit(state, name).await; }
    Ok(())
}

/// Der Platz ist voll: sauber beenden oder, mit `now`, sofort. Ein Auftrag bricht ab. Der nächste Neustart des Rechners
/// startet den Server nicht wieder.
pub async fn halt(state: &AppState, name: &str, text: &str, now: bool) -> Result<()> {
    let live = state.servers.get(name);
    let (up, text) = {
        let mut i = live.lock();
        if !i.up && !i.working { return Ok(()); }
        let text = if !i.up && disk::own_limit(text) { disk::JOB_TEXT } else { text };
        if !text.is_empty() { i.no_room = Some(text.to_owned()); }
        if !i.up { i.problem = i.no_room.clone(); }
        (i.up, text)
    };
    live.log(if text.is_empty() { "[Panel] Der Server schreibt weiter und wird sofort beendet.".into() } else { format!("[Panel] {text}") });
    live.halted.notify_waiters();
    if !up { set_wanted(state, name, false); return Ok(()); }
    if now { kill(state, name).await } else { stop(state, name).await }
}

pub async fn restart(state: &AppState, name: &str, by: &str) -> Result<()> {
    // Lieber gleich absagen, sonst wäre der Server danach aus
    disk::check(state, &spec(state, name)?).await?;
    let live = state.servers.get(name);
    let send = {
        let mut i = live.lock();
        if matches!(i.state, State::Stopped | State::Running | State::Starting) { i.by = by.to_owned(); }
        match i.state {
            State::Stopped => { i.state = State::Starting; None }
            State::Running | State::Starting => { i.state = State::Restarting; Some(i.up) }
            _ => return Err(Error::conflict("Server arbeitet gerade")),
        }
    };
    let Some(up) = send else { return begin(state, name, &live).await };
    if up { quit(state, name).await; }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        let mut i = live.lock();
        if i.state == State::Restarting {
            i.state = State::Stopping;
            drop(i);
            live.log("[Panel] Neustart fehlgeschlagen: Der Server beendet sich nicht");
        }
    });
    Ok(())
}

/// Sofort beenden. Lädt der Server gerade seine Dateien, bricht das ab; das nächste Laden macht dort weiter.
pub async fn kill(state: &AppState, name: &str) -> Result<()> {
    let live = state.servers.get(name);
    {
        let mut i = live.lock();
        if let Some(cancel) = i.cancel.take() { let _ = cancel.send(()); return Ok(()); }
        if !i.up { return if i.state == State::Stopped { Ok(()) } else { Err(Error::conflict("Bitte warten, der Server arbeitet gerade")) }; }
        i.state = State::Stopping;
        set_wanted(state, name, false);
    }
    state.runtime.kill(name).await
}

/// Zeile an die Konsole. Zeilenumbrüche würden weitere Befehle einschleusen.
pub async fn command(state: &AppState, name: &str, text: &str) -> Result<()> {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let live = state.servers.get(name);
    let spec = spec(state, name)?;
    let stop = if !spec.kind.java() { games::of(&spec).and_then(|g| g.stop.as_deref()).is_some_and(|s| s == text.trim()) } else { matches!(text.trim(), "stop" | "/stop") };
    {
        let mut i = live.lock();
        if !i.up { return Err(Error::conflict("Der Server läuft nicht")); }
        if stop { i.state = State::Stopping; set_wanted(state, name, false); }
    }
    state.runtime.input(name, &text).await
}

/// Liegt bei den Panel-Daten eines Servers, solange er lädt.
const LOADING: &str = "laden";
/// Liegt dort, solange der Server laufen soll, also vom Start bis jemand ihn beendet.
const WANTED: &str = "laeuft";

fn set_wanted(state: &AppState, name: &str, on: bool) {
    let dir = store(state, name);
    let result = if on { std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(WANTED), "")) } else { std::fs::remove_file(dir.join(WANTED)) };
    if let Err(e) = result && e.kind() != std::io::ErrorKind::NotFound { tracing::warn!("{name}: {e}"); }
}

/// Nach einem Neustart des Rechners wieder starten, was vorher lief. Nacheinander, damit nicht alle zugleich laden.
async fn autostart(state: AppState, names: Vec<String>) {
    for name in names {
        let live = state.servers.get(&name);
        live.log("[Panel] Automatischer Start, der Server lief vor dem Neustart");
        // Ohne Benutzer: Updates über das Steam-Konto eines Profils macht nur dieses selbst
        let result = start(&state, &name, "").await;
        let _ = audit::record_result(&state, audit::PANEL, &name, "Server automatisch gestartet", result);
        for _ in 0..300 {
            if !matches!(live.state(), State::Starting | State::Updating) { break; }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// Serverdateien im Hintergrund laden. `reserved` hält den Server so lange belegt.
pub fn install(state: &AppState, spec: ServerSpec, reserved: Reserved) {
    let state = state.clone();
    tokio::spawn(async move {
        let live = state.servers.get(&spec.name);
        live.log("[Panel] Installation läuft ...");
        // Endet das Panel mittendrin, lädt `resume` weiter
        let mark = store(&state, &spec.name).join(LOADING);
        if let Err(e) = mark.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&mark, "")) { tracing::warn!("{}: {e}", spec.name); }
        let (cancel, cancelled) = oneshot::channel();
        live.lock().cancel = Some(cancel);
        let work = async {
            if spec.kind == Kind::Steam { steam::install::install(&state, &spec, &live, reserved.1.as_ref(), true).await } else { install_now(&state, spec, &live).await }
        };
        // Fällt `work` weg, räumt die Laufzeit den Container dazu selbst ab
        let result = tokio::select! { r = work => Some(r), Ok(()) = cancelled => None };
        live.lock().cancel = None;
        let _ = std::fs::remove_file(&mark);
        let Some(result) = result else { live.log("[Panel] Laden abgebrochen. Unter Einstellungen „Serverdateien neu laden“ geht es weiter"); return };
        match result {
            Ok(()) => live.log("[Panel] Installation fertig."),
            Err(e) => live.log(format!("[Panel] Fehler: {}", public(&e))),
        }
        drop(reserved);
    });
}

async fn install_now(state: &AppState, mut spec: ServerSpec, live: &Arc<Live>) -> Result<()> {
    let _files = live.files.lock().await;
    install_files(state, &mut spec, live).await?;
    save_spec(state, &spec)
}

/// Serverdateien laden und `spec.installed` setzen. Der Aufrufer hält `live.files` und speichert `spec` danach.
pub async fn install_files(state: &AppState, spec: &mut ServerSpec, live: &Arc<Live>) -> Result<()> {
    let d = dir(state, &spec.name)?;
    spec.installed = match install::prepare(&state.http, &d, spec, spec.loader.as_deref()).await? {
        install::Prepared::Done { installed } => installed,
        install::Prepared::Run { command, java, loader } => {
            live.log(format!("[Panel] Installiere {} {loader}, das dauert etwas ...", minecraft::label(spec.kind)));
            let mut c = container(state, spec, java_image(java), command);
            (c.ports, c.memory_bytes) = (Vec::new(), Some(2 * GIB));
            let tail = Mutex::new(VecDeque::new());
            let keep = |line: String| { let mut t = tail.lock().unwrap_or_else(|e| e.into_inner()); if t.len() == 12 { t.pop_front(); } t.push_back(line); };
            let exit = disk::run_job(state, live, &c, &keep).await;
            let result = install::finish(&d, spec, &loader, *exit.as_ref().unwrap_or(&-1));
            if result.is_err() { for line in tail.lock().unwrap_or_else(|e| e.into_inner()).drain(..) { live.log(line); } }
            exit?;
            Some(result?)
        }
    };
    Ok(())
}

/// Nach einem Neustart des Panels die noch laufenden Server wieder übernehmen und unterbrochenes Laden fortsetzen.
pub async fn resume(state: &AppState) -> Result<()> {
    for name in state.runtime.running().await? {
        let Ok(spec) = spec(state, &name) else { tracing::warn!("Container {name} gehört zu keinem Server"); continue };
        // Endete das Panel mitten in einem Backup, würde der Server sonst nie wieder von selbst speichern
        if let Some([.., on]) = saving(spec.kind) && let Err(e) = state.runtime.input(&name, on).await { tracing::warn!("{name}: {e}"); }
        let live = state.servers.get(&name);
        { let mut i = live.lock(); (i.state, i.up) = (State::Running, true); }
        live.log("[Panel] Neu verbunden");
        tokio::spawn(follow(state.clone(), name, live, LOG_LINES / 2));
    }
    let mut again = Vec::new();
    for spec in all(state)? {
        let mark = |m| store(state, &spec.name).join(m).exists();
        if mark(WANTED) && !state.servers.get(&spec.name).lock().up {
            if spec.autostart == Some(false) { set_wanted(state, &spec.name, false); } else { again.push(spec.name.clone()); }
        }
        if !mark(LOADING) { continue; }
        let live = state.servers.get(&spec.name);
        let Ok(mut reserved) = live.reserve(State::Installing) else { continue };
        live.log("[Panel] Das Laden wurde durch einen Neustart des Panels unterbrochen und geht weiter");
        match steam::account_for(state, &spec, spec.steam.account.as_deref().unwrap_or_default()) {
            Ok(account) => { reserved.1 = account; install(state, spec, reserved); }
            Err(e) => live.log(format!("[Panel] Fehler: {}", public(&e))),
        }
    }
    tokio::spawn(autostart(state.clone(), again));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognises_save() {
        assert!(stored("[12:00:00] [Server thread/INFO]: Saved the game"));
        assert!(stored("[12:00:00] [Server thread/INFO] [minecraft/MinecraftServer]: Saved the game"));
        assert!(stored("[12:00:00 INFO]: System chat: Saved the game"));
        assert!(stored("Saved the game"));
        assert!(stored("[2026-12-29 10:08:05:767 INFO] Data saved. Files are now ready to be copied."));
        assert!(!stored("[2026-12-29 10:03:36:212 ERROR] A previous save has not been completed."));
        assert!(!stored("[12:00:00] [Server thread/INFO]: <kim> Saved the game"));
        assert!(!stored("[12:00:00] [Server thread/INFO]: <kim> ]: Saved the game"));
    }
    #[test]
    fn recognises_start() {
        assert!(started("[12:00:00] [Server thread/INFO]: Done (3.123s)! For help, type \"help\""));
        assert!(started("[20:54:29] [Server thread/INFO] [minecraft/DedicatedServer]: Done (1,5s)! For help"));
        assert!(!started("[12:00:00] [Server thread/INFO]: <kim> ]: Done (jetzts)!"));
        assert!(!started("[12:00:00] [Server thread/INFO]: Done (s)!"));
        assert!(started("[2026-12-29 10:03:17:930 INFO] Server started."));
        assert!(started("10:04:39  INFO Started server; took 20ms"));
    }
}
