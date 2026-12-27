//! Steam: Konten der Profile, Laden und Aktualisieren von Steam-Servern.
//!
//! Die Anmeldung eines Profils liegt unter `<data>/accounts/profil-<name>/steam` und ist dort das HOME von SteamCMD.
//! Eingehängt wird der Ordner nur in Aufträge, nie in einen Spielserver. Alles, was dieses Konto benutzt oder
//! verwirft, hält vorher `InUse`; davon gibt es je Profil höchstens eines.
pub mod install;
mod login;
mod qr;
#[cfg(test)]
pub mod tests;

use crate::{
    audit,
    auth::{Admin, User},
    error::{Error, Result},
    model::ServerSpec,
    runtime::ContainerSpec,
    state::AppState,
};
use axum::{Json, Router, body::to_bytes, extract::{FromRequestParts, Request, State}, routing::{get, post}};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{collections::{HashMap, VecDeque}, io::ErrorKind, os::unix::fs::{DirBuilderExt, OpenOptionsExt}, path::PathBuf, sync::{Mutex, MutexGuard}};
use tokio::sync::mpsc;

type Answer = Result<Json<Value>>;
const LOG_LINES: usize = 400;

#[cfg(test)]
pub fn image() -> String { tests::IMAGE.into() }
#[cfg(not(test))]
pub fn image() -> String {
    // Nur beim Entwickeln, für tests/run.py: ein Image mit nachgebautem SteamCMD
    if cfg!(debug_assertions) && let Ok(name) = std::env::var("INSTANCEFORGE_STEAM_IMAGE") { return name; }
    "instanceforge/steam:latest".into()
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/steam", get(status).post(login))
        .route("/api/steam/code", post(code))
        .route("/api/steam/cancel", post(cancel))
        .route("/api/steam/logout", post(logout))
}

/// Stand der Anmeldung, wie ihn die Oberfläche kennt.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Step { Busy, Code, Confirm, Qr, Ok, Error }

enum Command { Code(String), Cancel }

#[derive(Default)]
struct Profile {
    in_use: bool,
    step: Option<Step>,
    /// Woher der Code kommt: `app` oder `mail`.
    source: Option<&'static str>,
    again: bool,
    /// QR-Code zum Scannen, je Zeile eine Folge aus 0 und 1.
    qr: Vec<String>,
    error: String,
    log: VecDeque<String>,
    commands: Option<mpsc::Sender<Command>>,
}

/// Was das Panel über die Konten im Speicher hält, nach Profil.
#[derive(Default)]
pub struct Accounts(Mutex<HashMap<String, Profile>>);
impl Accounts {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Profile>> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
}

/// Alleinige Benutzung des Kontos eines Profils, bis zum Verwerfen.
pub struct InUse { state: AppState, who: String }
impl InUse {
    fn change(&self, f: impl FnOnce(&mut Profile)) { f(self.state.servers.steam.lock().entry(self.who.clone()).or_default()); }
}
impl Drop for InUse { fn drop(&mut self) { self.change(|p| p.in_use = false); } }

/// `None`, wenn das Konto gerade benutzt wird.
pub fn claim(state: &AppState, who: &str) -> Option<InUse> {
    let mut all = state.servers.steam.lock();
    let p = all.entry(who.to_owned()).or_default();
    if p.in_use { return None; }
    p.in_use = true;
    Some(InUse { state: state.clone(), who: who.to_owned() })
}

/// Konto, mit dem `who` diesen Server laden darf. `None`: Der Server wird ohne Konto geladen.
pub fn account_for(state: &AppState, spec: &ServerSpec, who: &str) -> Result<Option<InUse>> {
    let Some(owner) = &spec.steam.account else { return Ok(None) };
    if owner != who {
        return Err(Error::forbidden("Dieser Server wird mit dem Steam-Konto eines anderen Admins geladen. Nur dieser kann ihn laden, oder du stellst ihn unter Einstellungen auf dein Konto um"));
    }
    claim(state, who).map(Some).ok_or_else(|| Error::conflict("Dein Steam-Konto wird gerade benutzt. Bitte warten, bis das fertig ist"))
}

/// Namen bestehen aus Buchstaben, Ziffern und `_.-`; durch den Vorsatz ist auch „..“ harmlos.
fn profile_dir(state: &AppState, who: &str) -> PathBuf { state.config.data.join("accounts").join(format!("profil-{who}")) }
fn home(state: &AppState, who: &str) -> PathBuf { profile_dir(state, who).join("steam") }

