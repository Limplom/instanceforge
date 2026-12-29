//! Platz auf der Festplatte: Grenze je Server und Schutz für alle, wenn die Platte voll läuft.
//!
//! Serverordner sind normale Ordner, und das Panel läuft ohne Root. Eine Grenze im Dateisystem (Quota, Abbild je Server)
//! geht damit nicht, also misst das Panel und hält an, wer zu viel schreibt. Ordner zu zählen ist teuer, der freie Platz
//! der Platte kostet nichts. Er bestimmt deshalb, wann neu gezählt wird: Schreibt jemand viel, muss er sinken.
//!
//! Eine schnelle Platte nimmt mehrere GB in der Sekunde an, und `fallocate` belegt alles in einem Augenblick. Dafür liegt
//! eine Reserve bereit (`BALLAST`), die das Panel freigibt, wenn trotzdem nichts mehr geht.
use super::manager::{self, Live, spec};
use crate::{audit, error::{Error, Result}, files::{Free, Size}, model::ServerSpec, runtime::ContainerSpec, state::AppState};
use axum::http::StatusCode;
use std::{collections::VecDeque, sync::Mutex, time::{Duration, Instant}};

/// Ein GB der Einstellung.
pub const GB: u64 = if cfg!(test) { 1 << 20 } else { 1 << 30 };
/// Wer in dieser Zeit am meisten gewachsen ist, wird angehalten, wenn die Platte voll läuft.
const WINDOW: Duration = Duration::from_secs(600);
/// So viel Platz hält das Panel für seine Datenbank zurück: genug, um sich anzumelden und aufzuräumen.
const BALLAST: u64 = 64 << 20;
const BALLAST_FILE: &str = "reserve";
/// So lange wartet das Panel bei fast voller Platte, bis alle Ordner gezählt sind.
const PATIENCE: Duration = Duration::from_secs(5);
/// So lange darf ein Server zum Beenden brauchen, wenn sein Platz voll ist.
const STOPPING: Duration = Duration::from_secs(300);

/// Werte der letzten `WINDOW`, dazu der letzte davor.
#[derive(Default)]
struct Past(VecDeque<(Instant, u64)>);
impl Past {
    fn push(&mut self, at: Instant, value: u64) {
        self.0.push_back((at, value));
        while self.0.get(1).is_some_and(|x| at.duration_since(x.0) >= WINDOW) { self.0.pop_front(); }
    }
    fn now(&self) -> u64 { self.0.back().map_or(0, |x| x.1) }
    /// Zuwachs seit dem tiefsten Stand: Wer erst löscht und dann schreibt, wächst auch.
    fn grown(&self) -> u64 { self.now() - self.0.iter().map(|x| x.1).min().unwrap_or(0) }
    fn lost(&self) -> u64 { self.0.iter().map(|x| x.1).max().unwrap_or(0) - self.now() }
}

/// Was über den Platz eines Servers bekannt ist.
#[derive(Default)]
pub struct Track {
    size: Option<Size>,
    /// Wann zuletzt gezählt wurde, wie lange das dauerte und was dabei auf der Platte frei war.
    counted: Option<(Instant, Duration, Free)>,
    counting: bool,
    /// Das Panel hat selbst etwas am Ordner geändert.
    stale: bool,
    bytes: Past,
    files: Past,
    /// Laut Laufzeit auf die Platte geschrieben, siehe `culprit`.
    written: Past,
    warned: bool,
    halted: Option<Halted>,
}
#[derive(Clone, Copy)]
struct Halted { at: Instant, bytes: u64, killed: bool }

impl Track {
    pub fn bytes(&self) -> Option<u64> { self.size.map(|s| s.bytes) }
    pub fn touch(&mut self) { self.stale = true; }
    /// Neuer Lauf: Was vorher war, zählt nicht mehr als Wachstum.
    pub fn restart(&mut self) { (self.bytes, self.files, self.written, self.halted, self.warned) = Default::default(); self.stale = true; }

    fn record(&mut self, start: Instant, size: Size, free: Free) {
        self.bytes.push(start, size.bytes);
        self.files.push(start, size.files);
        (self.size, self.counted, self.counting) = (Some(size), Some((start, start.elapsed(), free)), false);
    }

