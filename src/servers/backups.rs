//! Backups der Welt: erstellen, wiederherstellen, löschen, herunterladen.
//!
//! Das Format ist `tar.gz` mit den Weltordnern ganz oben, wie im früheren Python-Panel. Dessen Backups bleiben nutzbar.
//! Gelesen und geschrieben wird im Serverordner nur über `ServerDir`: Der Inhalt eines Backups stammt vom Server und
//! ist so wenig vertrauenswürdig wie seine Dateien.
use super::{Answer, Input, detached, dir, files_api::INCOMPLETE, manager::{BackingUp, BackupResult, Live, public}, spec, store, text};
use crate::{
    archive,
    audit,
    auth::{Access, Right},
    error::{Error, Result},
    files::{NewFile, Node, Room, ServerDir, explain},
    games,
    minecraft::properties,
    model::{ServerSpec, State as Phase},
    state::AppState,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as UrlPath, State, rejection::JsonRejection},
    http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::get,
};
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap},
    fs::Permissions,
    io::{self, ErrorKind, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tar::{EntryType, Header};
use tokio::task::spawn_blocking;

const SETTINGS: &str = "backup.json";
const AUTO: &str = "_vor-wiederherstellung";
/// So lange darf ein laufender Server für das Speichern der Welt brauchen.
const SAVE_TIME: Duration = Duration::from_secs(120);

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/servers/{n}/backups", get(list).post(post)).route("/api/servers/{n}/backups/{file}", get(download)).route("/api/servers/{n}/backups/{file}/link", get(link))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    spawn_blocking(work).await.map_err(Error::internal)?
}

// ---------- Einstellungen ----------

/// Abstand automatischer Backups in Minuten, höchstens ein Jahr.
const EVERY: std::ops::RangeInclusive<u32> = 10..=525_600;
const MAX_KEEP: u32 = 1000;
/// Nach einem Fehlschlag versucht es der Zeitplan spätestens nach so vielen Sekunden wieder.
const RETRY: i64 = 3600;

/// Liegt in den Panel-Daten des Servers. Leere Felder bedeuten die Vorgabe.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    path: String,
    src: String,
    /// Abstand automatischer Backups in Minuten, 0 = aus
    #[serde(skip_serializing_if = "zero")]
    every: u32,
    /// So viele Backups bleiben höchstens liegen, 0 = alle
    #[serde(skip_serializing_if = "zero")]
    keep: u32,
    /// Bis zu diesem Zeitpunkt ist die Welt gesichert (Unix-Sekunden)
    #[serde(skip_serializing_if = "zero")]
    saved: i64,
    /// Dann ist das nächste automatische Backup fällig
    #[serde(skip_serializing_if = "zero")]
    next: i64,
}

fn zero<T: Default + PartialEq>(n: &T) -> bool { *n == T::default() }