/// Accountname, wenn das Profil bei Steam angemeldet ist.
fn steam_user(state: &AppState, who: &str) -> Option<String> {
    let data = std::fs::read(profile_dir(state, who).join("steam.json")).ok()?;
    Some(serde_json::from_slice::<Value>(&data).ok()?["user"].as_str()?.to_owned())
}

/// Mit QR-Code angemeldet? Dann lädt DepotDownloader statt SteamCMD.
fn by_qr(state: &AppState, who: &str) -> bool {
    std::fs::read(profile_dir(state, who).join("steam.json")).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok()).is_some_and(|j| j["qr"] == true)
}

fn save_user(state: &AppState, who: &str, user: &str, qr: bool) -> std::io::Result<()> {
    use std::io::Write;
    let path = profile_dir(state, who).join("steam.json");
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?.write_all(json!({ "user": user, "qr": qr }).to_string().as_bytes())
}

/// Gespeicherte Anmeldung löschen.
fn wipe(state: &AppState, who: &str) -> std::io::Result<()> {
    for result in [std::fs::remove_file(profile_dir(state, who).join("steam.json")), std::fs::remove_dir_all(home(state, who))] {
        if let Err(e) = result && e.kind() != ErrorKind::NotFound { return Err(e); }
    }
    Ok(())
}

/// Konto samt Verlauf verwerfen.
pub fn forget(account: &InUse) -> Result<()> {
    wipe(&account.state, &account.who)?;
    account.change(|p| *p = Profile { in_use: true, ..Default::default() });
    Ok(())
}

/// Auftrag, der nur das Konto braucht und keinen Server. Der Punkt im Namen kommt in Servernamen nicht vor.
fn account_job(account: &InUse, command: Vec<String>) -> ContainerSpec {
    let home = home(&account.state, &account.who);
    ContainerSpec {
        server: job_name(&account.who),
        image: image(),
        command,
        env: Vec::new(),
        files: home.clone(),
        account: Some(home),
        ports: Vec::new(),
        memory_bytes: Some(1 << 30),
        cores: None,
    }
}
fn job_name(who: &str) -> String { format!("steam.{who}") }

async fn status(State(state): State<AppState>, Admin(user): Admin) -> Answer {
    let (name, by_qr) = (steam_user(&state, &user.name), by_qr(&state, &user.name));
    let mut all = state.servers.steam.lock();
    let p = all.entry(user.name).or_default();
    let log = p.log.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
    Ok(Json(json!({ "user": name, "by_qr": by_qr, "qr": p.qr, "log": log, "step": p.step, "source": p.source, "again": p.again, "error": p.error })))
}

async fn login(State(state): State<AppState>, user: User, request: Request) -> Answer {
    let result = start_login(&state, &user, request).await;
    audit::record_result(&state, &user.name, "", "Anmeldung beim eigenen Steam-Konto", result)
}

async fn start_login(state: &AppState, user: &User, request: Request) -> Answer {
    user.require_admin()?;
    let (mut parts, body) = request.into_parts();
    let invalid = || Error::bad("Ungültige Anfrage");
    let body = to_bytes(body, 64 * 1024).await.map_err(|_| invalid())?;
    let j: Map<String, Value> = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let text = |k: &str| j.get(k).and_then(Value::as_str).unwrap_or_default();
    let (name, password) = (text("user").trim(), text("password"));
    let qr = j.get("qr") == Some(&true.into());
    // Mit QR-Code kennt nur die Steam-App Name und Passwort
    if !qr {
        if !(2..=64).contains(&name.len()) || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(Error::bad("Bitte den Accountnamen eingeben, mit dem du dich bei Steam anmeldest (nicht die E-Mail-Adresse oder den Anzeigenamen)"));
        }
        if password.is_empty() { return Err(Error::bad("Bitte das Passwort eingeben")); }
        if password.chars().count() > 256 || password.chars().any(char::is_control) {
            return Err(Error::bad("Das Passwort enthält Zeilenumbrüche oder andere Steuerzeichen"));
        }
    }
    let free = || if steam_user(state, &user.name).is_some() { Err(Error::conflict("Du bist schon mit einem Steam-Konto angemeldet. Bitte erst abmelden")) } else { Ok(()) };
    free()?;
    let account = claim(state, &user.name).ok_or_else(|| Error::conflict("Anmeldung läuft schon"))?;
    free()?;
    // Während die Anfrage ankam, kann das Profil gelöscht, herabgestuft oder von einem anderen Admin übernommen
    // worden sein. Ab hier ist das gesperrt, deshalb die Sitzung noch einmal prüfen.
    User::from_request_parts(&mut parts, state).await?.require_admin()?;
    let (commands, receiver) = mpsc::channel(8);
    account.change(|p| *p = Profile { in_use: true, step: Some(Step::Busy), commands: Some(commands), ..Default::default() });
    tokio::spawn(login::run(account, (!qr).then(|| (name.to_owned(), password.to_owned())), receiver));
    Ok(Json(json!({})))
}