    /// Neu zählen? `active`: Der Server läuft oder lädt.
    fn due(&self, active: bool, free: &Free, limit: Option<u64>) -> bool {
        if self.counting { return false; }
        let (Some((at, took, then)), Some(size)) = (self.counted, self.size) else { return true };
        let (since, tight) = (at.elapsed(), tight(free));
        // Das Zählen selbst soll den Rechner nicht auslasten
        if since < took * if tight { 1 } else { 4 } { return false; }
        if self.stale || since >= if active { (took * 50).max(Duration::from_secs(if limit.is_some() { 10 } else { 60 })) } else { (took * 200).max(WINDOW) } { return true; }
        // So viel darf sich auf der Platte ändern, ohne dass es diesen Server betreffen könnte
        let near = free.bytes < 10 * free.keep;
        let step = match limit.filter(|_| active) {
            Some(limit) => (limit.saturating_sub(size.bytes) / 4).clamp(GB / 16, GB),
            None if active && near => (free.keep / 16).max(1),
            None if active => u64::MAX,
            None => GB,
        };
        let moved = if active { then.bytes.saturating_sub(free.bytes) } else { then.bytes.abs_diff(free.bytes) };
        moved >= step || active && free.files < 10 * free.keep_files && then.files.saturating_sub(free.files) >= free.keep_files / 4
    }
    /// Seit dem letzten Zählen verschwand noch mehr Platz, als `lost` erklären könnte.
    fn behind(&self, free: &Free, lost: u64) -> bool {
        self.counting || self.counted.is_none_or(|(.., then)| then.bytes.saturating_sub(free.bytes) > (lost / 4).max(free.keep / 16) || then.files.saturating_sub(free.files) > free.keep_files / 2)
    }
}

/// Unter dieser Grenze hält das Panel an, wer am meisten wächst. Das Dreifache dessen, was Uploads und Backups freilassen.
fn tight(f: &Free) -> bool { f.bytes < 3 * f.keep || f.files < 3 * f.keep_files }
/// Ab hier wird gewarnt.
fn low(f: &Free) -> bool { f.bytes < 4 * f.keep || f.files < 4 * f.keep_files }
/// Ab hier bleibt keine Zeit mehr für sauberes Beenden, und nichts startet mehr.
fn critical(f: &Free) -> bool { f.bytes < f.keep / 2 || f.files < f.keep_files / 2 }

fn free(state: &AppState) -> Result<Free> {
    #[cfg(test)]
    if let Some(f) = *state.servers.space.pretend.lock().unwrap() { return Ok(f); }
    Ok(Free::at(&manager::root(state)).or_else(|_| Free::at(&state.config.data))?)
}