impl Settings {
    fn load(state: &AppState, name: &str) -> Result<Self> {
        match std::fs::read(store(state, name).join(SETTINGS)) {
            Ok(data) => serde_json::from_slice(&data).map_err(Error::internal),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    fn save(&self, state: &AppState, name: &str) -> Result<()> {
        let store = store(state, name);
        std::fs::create_dir_all(&store)?;
        ServerDir::open(&store)?.write(SETTINGS, &serde_json::to_vec(self).map_err(Error::internal)?)
    }
    /// Lesen, ändern, speichern, ohne dass eine andere Änderung dazwischenkommt.
    fn change(state: &AppState, name: &str, change: impl FnOnce(&mut Self)) -> Result<Self> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut settings = Self::load(state, name)?;
        change(&mut settings);
        settings.save(state, name)?;
        Ok(settings)
    }
    fn seconds(&self) -> i64 { i64::from(self.every) * 60 }
    /// Liegt `next` weiter weg als der Abstand, wurde die Uhr zurückgestellt.
    fn due(&self, now: i64) -> bool { self.every > 0 && (now >= self.next || self.next > now + self.seconds()) }
    fn path(&self, state: &AppState) -> String { if self.path.is_empty() { default_path(state) } else { self.path.clone() } }
    fn src(&self, spec: &ServerSpec) -> String { if self.src.is_empty() { default_src(spec) } else { self.src.clone() } }
}

fn default_path(state: &AppState) -> String { state.config.data.join("backups").to_string_lossy().into_owned() }

/// Speicherort laut Spielbeschreibung. `~` ist im Container der Serverordner.
fn default_src(spec: &ServerSpec) -> String {
    if spec.kind.java() { return String::new(); }
    let cmd = spec.cmd.as_deref().unwrap_or_default();
    // Die Beschreibung geht vom üblichen Startbefehl aus, ohne `-savedir` liegt die Welt woanders
    if spec.game == "valheim" && !cmd.contains("-savedir") { return "~/.config/unity3d/IronGate/Valheim".into(); }
    if let Some(saves) = games::of(spec).and_then(|g| g.saves.clone()) { return saves; }
    // Unreal-Spiele speichern alle an derselben Stelle
    let project = cmd.strip_prefix("env -C ").and_then(|c| c.split_once("/Binaries/Linux ")).map(|x| x.0);
    project.filter(|p| *p != "Engine" && !p.contains(['/', ' '])).map(|p| format!("{p}/Saved")).unwrap_or_default()
}

/// Was gesichert wird: `names` im Ordner `parent` des Servers (`""` ist der Serverordner).
#[derive(Clone, Debug, PartialEq)]
struct Source { parent: String, names: Vec<String> }

impl Source {
    fn at(&self, name: &str) -> String { if self.parent.is_empty() { name.into() } else { format!("{}/{name}", self.parent) } }
}

fn source(state: &AppState, spec: &ServerSpec, src: &str) -> Result<Source> {
    if src.is_empty() {
        if !spec.kind.java() { return Err(Error::bad("Bitte zuerst angeben, in welchem Ordner das Spiel seine Welt speichert")); }
        let level = properties::current(&dir(state, &spec.name)?, &store(state, &spec.name), "level-name")?.filter(|l| !l.is_empty()).unwrap_or_else(|| "world".into());
        if level == "." || level == ".." || level.contains(['/', '\0']) {
            return Err(Error::bad("Der Weltname (level-name) enthält einen Pfad. Bitte den Ordner von Hand angeben"));
        }
        return Ok(Source { parent: String::new(), names: vec![level.clone(), format!("{level}_nether"), format!("{level}_the_end")] });
    }
    let rel = src.strip_prefix("~/").unwrap_or(src);
    let mut parts: Vec<_> = rel.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if rel.starts_with('/') || parts.contains(&"..") || rel.chars().any(char::is_control) { return Err(Error::bad("Ungültiger Pfad")); }
    let name = parts.pop().ok_or_else(|| Error::bad("Bitte einen Ordner im Serverordner angeben"))?;
    Ok(Source { parent: parts.join("/"), names: vec![name.into()] })
}

/// `.` und `..` auflösen, ohne das Dateisystem zu fragen.
fn normalize(path: &str) -> PathBuf {
    let mut out = PathBuf::from("/");
    for part in Path::new(path).components() {
        match part { Component::Normal(p) => out.push(p), Component::ParentDir => { out.pop(); } _ => {} }
    }
    out
}

/// Pfad ohne Symlinks, auch wenn sein Ende noch fehlt.
fn real_path(path: &Path) -> io::Result<PathBuf> {
    for a in path.ancestors() {
        match a.canonicalize() {
            Ok(real) => return Ok(path.strip_prefix(a).map_or(real.clone(), |rest| real.join(rest))),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::NotFound.into())
}

/// Ordner für die Backups eines Servers öffnen: `<path>/<name>`. Er darf überall liegen, nur nicht in den Daten des
/// Panels (Datenbank, Serverordner), außer in deren eigenem Ordner `backups`. Geprüft wird der Pfad ohne Symlinks.
/// Er liegt damit außerhalb der Serverordner, kein Server kann ihn nach der Prüfung noch umbiegen.
fn destination(state: &AppState, name: &str, path: &str, create: bool) -> Result<ServerDir> {
    if !path.starts_with('/') || path.chars().any(char::is_control) { return Err(Error::bad("Der Backup-Pfad muss mit / beginnen, z. B. /mnt/backup")); }
    // Ohne den Pfad: Den Text sehen auch Benutzer mit dem Recht auf Backups
    let denied = || Error::bad("Das Panel darf im Backup-Ordner nicht schreiben. Der Ordner muss dem Benutzer gehören, unter dem das Panel läuft");
    let unusable = |e: io::Error| if e.kind() == ErrorKind::PermissionDenied { denied() } else { Error::bad(format!("Backup-Pfad nicht nutzbar: {e}")) };
    let data = state.config.data.canonicalize()?;
    let check = |p: &Path| -> Result<PathBuf> {
        let real = real_path(p).map_err(unusable)?;
        if real.starts_with(&data) && !real.starts_with(data.join("backups")) {
            return Err(Error::bad("Backups dürfen nicht im Serverordner oder bei den Daten des Panels liegen"));
        }
        Ok(real)
    };
    let mut real = check(&normalize(path).join(name))?;
    if create {
        std::fs::create_dir_all(&real).map_err(unusable)?;
        real = check(&real)?;
    }
    let dest = ServerDir::open(&real)?;
    if create { dest.create(".test").map_err(|_| denied())?; }
    Ok(dest)
}

/// Dateiname eines Backups zerlegen: Zeitpunkt, und ob es vor einer Wiederherstellung entstand.
fn parse_name<'a>(server: &str, file: &'a str) -> Option<(&'a str, bool)> {
    let rest = file.strip_prefix(server)?.strip_prefix('_')?.strip_suffix(".tar.gz")?;
    let time = rest.strip_suffix(AUTO).unwrap_or(rest);
    let ok = time.len() == 19 && time.bytes().zip(b"0000-00-00_00-00-00").all(|(c, p)| if *p == b'0' { c.is_ascii_digit() } else { c == *p });
    ok.then_some((time, time.len() != rest.len()))
}

/// Vorhandenes Backup finden.
fn existing(state: &AppState, name: &str, file: &str) -> Result<ServerDir> {
    if parse_name(name, file).is_none() { return Err(Error::bad("Ungültiger Backup-Name")); }
    let missing = || Error::not_found("Backup nicht gefunden");
    let dest = destination(state, name, &Settings::load(state, name)?.path(state), false).map_err(|_| missing())?;
    if dest.is_file(file) { Ok(dest) } else { Err(missing()) }
}

// ---------- Endpunkte ----------

async fn list(State(state): State<AppState>, a: Access) -> Answer {
    a.require(Right::Backup)?;
    let live = state.servers.get(&a.server);
    let admin = a.user.is_admin();
    let (busy, last) = (live.backing_up(), live.last_backup());
    blocking(move || {
        let (spec, settings) = (spec(&state, &a.server)?, Settings::load(&state, &a.server)?);
        let path = settings.path(&state);
        let mut found = Vec::new();
        // Ein fehlender oder nicht mehr erreichbarer Ordner darf die Einstellungen nicht versperren
        if let Ok(dest) = destination(&state, &a.server, &path, false) {
            for e in dest.list("").unwrap_or_default() {
                let Some((time, auto)) = parse_name(&a.server, &e.name) else { continue };
                let Ok(meta) = dest.open_file(&e.name).and_then(|f| Ok(f.metadata()?)) else { continue };
                found.push((time.to_owned(), json!({ "name": e.name, "size": meta.len(), "time": time, "auto": auto })));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(Json(json!({
            // Pfade auf dem Rechner gehen nur Admins etwas an
            "path": if admin { path } else { String::new() }, "src": if admin { settings.src(&spec) } else { String::new() }, "minecraft": spec.kind.java(), "busy": busy,
            "every": settings.every, "keep": settings.keep, "next": (settings.every > 0).then(|| local(settings.next.max(audit::now()))).flatten(), "last": last,
            "list": found.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        })))
    }).await
}

/// Link für `download`: Den Download startet der Browser selbst und kann dabei keinen Header mitschicken.
async fn link(a: Access, UrlPath(path): UrlPath<HashMap<String, String>>) -> Answer {
    a.require(Right::Backup)?;
    let file = path.get("file").map(String::as_str).unwrap_or_default();
    Ok(Json(json!({ "link": a.link(format!("/api/servers/{}/backups/{file}", a.server)) })))
}

async fn download(State(state): State<AppState>, a: Access, UrlPath(path): UrlPath<HashMap<String, String>>) -> Result<Response> {
    let file = path.get("file").cloned().unwrap_or_default();
    let what = format!("Backup heruntergeladen: {file}");
    let result = async {
        a.require(Right::Backup)?;
        let (s, name, f) = (state.clone(), a.server.clone(), file.clone());
        let (open, size) = blocking(move || {
            let open = existing(&s, &name, &f)?.open_file(&f)?;
            let size = open.metadata()?.len();
            Ok((open, size))
        }).await?;
        let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(open), 256 << 10));
        // Der geprüfte Name besteht nur aus harmlosen Zeichen
        let headers = [(CONTENT_TYPE, "application/gzip".to_owned()), (CONTENT_LENGTH, size.to_string()), (CONTENT_DISPOSITION, format!("attachment; filename=\"{file}\""))];
        Ok((headers, body).into_response())
    }.await;
    audit::record_result(&state, &a.user.name, &a.server, &what, result)
}

async fn post(State(state): State<AppState>, a: Access, body: std::result::Result<Json<Input>, JsonRejection>) -> Answer {
    let what = body.as_ref().map_or_else(|_| INCOMPLETE.to_owned(), |j| {
        let or = |k: &str, empty: &str| Some(text(j, k)).filter(|x| !x.is_empty()).unwrap_or_else(|| empty.into());
        match text(j, "do").as_str() {
            "run" => "Backup erstellt".into(),
            "restore" => format!("Backup wiederhergestellt: {}", text(j, "file")),
            "delete" => format!("Backup gelöscht: {}", text(j, "file")),
            "settings" => format!("Backup-Einstellungen geändert: Pfad {}, Quelle {}", or("path", "Standard"), or("src", "automatisch")),
            "plan" => {
                let (every, keep) = (number(j, "every").unwrap_or(0), number(j, "keep").unwrap_or(0));
                let every = match every { 0 => "aus".into(), m if m % 60 == 0 => format!("{} h", m / 60), m => format!("{m} min") };
                format!("Automatische Backups geändert: Abstand {every}, höchstens {}", if keep == 0 { "unbegrenzt".into() } else { keep.to_string() })
            }
            _ => "Backup".into(),
        }
    });
    let (s, access) = (state.clone(), a.clone());
    detached(async move {
        let result = async {
            // Was hier fehlt, dürfen nur Admins, auch `settings`: Das ist ein Pfad auf dem Rechner
            match body.as_ref().map_or("run".into(), |j| text(j, "do")).as_str() {
                "run" => access.require(Right::Backup)?,
                // Die Obergrenze löscht Backups, also dasselbe Recht wie beim Löschen
                "restore" | "delete" | "plan" => access.require(Right::Restore)?,
                _ => access.require_admin()?,
            }
            let Json(j) = body.map_err(|e| Error::User(e.status(), INCOMPLETE.into()))?;
            change(&s, &access.server, &j).await
        }.await;
        audit::record_result(&s, &access.user.name, &access.server, &what, result)
    }).await
}

async fn change(state: &AppState, name: &str, j: &Input) -> Answer {
    let live = state.servers.get(name);
    let (s, n, file) = (state.clone(), name.to_owned(), text(j, "file"));
    let not_busy = || if live.backing_up() { Err(Error::conflict("Es läuft gerade ein Backup")) } else { Ok(()) };
    match text(j, "do").as_str() {
        "settings" => {
            not_busy()?;
            let (path, src) = (text(j, "path"), text(j, "src"));
            blocking(move || {
                let spec = spec(&s, &n)?;
                if !src.is_empty() || spec.kind.java() { source(&s, &spec, &src)?; }
                let path = if path.is_empty() { default_path(&s) } else { path };
                destination(&s, &n, &path, true)?;
                let path = normalize(&path).to_string_lossy().into_owned();
                let or_default = |value: String, default: String| if value == default { String::new() } else { value };
                let (path, src) = (or_default(path, default_path(&s)), or_default(src, default_src(&spec)));
                Settings::change(&s, &n, |x| (x.path, x.src) = (path, src))
            }).await?;
        }
        "plan" => {
            let every = number(j, "every").filter(|m| *m == 0 || EVERY.contains(m)).ok_or_else(|| Error::bad("Der Abstand muss zwischen 10 Minuten und 365 Tagen liegen"))?;
            let keep = number(j, "keep").filter(|k| *k <= MAX_KEEP).ok_or_else(|| Error::bad("Es können höchstens 1000 Backups behalten werden"))?;
            blocking(move || {
                let spec = spec(&s, &n)?;
                // Ohne bekannten Ordner würde jedes Backup scheitern
                if every > 0 { source(&s, &spec, &Settings::load(&s, &n)?.src(&spec))?; }
                Settings::change(&s, &n, |x| {
                    // Der Abstand zählt ab dem letzten Backup. Gab es noch keines, ist es gleich fällig
                    if x.every != every { x.next = if every == 0 { 0 } else { x.saved + i64::from(every) * 60 }; }
                    (x.every, x.keep) = (every, keep);
                })
            }).await?;
        }
        "delete" => {
            not_busy()?;
            blocking(move || existing(&s, &n, &file)?.remove(&file)).await?;
        }
        "run" | "restore" => {
            let restore = text(j, "do") == "restore";
            let f = file.clone();
            // Fehler in den Einstellungen gleich melden, nicht erst im Hintergrund
            let job = blocking(move || {
                if restore { existing(&s, &n, &f)?; }
                Job::new(&s, &n)
            }).await?;
            let (busy, running) = live.begin_backup(if restore { Phase::Restoring } else { Phase::Backup })?;
            let state = state.clone();
            tokio::spawn(async move {
                if !restore { let _ = job.run(&state, &live, busy, running, false).await; return; }
                let (done, failed) = ("Wiederhergestellt", "Wiederherstellung fehlgeschlagen");
                busy.finish(match job.restore(&live, file).await {
                    Ok(file) => BackupResult { ok: true, text: format!("{done}: {file}") },
                    Err(e) => BackupResult { ok: false, text: format!("{failed}: {}", public(&e)) },
                });
            });
        }
        _ => return Err(Error::bad("Unbekannte Aktion")),
    }
    Ok(Json(json!({})))
}

/// Ganze Zahl aus der Anfrage, auch als Text. Leer oder nicht angegeben zählt als 0.
fn number(j: &Input, key: &str) -> Option<u32> {
    let value = match j.get(key) { Some(serde_json::Value::Number(n)) => n.to_string(), None | Some(serde_json::Value::Null) => String::new(), Some(v) => v.as_str()?.trim().to_owned() };
    if value.is_empty() { Some(0) } else { value.parse().ok() }
}

/// Zeitpunkt in Ortszeit, geschrieben wie in den Dateinamen.
fn local(seconds: i64) -> Option<String> {
    Some(jiff::Timestamp::from_second(seconds).ok()?.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d_%H-%M-%S").to_string())
}

// ---------- Zeitplan ----------

/// Fällige Backups erstellen, solange das Panel läuft.
pub async fn schedule(state: AppState) {
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    minute.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    minute.tick().await; // der erste kommt sofort, da starten die Server vielleicht gerade erst
    loop {
        minute.tick().await;
        run_due(&state).await;
    }
}

/// Nacheinander, damit nicht alle Server zugleich die Platte beschäftigen.
async fn run_due(state: &AppState) {
    let servers = match super::manager::all(state) { Ok(all) => all, Err(e) => return tracing::error!("Backups nach Zeitplan: {}", public(&e)) };
    for spec in servers {
        let name = spec.name;
        match Settings::load(state, &name) {
            Ok(settings) if settings.due(audit::now()) => {}
            Ok(_) => continue,
            Err(e) => { tracing::warn!("{name}: {}", public(&e)); continue }
        }
        // Startet, stoppt oder lädt er gerade, klappt es in einer der nächsten Minuten
        let live = state.servers.get(&name);
        if live.backing_up() || !matches!(live.state(), Phase::Running | Phase::Stopped) { continue; }
        let result = scheduled(state, &name, &live).await;
        if let Ok(false) = result { continue; }
        if result.is_err() {
            let retry = blocking({ let (s, n) = (state.clone(), name.clone()); move || Settings::change(&s, &n, |x| x.next = audit::now() + x.seconds().min(RETRY)) }).await;
            if let Err(e) = retry { tracing::warn!("{name}: {}", public(&e)); }
        }
        let _ = audit::record_result(state, audit::PANEL, &name, "Automatisches Backup erstellt", result);
    }
}

/// Rückgabe: Gab es etwas zu tun?
async fn scheduled(state: &AppState, name: &str, live: &Arc<Live>) -> Result<bool> {
    let (s, n, stopped) = (state.clone(), name.to_owned(), live.state() == Phase::Stopped);
    let job = blocking(move || {
        let job = Job::new(&s, &n)?;
        // Gleiche Backups eines Servers, der aus ist, würden nach und nach alle älteren verdrängen
        let now = audit::now();
        if stopped && !job.changed(Settings::load(&s, &n)?.saved)? {
            Settings::change(&s, &n, |x| (x.saved, x.next) = (now, now + x.seconds()))?;
            return Ok(None);
        }
        Ok(Some(job))
    }).await?;
    let Some(job) = job else { return Ok(false) };
    // Inzwischen anderweitig belegt: in einer Minute wieder
    let Ok((busy, running)) = live.begin_backup(Phase::Backup) else { return Ok(false) };
    job.run(state, live, busy, running, true).await?;
    Ok(true)
}

// ---------- Sichern und Wiederherstellen ----------

struct Job { name: String, server: ServerDir, dest: ServerDir, source: Source }

impl Job {
    fn new(state: &AppState, name: &str) -> Result<Arc<Self>> {
        let (spec, settings) = (spec(state, name)?, Settings::load(state, name)?);
        let source = source(state, &spec, &settings.src(&spec))?;
        Ok(Arc::new(Self { name: name.into(), server: dir(state, name)?, dest: destination(state, name, &settings.path(state), true)?, source }))
    }

    /// Hat sich seit `since` etwas geändert, oder gibt es gar kein Backup mehr? Ohne Welt: nein.
    fn changed(&self, since: i64) -> Result<bool> {
        let (mut any, mut newer) = (false, false);
        for name in &self.source.names {
            self.server.walk(&self.source.at(name), &mut |_, node| {
                if let Node::File(f) = node { any = true; newer |= f.metadata()?.mtime() >= since; }
                Ok(())
            })?;
        }
        Ok(newer || any && !self.dest.list("")?.iter().any(|e| parse_name(&self.name, &e.name).is_some()))
    }

    /// Backup erstellen, überzählige löschen und das Ergebnis melden. `busy` hält den Server so lange belegt.
    async fn run(self: Arc<Self>, state: &AppState, live: &Arc<Live>, busy: BackingUp, running: bool, auto: bool) -> Result<()> {
        let start = audit::now();
        let result = self.clone().backup(state, live, running).await;
        if let Ok(new) = &result {
            let (s, new) = (state.clone(), new.clone());
            let cleaned = blocking(move || {
                let settings = Settings::change(&s, &self.name, |x| { x.saved = start; if x.every > 0 { x.next = start + x.seconds(); } })?;
                Ok((self.name.clone(), if settings.keep > 0 { self.prune(settings.keep as usize, &new)? } else { Vec::new() }))
            }).await;
            match cleaned {
                Ok((name, old)) => for file in old {
                    live.log(format!("[Panel] Ältestes Backup gelöscht: {file}"));
                    audit::record(state, audit::PANEL, &name, &format!("Ältestes Backup gelöscht: {file}"), "");
                },
                Err(e) => live.log(format!("[Panel] Warnung: Alte Backups ließen sich nicht löschen: {}", public(&e))),
            }
        }
        let (done, failed) = if auto { ("Automatisches Backup fertig", "Automatisches Backup fehlgeschlagen") } else { ("Backup fertig", "Backup fehlgeschlagen") };
        busy.finish(match &result {
            Ok(file) => BackupResult { ok: true, text: format!("{done}: {file}") },
            Err(e) => BackupResult { ok: false, text: format!("{failed}: {}", public(e)) },
        });
        result.map(|_| ())
    }

    /// Die ältesten Backups löschen, bis noch `keep` da sind. Das eben erstellte bleibt immer. Rückgabe: was weg ist.
    fn prune(&self, keep: usize, new: &str) -> Result<Vec<String>> {
        let mut old: Vec<_> = self.dest.list("")?.into_iter().map(|e| e.name).filter(|n| n != new && self.dest.is_file(n)).filter_map(|n| Some((parse_name(&self.name, &n)?.0.to_owned(), n))).collect();
        old.sort();
        old.truncate((old.len() + 1).saturating_sub(keep));
        for (_, file) in &old { self.dest.remove(file)?; }
        Ok(old.into_iter().map(|x| x.1).collect())
    }

    /// Backup erstellen. Rückgabe: Dateiname.
    async fn backup(self: Arc<Self>, state: &AppState, live: &Live, running: bool) -> Result<String> {
        let commands = super::manager::saving(spec(state, &self.name)?.kind).filter(|_| running);
        let pause = commands.is_some();
        if let Some([off, ..]) = commands {
            // Welt vollständig schreiben lassen und das Speichern währenddessen anhalten
            live.expect_save();
            state.runtime.input(&self.name, off).await?;
        }
        let result = async {
            if let Some([_, flush, _]) = commands {
                state.runtime.input(&self.name, flush).await?;
                let wait = async {
                    let mut turn = 0;
                    while !live.saved() && live.save_off() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        turn += 1;
                        // Bedrock antwortet nur auf Nachfrage, ob es fertig ist
                        if flush == "save query" && turn % 10 == 0 && let Err(e) = state.runtime.input(&self.name, flush).await { tracing::warn!("{}: {e}", self.name); }
                    }
                };
                if tokio::time::timeout(SAVE_TIME, wait).await.is_err() {
                    live.log("[Panel] Warnung: Server hat das Speichern nicht bestätigt, sichere trotzdem");
                }
            }
            let job = self.clone();
            let (file, new) = blocking(move || job.write("")).await?;
            // Beim Beenden schreibt der Server die Welt noch einmal, womöglich mitten in unser Lesen
            if pause && !(live.save_off() && live.state() == Phase::Running) { return Err(Error::conflict("Der Server wurde währenddessen beendet. Bitte noch einmal sichern")); }
            blocking(|| new.commit()).await?;
            Ok(file)
        }.await;
        if let Some([.., on]) = commands && live.save_off() && let Err(e) = state.runtime.input(&self.name, on).await {
            tracing::warn!("{}: {e}", self.name);
            live.log(format!("[Panel] Warnung: Das automatische Speichern ließ sich nicht wieder einschalten. Bitte {on} in der Konsole eingeben"));
        }
        result
    }

    /// Welt aus `file` zurückholen. Der jetzige Stand wird vorher gesichert.
    async fn restore(self: Arc<Self>, live: &Live, file: String) -> Result<String> {
        let _files = live.files.lock().await;
        blocking(move || {
            if self.source.names.iter().map(|n| self.server.exists(&self.source.at(n))).collect::<Result<Vec<_>>>()?.contains(&true) {
                self.write(AUTO)?.1.commit()?;
            }
            // Im selben Ordner wie die Welt, damit der Tausch nur ein Umbenennen ist
            let temp = self.source.at(&format!(".restore-{:08x}", rand::random::<u32>()));
            let mut keep = false;
            let result = self.extract(&file, &temp).and_then(|new| self.swap(&temp, &new, &mut keep));
            if !keep && let Err(e) = self.server.remove(&temp) { tracing::warn!("{}: {temp} nicht gelöscht: {}", self.name, public(&e)); }
            result.map(|()| file)
        }).await
    }

    /// Archiv schreiben. Unter seinem Namen erscheint es erst mit `commit`.
    fn write(&self, tag: &str) -> Result<(String, NewFile)> {
        let file = loop {
            let file = format!("{}_{}{tag}.tar.gz", self.name, jiff::ZonedDateTime::now().strftime("%Y-%m-%d_%H-%M-%S"));
            // Nie ein Backup aus derselben Sekunde ersetzen
            if !self.dest.exists(&file)? { break file; }
            std::thread::sleep(Duration::from_millis(100));
        };
        // Je Server läuft nur ein Backup. Was hier halb fertig liegt, stammt von einem abgestürzten Panel
        for e in self.dest.list("")? { if e.name.starts_with('.') && e.name.ends_with(".tmp") { self.dest.remove(&e.name)?; } }
        let new = self.dest.create(&file)?;
        let mut tar = tar::Builder::new(GzEncoder::new(Room::new(new.file()?), Compression::fast()));
        // Dünne Dateien belegen nichts und können doch Terabytes vorgeben. Daran schriebe das Backup ohne Ende
        let (mut empty, mut left) = (true, self.server.capacity()?);
        for name in &self.source.names {
            let top = self.source.at(name);
            self.server.walk(&top, &mut |path, node| {
                empty = false;
                let at = path.strip_prefix(&self.source.parent).map_err(Error::internal)?;
                let mut h = Header::new_gnu();
                h.set_size(0);
                match node {
                    Node::Dir => {
                        h.set_entry_type(EntryType::Directory);
                        h.set_mode(0o755);
                        tar.append_data(&mut h, at, io::empty())
                    }
                    Node::File(f) => {
                        let meta = f.metadata()?;
                        left = left.checked_sub(meta.len()).ok_or_else(|| Error::bad("Die Dateien geben sich größer aus, als die Festplatte ist"))?;
                        h.set_size(meta.len());
                        h.set_mode(meta.mode() & 0o777);
                        h.set_mtime(meta.mtime().try_into().unwrap_or(0));
                        // Genau die angekündigte Länge, auch wenn der Server die Datei gerade ändert
                        tar.append_data(&mut h, at, f.take(meta.len()).chain(io::repeat(0)).take(meta.len()))
                    }
                    Node::Link(_) if path == Path::new(&top) => return Err(Error::bad(format!("„{top}“ ist ein Symlink. Bitte den echten Ordner als Quelle angeben"))),
                    Node::Link(target) => {
                        h.set_entry_type(EntryType::Symlink);
                        h.set_mode(0o777);
                        tar.append_link(&mut h, at, target)
                    }
                }.map_err(explain)
            })?;
        }
        if empty { return Err(Error::bad(format!("Nichts zu sichern, „{}“ gibt es noch nicht", self.source.at(&self.source.names[0])))); }
        tar.into_inner().and_then(GzEncoder::finish).map_err(explain)?;
        Ok((file, new))
    }

    /// Backup nach `<temp>/neu` entpacken. Rückgabe: die Ordner darin.
    fn extract(&self, file: &str, temp: &str) -> Result<BTreeSet<String>> {
        let broken = |e: io::Error| { tracing::debug!("{file}: {e}"); Error::bad("Das Backup ist beschädigt") };
        for d in ["neu", "alt"] { self.server.create_dir(format!("{temp}/{d}"))?; }
        let mut tar = tar::Archive::new(MultiGzDecoder::new(self.dest.open_file(file)?));
        let (mut found, mut unlimited) = (BTreeSet::new(), u64::MAX);
        for entry in tar.entries().map_err(broken)? {
            let mut entry = entry.map_err(broken)?;
            let path = entry.path().map_err(broken)?.into_owned();
            let top = path.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
            if !path.components().all(|c| matches!(c, Component::Normal(_))) { return Err(Error::bad("Ungültiger Pfad im Backup")); }
            if !self.source.names.contains(&top) { return Err(Error::bad(format!("Backup gehört zu einem anderen Weltnamen oder Ordner: {top}"))); }
            found.insert(top);
            let to = Path::new(temp).join("neu").join(&path);
            let kind = entry.header().entry_type();
            if kind.is_dir() { self.server.create_dir(&to)?; continue; }
            if let Some(parent) = to.parent() { self.server.create_dir(parent)?; }
            if kind.is_symlink() {
                self.server.link(&entry.link_name().map_err(broken)?.unwrap_or_default(), &to)?;
            } else if kind.is_file() || kind.is_gnu_sparse() {
                let (mode, time) = (entry.header().mode().map_err(broken)?, entry.header().mtime().map_err(broken)?);
                let new = self.server.create(&to)?;
                let out = new.file()?;
                archive::copy(&mut entry, &mut Room::new(new.file()?), &mut unlimited)?;
                out.set_permissions(Permissions::from_mode(mode & 0o777)).map_err(explain)?;
                if let Some(t) = UNIX_EPOCH.checked_add(Duration::from_secs(time)) { out.set_modified(t).map_err(explain)?; }
                new.commit_later()?;
            } else {
                return Err(Error::bad(format!("Nicht unterstützter Eintrag im Backup: {}", path.display())));
            }
        }
        // Erst am Ende des Datenstroms steht die Prüfsumme
        io::copy(&mut tar.into_inner(), &mut io::sink()).map_err(broken)?;
        if found.is_empty() { return Err(Error::bad("Das Backup ist leer")); }
        self.server.sync()?;
        Ok(found)
    }

    /// Alte Welt nach `<temp>/alt` schieben und `new` aus `<temp>/neu` an ihre Stelle, bei einem Fehler alles zurück.
    /// Geht auch das nicht, wird `keep` wahr: Dann liegt die alte Welt nur noch in `temp`.
    fn swap(&self, temp: &str, new: &BTreeSet<String>, keep: &mut bool) -> Result<()> {
        let mut done: Vec<(String, String)> = Vec::new();
        let mut step = |from: String, to: String| -> Result<()> { self.server.rename(&from, &to)?; done.push((from, to)); Ok(()) };
        let result = (|| {
            for n in &self.source.names { if self.server.exists(&self.source.at(n))? { step(self.source.at(n), format!("{temp}/alt/{n}"))?; } }
            for n in new { step(format!("{temp}/neu/{n}"), self.source.at(n))?; }
            Ok(())
        })();
        let Err(e) = result else { return Ok(()) };
        for (from, to) in done.iter().rev() {
            if self.server.rename(to, from).is_err() {
                *keep = true;
                return Err(Error::conflict(format!("{}. Die alte Welt liegt im Ordner {temp}/alt", public(&e))));
            }
        }
        Err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::Panel, model::Role, servers::tests::Test};
    use axum::{body::Body, http::{Request, StatusCode, header::COOKIE}};
    use serde_json::Value;
    use std::{collections::BTreeMap, fs, os::unix::fs::symlink};

    fn root(p: &Panel) -> PathBuf { p.state.config.data.join("servers/mc") }
    fn put(p: &Panel, path: &str, data: &str) {
        let to = root(p).join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, data).unwrap();
    }
    /// Alle Dateien im Serverordner außer denen aus `Test::new`.
    fn tree(p: &Panel) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        ServerDir::open(&root(p)).unwrap().walk(".", &mut |path, n| {
            let mut data = String::new();
            if let Node::File(mut f) = n { f.read_to_string(&mut data)?; }
            out.insert(path.strip_prefix(".").unwrap().display().to_string(), data);
            Ok(())
        }).unwrap();
        out.retain(|k, _| !["", "eula.txt", "server.jar"].contains(&k.as_str()));
        out
    }
    async fn get(t: &Test) -> Value { t.p.get("/api/servers/mc/backups", &t.chef).await.1 }
    async fn send(t: &Test, body: Value) -> (StatusCode, Value) { t.p.post("/api/servers/mc/backups", &t.chef, body).await }
    /// Auftrag abschicken und das Ende abwarten. Rückgabe: Erfolg und Text.
    async fn job(t: &Test, body: Value) -> (bool, String) {
        let (code, answer) = send(t, body).await;
        assert_eq!(code, StatusCode::OK, "{answer}");
        finished(t).await
    }
    async fn finished(t: &Test) -> (bool, String) {
        for _ in 0..500 {
            let j = get(t).await;
            if j["busy"] == false { return (j["last"]["ok"] == true, j["last"]["text"].as_str().unwrap().into()); }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("Backup endet nicht");
    }
    async fn backup(t: &Test) -> String {
        let (ok, text) = job(t, json!({"do": "run"})).await;
        assert!(ok, "{text}");
        text.strip_prefix("Backup fertig: ").unwrap().into()
    }
    /// Eigenes Archiv in den Backup-Ordner legen.
    fn plant(p: &Panel, build: impl FnOnce(&mut tar::Builder<GzEncoder<Vec<u8>>>)) -> String {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        build(&mut tar);
        let data = tar.into_inner().unwrap().finish().unwrap();
        fs::write(p.state.config.data.join("backups/mc/mc_2020-01-01_00-00-00.tar.gz"), data).unwrap();
        "mc_2020-01-01_00-00-00.tar.gz".into()
    }
    fn add(tar: &mut tar::Builder<GzEncoder<Vec<u8>>>, name: &str, kind: EntryType, data: &[u8]) {
        let mut h = Header::new_gnu();
        h.set_entry_type(kind);
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        // Ohne die Prüfung der Bibliothek, damit auch bösartige Namen gehen
        h.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        if kind.is_symlink() || kind.is_hard_link() { h.set_link_name("/etc/passwd").unwrap(); }
        h.set_cksum();
        tar.append(&h, data).unwrap();
    }

    #[tokio::test]
    async fn backup_and_restore() {
        let t = Test::new().await;
        assert!(!job(&t, json!({"do": "run"})).await.0, "noch keine Welt");
        put(&t.p, "world/level.dat", "alt");
        put(&t.p, &format!("world/{}/tief", "lang".repeat(40)), "x");
        put(&t.p, "world_nether/a", "n");
        put(&t.p, "plugins/b.jar", "bleibt");
        fs::set_permissions(root(&t.p).join("world_nether/a"), Permissions::from_mode(0o750)).unwrap();
        symlink("/etc", root(&t.p).join("world/link")).unwrap();
        fs::create_dir(root(&t.p).join("world/leer")).unwrap();
        let old = tree(&t.p);
        let file = backup(&t).await;
        let j = get(&t).await;
        assert_eq!((j["minecraft"].as_bool(), j["src"].as_str(), j["list"][0]["name"].as_str(), j["list"][0]["auto"].as_bool()), (Some(true), Some(""), Some(file.as_str()), Some(false)));
        assert_eq!(j["path"].as_str().unwrap(), t.p.state.config.data.join("backups").to_str().unwrap());
        let rest = t.p.state.config.data.join("backups/mc/.0123456789abcdef.tmp");
        fs::write(&rest, "halb").unwrap();
        put(&t.p, "world/level.dat", "neu");
        put(&t.p, "world/neu", "neu");
        put(&t.p, "world_the_end/x", "neu");
        put(&t.p, "plugins/b.jar", "geändert");
        assert_eq!(job(&t, json!({"do": "restore", "file": file})).await, (true, format!("Wiederhergestellt: {file}")));
        let mut want = old.clone();
        want.insert("plugins/b.jar".into(), "geändert".into());
        assert_eq!(tree(&t.p), want, "nur die Welt, ohne Reste");
        assert_eq!(fs::read_link(root(&t.p).join("world/link")).unwrap(), Path::new("/etc"));
        assert_eq!(fs::metadata(root(&t.p).join("world_nether/a")).unwrap().mode() & 0o777, 0o750);
        assert!(!rest.exists());
        // Der Stand davor ist gesichert und lässt sich genauso zurückholen
        let j = get(&t).await;
        let auto = j["list"].as_array().unwrap().iter().find(|b| b["auto"] == true).unwrap()["name"].clone();
        assert!(job(&t, json!({"do": "restore", "file": auto})).await.0);
        assert_eq!((tree(&t.p)["world/level.dat"].as_str(), tree(&t.p)["world_the_end/x"].as_str()), ("neu", "neu"));
        assert_eq!(t.state().await, "stopped");
        // Auch GNU tar kann das Backup lesen
        let out = std::process::Command::new("tar").arg("-tzf").arg(t.p.state.config.data.join("backups/mc").join(&file)).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("world/level.dat"));
    }

    #[tokio::test]
    async fn broken_backups_keep_the_world() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let good = backup(&t).await;
        let dir = t.p.state.config.data.join("backups/mc");
        let old = tree(&t.p);
        let check = async |file: String, why: &str| {
            let (ok, text) = job(&t, json!({"do": "restore", "file": file})).await;
            assert!(!ok && text.contains(why), "{text}");
            assert_eq!(tree(&t.p), old, "{why}");
        };
        let data = fs::read(dir.join(&good)).unwrap();
        let bad = "mc_2020-01-01_00-00-00.tar.gz";
        for cut in [0, 5, data.len() / 2, data.len() - 1] {
            fs::write(dir.join(bad), &data[..cut]).unwrap();
            check(bad.into(), "beschädigt").await;
        }
        // Nur die Prüfsumme am Ende stimmt nicht
        let mut wrong = data.clone();
        let at = wrong.len() - 8;
        wrong[at] ^= 1;
        fs::write(dir.join(bad), wrong).unwrap();
        check(bad.into(), "beschädigt").await;
        let file = EntryType::Regular;
        check(plant(&t.p, |_| {}), "leer").await;
        check(plant(&t.p, |x| add(x, "andere/a", file, b"1")), "anderen Weltnamen").await;
        check(plant(&t.p, |x| { add(x, "world/a", file, b"1"); add(x, "server.jar", file, b"1") }), "anderen Weltnamen").await;
        for name in ["world/../../x", "../x", "/world/x"] { check(plant(&t.p, |x| add(x, name, file, b"1")), "").await; }
        check(plant(&t.p, |x| add(x, "world/a", EntryType::Link, b"")), "Nicht unterstützt").await;
        check(plant(&t.p, |x| add(x, "world/a", EntryType::Block, b"")), "Nicht unterstützt").await;
        // Durch einen Symlink im Archiv hindurch schreiben
        check(plant(&t.p, |x| { add(x, "world", EntryType::Symlink, b""); add(x, "world/a", file, b"1") }), "").await;
    }

    /// Der Server täuscht mit einer dünnen Datei mehr vor, als auf die Platte passt.
    #[tokio::test]
    async fn sparse_files() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let size = ServerDir::open(&root(&t.p)).unwrap().capacity().unwrap();
        fs::File::create(root(&t.p).join("world/a")).unwrap().set_len(size + 1).unwrap();
        let (ok, text) = job(&t, json!({"do": "run"})).await;
        assert!(!ok && text.contains("größer aus"), "{text}");
        assert!(names(&t).is_empty(), "kein Rest");
    }

    #[tokio::test]
    async fn failed_swap_is_undone() {
        let t = Test::new().await;
        for (f, d) in [("world/a", "alt"), ("world_nether/a", "alt"), ("tmp/neu/world/a", "neu"), ("tmp/alt/x", "")] { put(&t.p, f, d); }
        let job = Job::new(&t.p.state, "mc").unwrap();
        let old = tree(&t.p);
        let mut keep = false;
        // `world` ist schon getauscht, wenn der zweite Ordner fehlt
        assert!(job.swap("tmp", &["world", "world_nether"].map(String::from).into(), &mut keep).is_err());
        assert_eq!((tree(&t.p), keep), (old, false));
        assert!(job.swap("tmp", &["world".to_owned()].into(), &mut keep).is_ok());
        assert_eq!((tree(&t.p)["world/a"].as_str(), tree(&t.p)["tmp/alt/world_nether/a"].as_str()), ("neu", "alt"));
    }

    #[tokio::test]
    async fn running_server() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let file = backup(&t).await;
        t.act("start", json!({})).await;
        assert_eq!(send(&t, json!({"do": "run"})).await.0, StatusCode::CONFLICT, "startet noch");
        t.wait("running").await;
        assert_eq!(send(&t, json!({"do": "restore", "file": file})).await.0, StatusCode::CONFLICT);
        assert_eq!(send(&t, json!({"do": "run"})).await.0, StatusCode::OK);
        let j = t.p.get("/api/servers/mc/log", &t.chef).await.1;
        assert_eq!((j["state"].as_str(), j["backup"].as_bool()), (Some("running"), Some(true)));
        for busy in [json!({"do": "run"}), json!({"do": "delete", "file": file}), json!({"do": "settings"})] { assert_eq!(send(&t, busy).await.0, StatusCode::CONFLICT); }
        assert!(finished(&t).await.0);
        assert_eq!(t.fake.inputs("mc"), ["save-off", "save-all flush", "save-on"]);
        assert_eq!(t.state().await, "running");
    }

    #[tokio::test]
    async fn server_ends_during_backup() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        t.act("start", json!({})).await;
        t.wait("running").await;
        let live = t.p.state.servers.get("mc");
        let (busy, running) = live.begin_backup(Phase::Backup).unwrap();
        assert!(running);
        live.expect_save();
        t.fake.end("mc");
        t.wait("backup").await; // belegt, bis das Backup fertig ist
        assert!(!live.save_off());
        assert_eq!(t.act("start", json!({})).await, StatusCode::CONFLICT);
        drop(busy);
        assert_eq!(t.state().await, "stopped");
        // Dasselbe von außen: Das Ergebnis wird verworfen
        t.act("start", json!({})).await;
        t.wait("running").await;
        assert_eq!(send(&t, json!({"do": "run"})).await.0, StatusCode::OK);
        t.fake.end("mc");
        assert!(!finished(&t).await.0);
        assert_eq!(get(&t).await["list"], json!([]));
        t.wait("stopped").await;
    }

    #[tokio::test]
    async fn target_folder() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let data = t.p.state.config.data.clone();
        let outside = crate::files::TestDir::new();
        let o = outside.0.to_str().unwrap().to_owned();
        let d = data.to_str().unwrap().to_owned();
        for (link, to) in [("daten", data.clone()), ("server", data.join("servers/mc/world"))] { symlink(to, outside.0.join(link)).unwrap(); }
        symlink(outside.0.join("srv"), root(&t.p).join("raus")).unwrap();
        let bad = [
            "relativ".into(), "/a\nb".into(), "/proc/x".into(), "/root/x".into(), d.clone(), format!("{d}/"), format!("{d}/servers"), format!("{d}/servers/mc"), format!("{d}/servers/mc/raus/.."),
            format!("{d}/servers/neu"), format!("{d}/state"), format!("{d}/backups/../servers/mc"), format!("{o}/../{}/servers", data.file_name().unwrap().to_str().unwrap()), format!("{o}/daten"), format!("{o}/daten/servers"), format!("{o}/server"),
        ];
        for path in bad { let r = send(&t, json!({"do": "settings", "path": path})).await; assert_eq!(r.0, StatusCode::BAD_REQUEST, "{path:?}"); }
        assert!(!data.join("servers/neu").exists() && !data.join("mc").exists() && !root(&t.p).join("mc").exists() && !root(&t.p).join("world/mc").exists());
        for src in ["../x", "/etc", "~/../x", "a/../..", ".", "~/", "a\nb"] { assert_eq!(send(&t, json!({"do": "settings", "src": src})).await.0, StatusCode::BAD_REQUEST, "{src:?}"); }
        assert_eq!(get(&t).await["path"], format!("{d}/backups"), "nichts übernommen");

        assert_eq!(send(&t, json!({"do": "settings", "path": format!("{o}/mit leer/x/../"), "src": "world"})).await.0, StatusCode::OK);
        let j = get(&t).await;
        assert_eq!((j["path"].as_str().unwrap(), j["src"].as_str()), (format!("{o}/mit leer").as_str(), Some("world")));
        let file = backup(&t).await;
        assert!(outside.0.join("mit leer/mc").join(&file).exists());
        // Nachträglich umgebogen: gilt sofort nicht mehr
        fs::remove_dir_all(outside.0.join("mit leer")).unwrap();
        symlink(data.join("servers"), outside.0.join("mit leer")).unwrap();
        assert_eq!(send(&t, json!({"do": "run"})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&t, json!({"do": "delete", "file": file})).await.0, StatusCode::NOT_FOUND);
        assert_eq!(get(&t).await["list"], json!([]));
        // Leer heißt Vorgabe, auch im gespeicherten Zustand
        assert_eq!(send(&t, json!({"do": "settings", "path": format!("{d}/backups"), "src": ""})).await.0, StatusCode::OK);
        assert!(fs::read_to_string(data.join("state/mc/backup.json")).unwrap().starts_with(r#"{"path":"","src":"","saved":"#));
    }

    fn names(t: &Test) -> Vec<String> {
        let mut all: Vec<_> = fs::read_dir(t.p.state.config.data.join("backups/mc")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    }

    #[tokio::test]
    async fn oldest_backups_are_deleted() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let first = backup(&t).await;
        let dir = t.p.state.config.data.join("backups/mc");
        for day in 1..=4 { fs::write(dir.join(format!("mc_2020-01-0{day}_00-00-00.tar.gz")), "x").unwrap(); }
        fs::write(dir.join("mc_2020-01-05_00-00-00_vor-wiederherstellung.tar.gz"), "x").unwrap();
        for other in ["notiz.txt", "zwei_2019-01-01_00-00-00.tar.gz"] { fs::write(dir.join(other), "x").unwrap(); }
        assert_eq!(send(&t, json!({"do": "plan", "every": 0, "keep": 3})).await.0, StatusCode::OK);
        assert_eq!(names(&t).len(), 8, "erst das nächste Backup räumt auf");
        // Scheitert es, bleibt alles liegen
        fs::rename(root(&t.p).join("world"), root(&t.p).join("weg")).unwrap();
        assert!(!job(&t, json!({"do": "run"})).await.0);
        assert_eq!(names(&t).len(), 8);
        fs::rename(root(&t.p).join("weg"), root(&t.p).join("world")).unwrap();
        let second = backup(&t).await;
        let mut want = vec!["mc_2020-01-05_00-00-00_vor-wiederherstellung.tar.gz".to_owned(), first, second.clone(), "notiz.txt".into(), "zwei_2019-01-01_00-00-00.tar.gz".into()];
        want.sort();
        assert_eq!(names(&t), want);
        assert!(t.p.audit().contains(&(audit::PANEL.into(), "Ältestes Backup gelöscht: mc_2020-01-01_00-00-00.tar.gz".into(), String::new())));
        // Auch bei verstellter Uhr löscht ein Backup nie sich selbst
        for f in names(&t) { if f != second { fs::remove_file(dir.join(f)).unwrap(); } }
        fs::write(dir.join("mc_2999-01-01_00-00-00.tar.gz"), "x").unwrap();
        send(&t, json!({"do": "plan", "keep": "1"})).await;
        let last = backup(&t).await;
        assert_eq!(names(&t), [last]);
        // Der Speicherort ändert daran nichts
        send(&t, json!({"do": "settings", "src": "world"})).await;
        assert_eq!(get(&t).await["keep"], 1);
    }

    #[tokio::test]
    async fn scheduled_backups() {
        let t = Test::new().await;
        let count = async || get(&t).await["list"].as_array().unwrap().len();
        let settings = || Settings::load(&t.p.state, "mc").unwrap();
        let overdue = || { Settings::change(&t.p.state, "mc", |x| x.next = 1).unwrap(); };
        let logged = || t.p.audit().into_iter().filter(|x| x.1 == "Automatisches Backup erstellt").map(|x| (x.0, x.2)).collect::<Vec<_>>();
        run_due(&t.p.state).await;
        assert_eq!(count().await, 0, "aus ist die Vorgabe");
        assert_eq!(get(&t).await["next"], Value::Null);
        for bad in [json!(9), json!(-1), json!(525_601), json!("x"), json!(1.5), json!([])] { assert_eq!(send(&t, json!({"do": "plan", "every": bad})).await.0, StatusCode::BAD_REQUEST, "{bad}"); }
        assert_eq!(send(&t, json!({"do": "plan", "every": 60, "keep": 1001})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&t, json!({"do": "plan", "every": 60, "keep": 2})).await.0, StatusCode::OK);
        run_due(&t.p.state).await;
        assert!(logged().is_empty(), "ohne Welt nichts zu tun");

        put(&t.p, "world/level.dat", "1");
        overdue();
        run_due(&t.p.state).await;
        assert_eq!((count().await, logged()), (1, vec![(audit::PANEL.into(), String::new())]));
        assert!(get(&t).await["last"]["text"].as_str().unwrap().starts_with("Automatisches Backup fertig: "));
        let wait = settings().next - audit::now();
        assert!((3500..=3600).contains(&wait), "{wait}");
        run_due(&t.p.state).await;
        assert_eq!(count().await, 1, "noch nicht wieder fällig");

        // Aus und unverändert: keine Kopien, auch wenn die Zeit um ist
        let level = fs::File::options().write(true).open(root(&t.p).join("world/level.dat")).unwrap();
        level.set_modified(UNIX_EPOCH + Duration::from_secs(1000)).unwrap();
        overdue();
        run_due(&t.p.state).await;
        assert_eq!(count().await, 1);
        assert!(settings().next > audit::now());
        // Ist keines mehr da, kommt trotzdem eines
        let file = names(&t)[0].clone();
        assert_eq!(send(&t, json!({"do": "delete", "file": file})).await.0, StatusCode::OK);
        overdue();
        run_due(&t.p.state).await;
        assert_eq!(count().await, 1);

        // Startet er gerade, wird gewartet. Laufend wird immer gesichert, höchstens zwei bleiben
        overdue();
        t.act("start", json!({})).await;
        run_due(&t.p.state).await;
        assert_eq!((count().await, settings().next), (1, 1));
        t.wait("running").await;
        for _ in 0..3 { overdue(); run_due(&t.p.state).await; assert_eq!(count().await, 2); }
        assert_eq!(t.fake.inputs("mc")[..3], ["save-off", "save-all flush", "save-on"]);

        // Fehlschlag: steht im Protokoll, der nächste Versuch kommt spätestens nach einer Stunde
        send(&t, json!({"do": "plan", "every": 1440, "keep": 2})).await;
        assert!(settings().next - audit::now() > 86_000);
        fs::remove_dir_all(root(&t.p).join("world")).unwrap();
        overdue();
        run_due(&t.p.state).await;
        assert!(logged().iter().any(|x| x.1.contains("Nichts zu sichern")));
        assert!((3500..=3600).contains(&(settings().next - audit::now())));
        assert_eq!(count().await, 2);

        // Die Uhr wurde zurückgestellt
        assert!(Settings { every: 60, next: audit::now() + 9999, ..Default::default() }.due(audit::now()));
        send(&t, json!({"do": "plan", "every": 0, "keep": 2})).await;
        overdue();
        run_due(&t.p.state).await;
        assert_eq!(count().await, 2);
    }

    #[tokio::test]
    async fn sources() {
        let t = Test::new().await;
        put(&t.p, "server.properties", "level-name=meine welt\n");
        put(&t.p, "meine welt/a", "1");
        put(&t.p, "daten/spiel/x", "2");
        backup(&t).await;
        put(&t.p, "server.properties", "level-name=../../state\n");
        assert_eq!(send(&t, json!({"do": "run"})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&t, json!({"do": "settings", "src": "~/daten/spiel/"})).await.0, StatusCode::OK);
        let file = backup(&t).await;
        put(&t.p, "daten/spiel/x", "3");
        put(&t.p, "daten/y", "4");
        assert!(job(&t, json!({"do": "restore", "file": file})).await.0);
        assert_eq!((tree(&t.p)["daten/spiel/x"].as_str(), tree(&t.p)["daten/y"].as_str()), ("2", "4"));
        // Der Server ersetzt die Quelle durch einen Link nach draußen
        fs::remove_dir_all(root(&t.p).join("daten")).unwrap();
        symlink("../../state", root(&t.p).join("daten")).unwrap();
        assert!(!job(&t, json!({"do": "run"})).await.0);
        fs::remove_file(root(&t.p).join("daten")).unwrap();
        fs::create_dir(root(&t.p).join("daten")).unwrap();
        symlink("../../../state", root(&t.p).join("daten/spiel")).unwrap();
        let (ok, text) = job(&t, json!({"do": "run"})).await;
        assert!(!ok && text.contains("Symlink"), "{text}");

        let steam = |game: &str, cmd: &str| default_src(&serde_json::from_value(json!({"name": "s", "type": "steam", "game": game, "port": 1, "cmd": cmd})).unwrap());
        assert_eq!((steam("rust", ""), steam("sm", "env -C WS/Binaries/Linux ./WSServer"), steam("valheim", "x -savedir welt")), ("server".into(), "WS/Saved".into(), "welt".into()));
        assert_eq!(steam("valheim", "x"), "~/.config/unity3d/IronGate/Valheim");
        assert_eq!((steam("x", "env -C Engine/Binaries/Linux ./a"), steam("x", "./a")), (String::new(), String::new()));
    }

    #[tokio::test]
    async fn download_delete_and_rights() {
        let t = Test::new().await;
        put(&t.p, "world/level.dat", "alt");
        let file = backup(&t).await;
        let path = format!("/api/servers/mc/backups/{file}");
        let load = async |path: &str, cookie: &str| t.p.send(Request::get(path).header(COOKIE, cookie).body(Body::empty()).unwrap()).await;
        let (code, headers, body) = load(&path, &t.chef).await;
        assert_eq!((code, headers["content-disposition"].to_str().unwrap()), (StatusCode::OK, format!("attachment; filename=\"{file}\"").as_str()));
        assert_eq!((headers["content-length"].to_str().unwrap(), &body), (body.len().to_string().as_str(), &fs::read(t.p.state.config.data.join("backups/mc").join(&file)).unwrap()));
        for (bad, code) in [("..%2F..%2Fpanel.db", 400), ("%2Fetc%2Fpasswd", 400), ("zwei_2020-01-01_00-00-00.tar.gz", 400), ("mc_2020-01-01_00-00-00.tar.gz", 404)] {
            assert_eq!(load(&format!("/api/servers/mc/backups/{bad}"), &t.chef).await.0.as_u16(), code, "{bad}");
        }
        for bad in ["../../panel.db", "", "mc_ü020-01-01_00-00-00.tar.gz"] { assert_eq!(send(&t, json!({"do": "delete", "file": bad})).await.0, StatusCode::BAD_REQUEST); }
        assert_eq!(send(&t, json!({"do": "quatsch"})).await.0, StatusCode::BAD_REQUEST);

        t.p.user("lena", Role::User);
        let lena = t.p.session("lena");
        assert_eq!(load(&path, &lena).await.0, StatusCode::NOT_FOUND);
        t.p.grant("lena", "mc", "start stop restart console");
        assert_eq!(load(&path, &lena).await.0, StatusCode::FORBIDDEN);
        assert_eq!(t.p.get("/api/servers/mc/backups", &lena).await.0, StatusCode::FORBIDDEN);
        for what in ["run", "restore", "delete", "settings", "plan"] { assert_eq!(t.p.post("/api/servers/mc/backups", &lena, json!({"do": what, "file": file})).await.0, StatusCode::FORBIDDEN); }

        t.p.grant("lena", "mc", "backup");
        assert_eq!(t.p.post("/api/servers/mc/backups", &lena, json!({"do": "plan", "keep": 1})).await.0, StatusCode::FORBIDDEN);
        t.p.grant("lena", "mc", "backup restore");
        assert_eq!(t.p.post("/api/servers/mc/backups", &lena, json!({"do": "plan", "every": 90, "keep": 1})).await.0, StatusCode::OK);

        assert_eq!(send(&t, json!({"do": "delete", "file": file})).await.0, StatusCode::OK);
        assert_eq!(get(&t).await["list"], json!([]));
        let log = t.p.audit();
        for (user, what, error) in [
            ("chef", format!("Backup heruntergeladen: {file}"), ""), ("lena", format!("Backup heruntergeladen: {file}"), "Dafür fehlt dir auf diesem Server die Berechtigung"),
            ("chef", format!("Backup gelöscht: {file}"), ""), ("lena", "Backup erstellt".into(), "Dafür fehlt dir auf diesem Server die Berechtigung"),
            ("lena", "Automatische Backups geändert: Abstand 90 min, höchstens 1".into(), ""),
        ] { assert!(log.contains(&(user.into(), what.clone(), error.into())), "{what} fehlt: {log:?}"); }
    }
}