async fn code(State(state): State<AppState>, user: User, body: Option<Json<Map<String, Value>>>) -> Answer {
    let result = send_code(&state, &user, &body.map(|b| b.0).unwrap_or_default());
    audit::record_result(&state, &user.name, "", "Code für das eigene Steam-Konto eingegeben", result)
}

fn send_code(state: &AppState, user: &User, j: &Map<String, Value>) -> Answer {
    user.require_admin()?;
    let code = j.get("code").and_then(Value::as_str).unwrap_or_default().trim().to_uppercase();
    if !(4..=8).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::bad("Der Code besteht nur aus Buchstaben und Ziffern, meist fünf Zeichen"));
    }
    let mut all = state.servers.steam.lock();
    let waiting = all.get_mut(&user.name).filter(|p| p.step == Some(Step::Code));
    let p = waiting.ok_or_else(|| Error::conflict("Steam wartet gerade nicht auf einen Code"))?;
    p.step = Some(Step::Busy);
    if let Some(c) = &p.commands { let _ = c.try_send(Command::Code(code)); }
    Ok(Json(json!({})))
}

async fn cancel(State(state): State<AppState>, user: User) -> Answer {
    let result = user.require_admin().map(|()| {
        if let Some(c) = state.servers.steam.lock().get(&user.name).and_then(|p| p.commands.as_ref()) { let _ = c.try_send(Command::Cancel); }
        Json(json!({}))
    });
    audit::record_result(&state, &user.name, "", "Anmeldung beim eigenen Steam-Konto abgebrochen", result)
}

async fn logout(State(state): State<AppState>, user: User) -> Answer {
    // Bis zum Ende, auch wenn der Browser die Verbindung trennt
    tokio::spawn(async move {
        let result = end_login(&state, &user).await;
        audit::record_result(&state, &user.name, "", "Eigenes Steam-Konto abgemeldet", result)
    }).await.map_err(Error::internal)?
}

async fn end_login(state: &AppState, user: &User) -> Answer {
    user.require_admin()?;
    if steam_user(state, &user.name).is_none() { return Ok(Json(json!({}))); }
    let account = claim(state, &user.name)
        .ok_or_else(|| Error::conflict("Gerade wird ein Server mit diesem Konto geladen oder angemeldet. Bitte warten, bis das fertig ist"))?;
    if let Some(name) = steam_user(state, &user.name) {
        // DepotDownloader kann sich bei Steam nicht abmelden, dort bleibt nur das Löschen
        if by_qr(state, &user.name) { forget(&account)?; return Ok(Json(json!({}))); }
        // Erst bei Steam abmelden, danach die gespeicherte Anmeldung in jedem Fall löschen
        let command = ["timeout", "-k", "5", "30", "steamcmd", "+login", &name, "+logout", "+quit"].map(String::from).to_vec();
        if let Err(e) = state.runtime.run(&account_job(&account, command), &|_| {}).await { tracing::warn!("Abmelden bei Steam ging nicht: {e}"); }
        forget(&account)?;
    }
    Ok(Json(json!({})))
}

fn private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Farben und andere Formatierungen, Fenstertitel und Rücktasten entfernen.
pub fn plain(line: &str) -> String {
    // Fenstertitel: ESC ] … bis BEL oder ESC \\
    let mut text = String::new();
    let mut rest = line;
    while let Some((before, title)) = rest.split_once("\x1b]") {
        text.push_str(before);
        rest = match title.find(['\x07', '\x1b']) { Some(i) => title[i..].strip_prefix('\x07').or_else(|| title[i..].strip_prefix("\x1b\\")).unwrap_or(&title[i..]), None => "" };
    }
    text.push_str(rest);
    let mut parts = text.split("\x1b[");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts { out.push_str(part.split_once('m').filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit() || b == b';')).map_or(part, |(_, rest)| rest)); }
    if !out.contains('\x08') { return out; }
    out.chars().fold(String::new(), |mut all, c| { if c == '\x08' { all.pop(); } else { all.push(c); } all })
}