/// Stand der ganzen Platte, gehört zu `Manager`.
pub struct Space {
    low: std::sync::atomic::AtomicBool,
    /// Beim Hochfahren sollen nicht alle Ordner zugleich gezählt werden.
    turns: tokio::sync::Semaphore,
    past: Mutex<(Past, Option<Instant>)>,
    #[cfg(test)]
    pub pretend: Mutex<Option<Free>>,
}
impl Default for Space {
    fn default() -> Self {
        Self { low: Default::default(), turns: tokio::sync::Semaphore::new(4), past: Default::default(), #[cfg(test)] pretend: Default::default() }
    }
}

fn limit(spec: &ServerSpec) -> Option<u64> { spec.disk.map(|gb| u64::from(gb) * GB) }
fn no_room(text: impl Into<String>) -> Error { Error::User(StatusCode::INSUFFICIENT_STORAGE, text.into()) }
pub fn is_no_room(e: &Error) -> bool { matches!(e, Error::User(StatusCode::INSUFFICIENT_STORAGE, _)) }

/// Beim Laden hilft Aufräumen meist nicht, das halb Geladene ist danach schon weg.
pub const JOB_TEXT: &str = "Das Laden wurde abgebrochen, weil der Speicherplatz dieses Servers nicht reicht. Ein Admin kann in den Einstellungen mehr erlauben.";
/// Meldung über die eigene Grenze? Ob sie noch stimmt, weiß `over`.
pub fn own_limit(text: &str) -> bool { text.starts_with("Der Speicherplatz dieses Servers ist voll") }

fn full_text(gb: u32) -> String {
    format!("Der Speicherplatz dieses Servers ist voll, erlaubt sind {gb} GB. Lösche etwas unter „Dateien“, oder ein Admin erlaubt in den Einstellungen mehr. Vorher startet er nicht.")
}

/// Meldung, wenn ein Server nach der letzten Zählung über seiner Grenze liegt.
pub fn over(spec: &ServerSpec, live: &Live) -> Option<String> {
    let bytes = live.disk().bytes()?;
    spec.disk.filter(|_| limit(spec).is_some_and(|l| bytes >= l)).map(full_text)
}

/// Hinweis für die Oberfläche, bevor etwas angehalten wird.
pub fn warning(state: &AppState, spec: &ServerSpec, live: &Live) -> Option<String> {
    let bytes = live.disk().bytes().unwrap_or(0);
    if let (Some(gb), Some(l)) = (spec.disk, limit(spec)) && bytes >= l / 10 * 9 && bytes < l { return Some(nearly_full(bytes, l, gb)); }
    state.servers.space.low.load(std::sync::atomic::Ordering::Relaxed).then(|| LOW.into())
}
const LOW: &str = "Auf der Festplatte des Rechners ist kaum noch Platz. Bitte aufräumen, sonst hält das Panel den Server an, der am meisten wächst.";
fn nearly_full(bytes: u64, limit: u64, gb: u32) -> String {
    format!("Der Speicherplatz dieses Servers ist zu {} % voll, erlaubt sind {gb} GB. Ist er ganz voll, hält das Panel den Server an.", bytes * 100 / limit.max(1))
}

/// So viele Bytes darf das Panel noch in den Ordner schreiben.
pub fn left(state: &AppState, name: &str) -> u64 {
    let Some(limit) = spec(state, name).ok().as_ref().and_then(limit) else { return u64::MAX };
    limit.saturating_sub(state.servers.get(name).disk().bytes().unwrap_or(0))
}

/// Darf der Server starten oder etwas laden? Zählt neu, wenn er eine Grenze hat: Vielleicht wurde gerade aufgeräumt.
pub async fn check(state: &AppState, spec: &ServerSpec) -> Result<()> {
    if critical(&free(state)?) { return Err(no_room("Auf der Festplatte des Rechners ist fast nichts mehr frei. Bitte zuerst aufräumen")); }
    if spec.disk.is_none() { return Ok(()); }
    count(state, &spec.name).await?;
    over(spec, &state.servers.get(&spec.name)).map_or(Ok(()), |text| Err(no_room(text)))
}

/// Ordner zählen und das Ergebnis merken.
async fn count(state: &AppState, name: &str) -> Result<()> {
    let _turn = state.servers.space.turns.acquire().await.map_err(Error::internal)?;
    let (live, free, start) = (state.servers.get(name), free(state)?, Instant::now());
    live.disk().stale = false;
    let dir = manager::dir(state, name)?;
    let size = tokio::task::spawn_blocking(move || dir.size()).await.map_err(Error::internal)?;
    live.disk().record(start, size, free);
    Ok(())
}

/// Auftrag im Container ausführen, etwa SteamCMD. Geht der Platz aus, bricht er ab; der Container ist dann schon weg.
pub async fn run_job(state: &AppState, live: &Live, job: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64> {
    let spec = spec(state, &job.server)?;
    check(state, &spec).await?;
    let halted = live.halted.notified();
    tokio::pin!(halted);
    halted.as_mut().enable();
    {
        let _working = live.working();
        tokio::select! { r = state.runtime.run(job, line) => return r, () = &mut halted => {} }
    }
    // Wartet das Aufräumen ab
    state.runtime.remove(&job.server).await?;
    live.disk().touch();
    Err(no_room("Abgebrochen, weil der Speicherplatz nicht reicht"))
}

/// Prüft, solange das Panel läuft.
pub async fn watch(state: AppState) {
    loop {
        let pause = match tick(&state).await { Ok(p) => p, Err(e) => { tracing::error!("Speicherplatz nicht prüfbar: {}", manager::public(&e)); Duration::from_secs(5) } };
        tokio::time::sleep(pause).await;
    }
}

/// Stand eines Servers, der gerade läuft oder lädt.
struct View { name: String, bytes: u64, files: u64, written: u64, behind: bool, halted: Option<Halted> }

/// Einmal prüfen. Rückgabe: Pause bis zum nächsten Mal.
pub async fn tick(state: &AppState) -> Result<Duration> {
    let (free, now) = (free(state)?, Instant::now());
    let space = &state.servers.space;
    let (lost, waited) = {
        let mut p = space.past.lock().unwrap_or_else(|e| e.into_inner());
        p.0.push(now, free.bytes);
        if tight(&free) { p.1.get_or_insert(now); } else { p.1 = None; }
        (p.0.lost(), p.1.is_some_and(|t| t.elapsed() >= PATIENCE))
    };
    let was_low = space.low.load(std::sync::atomic::Ordering::Relaxed);
    let is_low = low(&free) || was_low && (free.bytes < 5 * free.keep || free.files < 5 * free.keep_files);
    space.low.store(is_low, std::sync::atomic::Ordering::Relaxed);
    if is_low && !was_low { tracing::warn!("Nur noch {} MB und {} Dateien auf der Festplatte frei", free.bytes >> 20, free.files); }

    let (mut views, mut close) = (Vec::new(), false);
    for spec in manager::all(state)? {
        let live = state.servers.get(&spec.name);
        let (active, limit) = (live.active(), limit(&spec));
        if active && is_low && !was_low { live.log(format!("[Panel] {LOW}")); }
        let written = live.usage().map(|u| u.written_bytes);
        let mut t = live.disk();
        if !active { t.halted = None; }
        if let Some(w) = written.filter(|w| *w != t.written.now()) { t.written.push(now, w); }
        if t.due(active, &free, limit) {
            t.counting = true;
            let (state, name, live) = (state.clone(), spec.name.clone(), live.clone());
            tokio::spawn(async move { if let Err(e) = count(&state, &name).await { tracing::debug!("{name}: {e}"); live.disk().counting = false; } });
        }
        if !active { continue; }
        let bytes = t.bytes().unwrap_or(0);
        let mut halt = None;
        if let (Some(limit), Some(gb)) = (limit, spec.disk) {
            close |= bytes + 8 * GB > limit;
            if bytes < limit / 100 * 85 { t.warned = false; }
            if bytes >= limit / 10 * 9 && bytes < limit && !t.warned {
                t.warned = true;
                live.log(format!("[Panel] {}", nearly_full(bytes, limit, gb)));
            }
            if bytes >= limit && t.halted.is_none() { halt = Some(full_text(gb)); }
        }
        // Angehalten, schreibt aber weiter
        let hard = t.halted.is_some_and(|h| !h.killed && (bytes >= h.bytes + GB || critical(&free) || h.at.elapsed() >= STOPPING));
        if hard && let Some(h) = &mut t.halted { h.killed = true; }
        if halt.is_some() { t.halted = Some(Halted { at: now, bytes, killed: false }); }
        views.push(View { name: spec.name.clone(), bytes: t.bytes.grown(), files: t.files.grown(), written: t.written.grown(), behind: t.behind(&free, lost), halted: t.halted });
        drop(t);
        if let Some(text) = halt { stop(state, &spec.name, text, false); } else if hard { stop(state, &spec.name, String::new(), true); }
    }

    if let Some(v) = culprit(&free, lost, waited, &views) {
        let (live, now_) = (state.servers.get(&v.name), critical(&free));
        { let mut t = live.disk(); t.halted = Some(Halted { at: now, bytes: t.bytes().unwrap_or(0), killed: now_ }); }
        stop(state, &v.name, "Die Festplatte des Rechners ist fast voll, und dieser Server ist zuletzt am meisten gewachsen. Das Panel hat ihn angehalten, damit alles andere weiterläuft.".into(), now_);
    }
    let settled = waited || views.iter().all(|v| v.halted.is_none() && !v.behind);
    if let Err(e) = ballast(state, &free, settled) { tracing::warn!("Reserve: {e}"); }
    Ok(Duration::from_millis(if close || free.bytes < 20 * free.keep || free.files < 20 * free.keep_files { 250 } else { 1000 }))
}

/// Wer füllt die Platte? `lost`: So viel ist in letzter Zeit verschwunden. Lieber niemand als der Falsche: Wer nicht wächst,
/// wird nie angehalten, und solange noch gezählt wird, nur jemand, der mindestens die Hälfte erklärt.
fn culprit<'a>(free: &Free, lost: u64, waited: bool, all: &'a [View]) -> Option<&'a View> {
    if !tight(free) { return None; }
    // Einer nach dem anderen: Vielleicht reicht es schon, sobald er beendet ist
    if !critical(free) && all.iter().any(|v| v.halted.is_some_and(|h| h.at.elapsed() < Duration::from_secs(60))) { return None; }
    let open = || all.iter().filter(|v| v.halted.is_none());
    let sure = waited || !all.iter().any(|v| v.behind);
    // Ginge es so weiter, wäre die Platte in einer halben Stunde voll, bei sehr wenig Platz in gut drei Stunden
    let factor = |tight: bool| if tight { 20 } else { 3 };
    let danger = |grown: u64, free: u64, keep: u64| grown >= (keep / 64).max(1) && grown.saturating_mul(factor(free < keep)) >= free;
    if free.files < 3 * free.keep_files && let Some(v) = open().max_by_key(|v| v.files).filter(|v| sure && danger(v.files, free.files, free.keep_files)) { return Some(v); }
    if free.bytes >= 3 * free.keep { return None; }
    if let Some(v) = open().max_by_key(|v| v.bytes).filter(|v| (sure || v.bytes >= lost / 2) && danger(v.bytes, free.bytes, free.keep)) { return Some(v); }
    // In den Ordnern ist es nicht zu finden, etwa weil jemand in eine schon gelöschte Datei schreibt. Dann zählt, was die Laufzeit gemessen hat
    let known: u64 = all.iter().map(|v| v.bytes).sum();
    open().max_by_key(|v| v.written).filter(|v| sure && known < lost / 2 && v.written >= lost / 2 && danger(v.written.min(lost), free.bytes, free.keep))
}

/// Anhalten, ohne die Prüfung aufzuhalten.
fn stop(state: &AppState, name: &str, text: String, now: bool) {
    let (state, name) = (state.clone(), name.to_owned());
    tokio::spawn(async move {
        let result = manager::halt(&state, &name, &text, now).await;
        let what = if now { "Server sofort beendet, der Speicherplatz ist voll" } else { "Server angehalten, der Speicherplatz ist voll" };
        // Ist die Platte ganz voll, geht der Eintrag erst, wenn der Server zu Ende ist
        let live = state.servers.get(&name);
        for _ in 0..600 { if !live.active() { break; } tokio::time::sleep(Duration::from_millis(100)).await; }
        let _ = audit::record_result(&state, audit::PANEL, &name, what, result);
    });
}

/// Reserve anlegen, solange genug frei ist, und hergeben, wenn nichts mehr frei ist. `settled`: Es schreibt niemand mehr so schnell weiter.
fn ballast(state: &AppState, free: &Free, settled: bool) -> std::io::Result<()> {
    let path = state.config.data.join(BALLAST_FILE);
    let size = BALLAST.min(free.keep / 4);
    let there = path.exists();
    if there && settled && free.bytes < size / 2 {
        std::fs::remove_file(path)?;
        tracing::warn!("Die Festplatte ist voll, das Panel hat seine Reserve von {} MB freigegeben", size >> 20);
    } else if !there && !low(free) {
        let file = std::fs::File::create(&path)?;
        if let Err(e) = rustix::fs::fallocate(&file, rustix::fs::FallocateFlags::empty(), 0, size) {
            // ZFS kann das nicht. Die leere Datei verhindert, dass es das Panel jede Sekunde wieder versucht
            tracing::warn!("Auf diesem Dateisystem kann das Panel keinen Platz für sich zurückhalten: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::servers::tests::Test;
    use serde_json::{Value, json};
    use std::sync::atomic::Ordering;

    const KEEP: u64 = GB;
    fn space(t: &Test, bytes: u64) { *t.p.state.servers.space.pretend.lock().unwrap() = Some(Free { bytes, keep: KEEP, files: u64::MAX, keep_files: 0 }); }
    fn put(t: &Test, server: &str, file: &str, size: u64) { std::fs::write(t.p.state.config.data.join("servers").join(server).join(file), vec![1; size as usize]).unwrap(); }
    /// Alle Ordner neu zählen und danach urteilen.
    async fn look(t: &Test) {
        let all: Vec<_> = manager::all(&t.p.state).unwrap().into_iter().map(|s| t.p.state.servers.get(&s.name)).collect();
        for l in &all { l.disk().touch(); }
        for _ in 0..2 {
            tick(&t.p.state).await.unwrap();
            // Nach einer langsamen Zählung wartet das Panel, bevor es wieder zählt
            while all.iter().any(|l| { let t = l.disk(); t.counting || t.stale }) { tokio::time::sleep(Duration::from_millis(5)).await; tick(&t.p.state).await.unwrap(); }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    async fn info(t: &Test, server: &str) -> Value { t.p.get(&format!("/api/servers/{server}/log"), &t.chef).await.1 }
    async fn post(t: &Test, path: &str, body: Value) -> (u16, String) {
        let (code, j) = t.p.post(&format!("/api/servers/{path}"), &t.chef, body).await;
        (code.as_u16(), j["error"].as_str().unwrap_or_default().into())
    }
    async fn wait(t: &Test, server: &str, want: &str) {
        for _ in 0..200 { if info(t, server).await["state"] == want { return; } tokio::time::sleep(Duration::from_millis(10)).await; }
        panic!("{server}: {}", info(t, server).await);
    }
    async fn add(t: &Test, name: &str, port: u16) {
        assert_eq!(t.p.post("/api/servers", &t.chef, json!({"name": name, "type": "manual", "ram": 1, "port": port, "eula": true, "disk": ""})).await.0, StatusCode::OK);
        put(t, name, "server.jar", 1);
        run(t, name).await;
    }
    async fn run(t: &Test, name: &str) { assert_eq!(post(t, &format!("{name}/start"), json!({})).await, (200, String::new())); wait(t, name, "running").await; }
    async fn allow(t: &Test, gb: &str) -> u16 { post(t, "mc/port", json!({"port": "25565", "ram": "2", "cores": "", "disk": gb})).await.0 }

    #[tokio::test]
    async fn own_limit() {
        let t = Test::new().await;
        space(&t, 1000 * GB);
        for bad in ["0", "-1", "1.5", "x", "1000001"] { assert_eq!(allow(&t, bad).await, 400, "{bad}"); }
        assert_eq!(allow(&t, "10").await, 200);
        assert!(t.p.audit().iter().any(|a| a.1.contains("Speicherplatz in GB: – → 10")));
        run(&t, "mc").await;
        look(&t).await;
        let j = info(&t, "mc").await;
        assert!(j["stored"].as_u64().unwrap() < GB && j["stored_limit"] == 10 * GB && j["warning"].is_null(), "{j}");
        put(&t, "mc", "a", GB / 10 * 95);
        look(&t).await;
        look(&t).await;
        let j = info(&t, "mc").await;
        assert!(j["state"] == "running" && j["warning"].as_str().unwrap().contains("zu 95 % voll"), "{j}");
        assert_eq!(j["log"].as_str().unwrap().matches("zu 95 % voll").count(), 1, "einmal warnen genügt");
        put(&t, "mc", "b", GB);
        look(&t).await;
        wait(&t, "mc", "stopped").await;
        let j = info(&t, "mc").await;
        assert!(j["no_room"] == true && j["problem"].as_str().unwrap().contains("erlaubt sind 10 GB"), "{j}");
        assert!(t.fake.inputs("mc").contains(&"stop".into()), "sauber beendet");
        assert!(!manager::store(&t.p.state, "mc").join("laeuft").exists(), "startet nach einem Neustart des Rechners nicht wieder");
        for a in ["start", "restart"] { let r = post(&t, &format!("mc/{a}"), json!({})).await; assert!(r.0 == 507 && r.1.contains("erlaubt sind 10 GB"), "{r:?}"); }
        assert_eq!(info(&t, "mc").await["state"], "stopped");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(t.p.audit().contains(&(audit::PANEL.into(), "Server angehalten, der Speicherplatz ist voll".into(), String::new())));
        // Aufräumen geht, danach startet er wieder
        assert_eq!(post(&t, "mc/remove", json!({"path": "b"})).await.0, 200);
        look(&t).await;
        let j = info(&t, "mc").await;
        assert!(j["problem"].is_null() && j["no_room"] == false, "{j}");
        run(&t, "mc").await;
        assert!(info(&t, "mc").await["problem"].is_null());
        // Das Panel selbst hält sich auch daran
        look(&t).await;
        assert_eq!(left(&t.p.state, "mc") / (GB / 10), 4);
        // Neustart abgelehnt heißt: Der Server läuft weiter
        put(&t, "mc", "b", GB);
        assert_eq!(post(&t, "mc/restart", json!({})).await.0, 507);
        assert_eq!(info(&t, "mc").await["state"], "running");
    }

    #[tokio::test]
    async fn keeps_writing_after_the_stop() {
        let t = Test::new().await;
        space(&t, 1000 * GB);
        run(&t, "mc").await;
        put(&t, "mc", "a", 5 * GB);
        look(&t).await;
        t.fake.3.store(true, Ordering::Relaxed);
        // Nachträglich gesetzte Grenze: zuerst sauber beenden, auch wenn er weit darüber liegt
        allow(&t, "1").await;
        look(&t).await;
        look(&t).await;
        assert_eq!(info(&t, "mc").await["state"], "stopping");
        put(&t, "mc", "b", GB + 1);
        look(&t).await;
        wait(&t, "mc", "stopped").await;
        assert!(info(&t, "mc").await["log"].as_str().unwrap().contains("wird sofort beendet"));
    }

    #[tokio::test]
    async fn full_disk_stops_only_the_one_that_grows() {
        let t = Test::new().await;
        space(&t, 100 * GB);
        add(&t, "groß".replace('ß', "ss").as_str(), 25001).await;
        add(&t, "voll", 25002).await;
        run(&t, "mc").await;
        // Der größte Ordner gehört einem, der nicht wächst
        put(&t, "gross", "welt", 9 * GB);
        look(&t).await;
        for s in ["gross", "voll", "mc"] { t.p.state.servers.get(s).disk().restart(); }
        look(&t).await;
        // Wenig Platz allein hält niemanden an, warnt aber
        space(&t, 2 * GB);
        look(&t).await;
        tokio::time::sleep(PATIENCE / 50).await;
        for s in ["gross", "voll", "mc"] { let j = info(&t, s).await; assert!(j["state"] == "running" && j["warning"] == LOW && j["log"].as_str().unwrap().contains(LOW), "{j}"); }
        put(&t, "voll", "log", 2 * GB);
        put(&t, "mc", "welt", GB / 10);
        look(&t).await;
        wait(&t, "voll", "stopped").await;
        look(&t).await;
        let j = info(&t, "voll").await;
        assert!(j["no_room"] == true && j["problem"].as_str().unwrap().contains("am meisten gewachsen"), "{j}");
        for s in ["gross", "mc"] { assert_eq!(info(&t, s).await["state"], "running"); }
        assert!(!manager::store(&t.p.state, "voll").join("laeuft").exists());
        // Von Hand darf er wieder, bei fast voller Platte aber keiner mehr
        run(&t, "voll").await;
        look(&t).await;
        assert_eq!(info(&t, "voll").await["state"], "running", "altes Wachstum zählt nicht");
        post(&t, "voll/stop", json!({})).await;
        wait(&t, "voll", "stopped").await;
        space(&t, KEEP / 3);
        assert_eq!(post(&t, "voll/start", json!({})).await.0, 507);
        assert_eq!(post(&t, "mc/restart", json!({})).await.0, 507);
        assert_eq!(info(&t, "mc").await["state"], "running");
        space(&t, 100 * GB);
        look(&t).await;
        assert!(info(&t, "mc").await["warning"].is_null());
    }

    #[tokio::test]
    async fn jobs_are_cancelled() {
        let t = Test::new().await;
        space(&t, 1000 * GB);
        allow(&t, "2").await;
        let state = t.p.state.clone();
        let job = tokio::spawn(async move {
            let live = state.servers.get("mc");
            let job = manager::container(&state, &spec(&state, "mc").unwrap(), "x".into(), vec!["hängt".into()]);
            run_job(&state, &live, &job, &|_| {}).await
        });
        while !t.p.state.servers.get("mc").active() { tokio::time::sleep(Duration::from_millis(2)).await; }
        look(&t).await;
        assert!(!job.is_finished());
        put(&t, "mc", "a", 2 * GB);
        look(&t).await;
        assert!(is_no_room(&tokio::time::timeout(Duration::from_secs(5), job).await.unwrap().unwrap().unwrap_err()));
        assert!(!t.p.state.servers.get("mc").active());
        assert_eq!(t.p.state.servers.get("mc").problem().unwrap(), JOB_TEXT);
        // Ein neuer Auftrag beginnt gar nicht erst
        let live = t.p.state.servers.get("mc");
        let job = manager::container(&t.p.state, &spec(&t.p.state, "mc").unwrap(), "x".into(), vec![]);
        assert!(is_no_room(&run_job(&t.p.state, &live, &job, &|_| {}).await.unwrap_err()));
    }

    #[tokio::test]
    async fn reserve_for_the_panel() {
        let t = Test::new().await;
        let file = t.p.state.config.data.join(BALLAST_FILE);
        space(&t, 100 * GB);
        tick(&t.p.state).await.unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), KEEP / 4);
        space(&t, KEEP);
        look(&t).await;
        assert!(file.exists());
        space(&t, 0);
        look(&t).await;
        assert!(!file.exists());
        tick(&t.p.state).await.unwrap();
        assert!(!file.exists());
        space(&t, 100 * GB);
        tick(&t.p.state).await.unwrap();
        assert!(file.exists());
    }

    #[test]
    fn growth() {
        let (mut p, start) = (Past::default(), Instant::now());
        for (at, v) in [(0, 50), (60, 10), (120, 40)] { p.push(start + Duration::from_secs(at), v); }
        assert_eq!((p.grown(), p.lost()), (30, 10));
        p.push(start + Duration::from_secs(5000), 41);
        assert_eq!((p.grown(), p.0.len()), (1, 2), "der letzte Stand vor dem Fenster bleibt der Vergleich");
    }

    #[test]
    fn counts_when_it_matters() {
        let f = |bytes, files| Free { bytes: bytes * GB, keep: GB, files, keep_files: 100 };
        let ago = |secs| Track { size: Some(Size::default()), counted: Some((Instant::now() - Duration::from_secs(secs), Duration::from_millis(100), f(50, 5000))), ..Default::default() };
        let t = ago(9);
        assert!(Track::default().due(false, &f(50, 5000), None));
        assert!(!t.due(true, &f(20, 5000), None), "ohne eigene Grenze ist noch viel Platz");
        assert!(t.due(true, &f(9, 5000), None) && t.behind(&f(9, 5000), 0));
        assert!(t.due(true, &f(48, 5000), Some(4 * GB)), "mit eigener Grenze zählt jede Änderung");
        assert!(!t.due(true, &f(60, 5000), Some(4 * GB)) && ago(11).due(true, &f(60, 5000), Some(4 * GB)), "jemand anders räumt gerade auf");
        assert!(t.due(true, &f(50, 900), None) && t.behind(&f(50, 900), 0), "viel Platz, aber kaum noch Dateien frei");
        assert!(!t.due(true, &f(50, 1100), None));
        assert!(ago(61).due(true, &f(50, 5000), None) && !ago(61).due(false, &f(50, 5000), None));
        assert!(!ago(0).due(true, &f(0, 0), None), "nicht pausenlos");
    }

    #[test]
    fn finds_the_culprit() {
        let v = |name: &str, bytes, written, behind| View { name: name.into(), bytes, files: 0, written, behind, halted: None };
        let f = |bytes| Free { bytes, keep: 1000, files: 1000, keep_files: 100 };
        let who = |bytes, lost, waited, all: &[View]| culprit(&f(bytes), lost, waited, all).map(|v| v.name.clone());
        let some = |n: &str| Some(n.to_owned());
        assert_eq!(who(3000, 9000, true, &[v("a", 9000, 0, false)]), None, "noch genug frei");
        assert_eq!(who(2900, 9000, false, &[v("a", 300, 0, false), v("b", 5000, 0, false)]), some("b"));
        assert_eq!(who(2900, 300, false, &[v("a", 300, 0, false)]), None, "wächst langsam");
        assert_eq!(who(900, 300, false, &[v("a", 300, 0, false)]), some("a"), "bei sehr wenig Platz schon");
        assert_eq!(who(0, 300, false, &[v("a", 10, 0, false)]), None, "praktisch kein Wachstum");
        // Der wahre Grund ist vielleicht noch nicht gezählt
        assert_eq!(who(500, 9000, false, &[v("a", 1000, 0, false), v("b", 0, 0, true)]), None);
        assert_eq!(who(500, 9000, false, &[v("a", 5000, 0, false), v("b", 0, 0, true)]), some("a"));
        assert_eq!(who(500, 9000, true, &[v("a", 1000, 0, false), v("b", 0, 0, true)]), some("a"));
        // Im Ordner unsichtbar, aber die Laufzeit hat es gesehen
        assert_eq!(who(500, 9000, false, &[v("a", 0, 100, false), v("b", 0, 9500, false)]), some("b"));
        assert_eq!(who(500, 9000, false, &[v("a", 0, 100, false), v("b", 0, 3000, false)]), None, "jemand außerhalb des Panels");
        let mut all = [v("a", 5000, 0, false), v("b", 4000, 0, false)];
        all[0].halted = Some(Halted { at: Instant::now(), bytes: 0, killed: false });
        assert_eq!(who(900, 9000, false, &all), None, "der erste fährt noch herunter");
        assert_eq!(who(400, 9000, false, &all), some("b"));
        // Sehr viele kleine Dateien
        let mut many = v("c", 0, 0, false);
        many.files = 200;
        assert_eq!(culprit(&Free { files: 250, ..f(90_000) }, 0, false, &[v("a", 9, 0, false), many]).map(|v| v.name.as_str()), Some("c"));
    }
}
