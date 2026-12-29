//! Sitzungen: zufälliges Token im Cookie, in der Datenbank nur dessen SHA-256.
//!
//! Cookies gelten für alle Ports eines Rechners. Öffnet jemand die Webseite eines Spielservers unter derselben Adresse,
//! bekommt dieser Server das Cookie des Panels. Deshalb gehört zu jeder Sitzung ein zweiter Schlüssel: Die Oberfläche
//! bewahrt ihn im `localStorage` auf, das nur ihr Port lesen kann, und schickt ihn als `X-Key` mit.
use super::{Client, Input, User, detached, password, twofactor::{self, Outcome}};
use crate::{audit, error::{Error, Result}, model::Role, state::AppState};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, Method, StatusCode, header::{COOKIE, SET_COOKIE}, request::Parts},
    response::{AppendHeaders, IntoResponse},
};
use rand::distr::{Alphanumeric, SampleString};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::{LazyLock, Mutex}, time::{Duration, Instant}};

const COOKIE_NAME: &str = "instanceforge_session";
const LIFETIME: i64 = 30 * 24 * 3600;
/// So viele Geräte bleiben je Benutzer angemeldet, danach endet die älteste Sitzung.
const PER_USER: i64 = 50;

/// Kommt die Anfrage per HTTPS vom Reverse-Proxy, schickt der Browser das Cookie danach auch nur noch darüber.
fn cookie(headers: &HeaderMap, token: &str, max_age: i64) -> AppendHeaders<[(axum::http::HeaderName, String); 1]> {
    let secure = if headers.get("x-forwarded-proto").is_some_and(|v| v == "https") { "; Secure" } else { "" };
    AppendHeaders([(SET_COOKIE, format!("{COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}"))])
}

/// SHA-256 des Tokens aus dem Cookie, also der Schlüssel in der Tabelle `sessions`.
pub fn token_hash(headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|part| part.trim().strip_prefix(COOKIE_NAME)?.strip_prefix('='))?;
    Some(digest(token))
}

fn digest(token: &str) -> String { Sha256::digest(token).iter().map(|b| format!("{b:02x}")).collect() }

/// Benutzer zur Sitzung der Anfrage. Die Rolle kommt bei jeder Anfrage frisch aus der Datenbank.
pub fn user(state: &AppState, headers: &HeaderMap) -> Result<Option<User>> { find(state, headers, false) }

/// Wie `user`. Spielbilder und Downloads ruft der Browser selbst ab, dort fehlt `X-Key`: Bilder sind harmlos, für
/// Downloads holt die Oberfläche vorher einen Link.
pub fn user_of(state: &AppState, parts: &Parts) -> Result<Option<User>> {
    let path = parts.uri.path();
    let without_key = parts.method == Method::GET && (path.starts_with("/img/") || link_fits(&parts.headers, path, parts.uri.query().unwrap_or_default()));
    find(state, &parts.headers, without_key)
}

/// Link: Sitzung, Pfad und wann er entstand.
static LINKS: LazyLock<Mutex<HashMap<String, (String, String, Instant)>>> = LazyLock::new(Mutex::default);
const LINK_TIME: Duration = Duration::from_secs(60);

/// Zusatz für eine Adresse, die der Browser dieser Sitzung kurze Zeit ohne `X-Key` abrufen darf.
pub fn link(session: &str, path: String) -> String {
    let link = Alphanumeric.sample_string(&mut rand::rng(), 43);
    let mut all = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, (_, _, at)| at.elapsed() < LINK_TIME);
    if all.len() >= 1000 { all.clear(); }
    all.insert(link.clone(), (session.into(), path, Instant::now()));
    link
}

fn link_fits(headers: &HeaderMap, path: &str, query: &str) -> bool {
    let (Some(link), Some(session)) = (query.strip_prefix("link="), token_hash(headers)) else { return false };
    let all = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    all.get(link).is_some_and(|(s, p, at)| *s == session && p == path && at.elapsed() < LINK_TIME)
}

fn find(state: &AppState, headers: &HeaderMap, without_key: bool) -> Result<Option<User>> {
    let Some(hash) = token_hash(headers) else { return Ok(None) };
    let key = digest(headers.get("x-key").and_then(|v| v.to_str().ok()).unwrap_or_default());
    Ok(state
        .db
        .lock()
        .query_row(
            "SELECT u.name, u.role FROM sessions s JOIN users u ON u.name = s.user WHERE s.token_hash = ?1 AND s.expires > ?2 AND (?3 OR s.key_hash = ?4)",
            params![hash, audit::now(), without_key, key],
            |r| Ok(User { name: r.get(0)?, role: if r.get::<_, String>(1)? == "admin" { Role::Admin } else { Role::User } }),
        )
        .optional()?)
}

/// Gilt die Sitzung mit diesem Schlüssel noch?
pub fn valid(state: &AppState, hash: &str) -> Result<bool> {
    Ok(state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = ?1 AND expires > ?2)", params![hash, audit::now()], |r| r.get(0))?)
}

/// Neue Sitzung: Token für das Cookie und zweiter Schlüssel.
pub struct Opened { pub token: String, pub key: String }

/// Sitzung anlegen. `None`, wenn sich das Passwort seit der Prüfung geändert hat.
pub fn open(c: &Connection, name: &str, password_hash: &str) -> Result<Option<Opened>> {
    let [token, key] = [(); 2].map(|()| Alphanumeric.sample_string(&mut rand::rng(), 43)); // je 256 Bit
    c.execute("DELETE FROM sessions WHERE expires <= ?1", [audit::now()])?;
    let added = c.execute(
        "INSERT INTO sessions (token_hash, user, expires, key_hash) SELECT ?1, name, ?2, ?5 FROM users WHERE name = ?3 AND hash = ?4",
        params![digest(&token), audit::now() + LIFETIME, name, password_hash, digest(&key)],
    )?;
    // Mit einem einzigen Konto ließe sich die Tabelle sonst endlos füllen
    c.execute("DELETE FROM sessions WHERE user = ?1 AND rowid NOT IN (SELECT rowid FROM sessions WHERE user = ?1 ORDER BY expires DESC, rowid DESC LIMIT ?2)", params![name, PER_USER])?;
    Ok((added == 1).then_some(Opened { token, key }))
}

fn close(state: &AppState, headers: &HeaderMap) -> Result<()> {
    if let Some(hash) = token_hash(headers) {
        state.db.lock().execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?;
    }
    Ok(())
}

/// Nach dem richtigen Passwort: Code prüfen und Sitzung anlegen, in einem Schritt. Sonst käme eine Anmeldung durch, während
/// das Konto gerade die Zwei-Faktor-Anmeldung einschaltet. `None`: Es fehlt nur noch der Code.
async fn enter(state: &AppState, name: &str, hash: &str, code: &str) -> Result<Option<Opened>> {
    let refused = |text: &str| Error::User(StatusCode::UNAUTHORIZED, text.into());
    let (outcome, new) = {
        let mut c = state.db.lock();
        let tx = c.transaction_with_behavior(Immediate)?;
        let outcome = twofactor::check(&tx, name, code, audit::now())?;
        let new = if let Outcome::Passed(_) = outcome { Some(open(&tx, name, hash)?.ok_or_else(|| refused(WRONG))?) } else { None };
        tx.commit()?;
        (outcome, new)
    };
    match outcome {
        Outcome::Passed(recovery) => if let Some(left) = recovery { twofactor::record_recovery(state, name, left); },
        Outcome::Missing => {}
        Outcome::Wrong(text) => { password::pause().await; return Err(refused(text)); }
        Outcome::Locked(minutes) => return Err(twofactor::locked(minutes)),
    }
    Ok(new)
}

const WRONG: &str = "Name oder Passwort falsch";

pub async fn login(State(state): State<AppState>, Client(address): Client, headers: HeaderMap, input: Input) -> Result<impl IntoResponse> {
    let cookie = |token: &str| cookie(&headers, token, LIFETIME);
    let old = headers.clone();
    let new = detached(async move {
        let attempt = password::check_address(address)?;
        let name = input.text("name");
        let result = match password::verify(&state, name, input.text("password")).await {
            Ok(Some(hash)) => enter(&state, name, &hash, input.text("code")).await,
            Ok(None) => Err(Error::User(StatusCode::UNAUTHORIZED, WRONG.into())),
            Err(e) => return Err(e),
        };
        // Abgewiesen, bevor etwas geprüft wurde: nicht protokollieren, sonst ließe sich das Protokoll fluten
        if let Err(Error::User(StatusCode::TOO_MANY_REQUESTS, _)) = result { return result; }
        match &result {
            Ok(None) => {}
            Ok(_) => {
                audit::record(&state, name, "", audit::LOGIN, "");
                close(&state, &old)?; // vorherige Sitzung dieses Browsers
            }
            Err(e) => {
                if matches!(e, Error::User(..)) { attempt.failed(); }
                let known: bool = state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM users WHERE name = ?1)", [name], |r| r.get(0))?;
                let error = if matches!(e, Error::User(..)) { e.to_string() } else { "Interner Fehler".into() };
                audit::record_login_failure(&state, if known { name } else { "unbekannt" }, &error);
            }
        }
        result
    })
    .await?;
    Ok(match new {
        Some(new) => (cookie(&new.token), Json(json!({ "key": new.key }))).into_response(),
        None => Json(json!({ "code": true })).into_response(),
    })
}

pub async fn logout(State(state): State<AppState>, user: User, headers: HeaderMap) -> Result<impl IntoResponse> {
    audit::record_result(&state, &user.name, "", "Vom Panel abgemeldet", close(&state, &headers))?;
    Ok((cookie(&headers, "", 0), Json(json!({}))))
}

/// Eigenes Konto samt Aussehen der Oberfläche, das jedes Profil für sich wählt.
pub async fn me(State(state): State<AppState>, user: User) -> Result<Json<Value>> {
    let look = state.db.lock().query_row("SELECT mode, color, lang FROM looks WHERE user = ?1", [&user.name], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?])).optional()?;
    let [mode, color, lang]: [String; 3] = look.unwrap_or_default();
    Ok(Json(json!({ "name": user.name, "role": user.role, "mode": mode, "color": color, "lang": lang, "version": env!("CARGO_PKG_VERSION") })))
}

/// Die Oberfläche kennt die Auswahl, hier zählt nur die Form. Unbekanntes behandelt sie wie „nicht gewählt“.
pub async fn save_look(State(state): State<AppState>, user: User, input: Input) -> Result<Json<Value>> {
    input.check()?;
    let look = ["mode", "color", "lang"].map(|k| input.text(k));
    if look.iter().any(|v| v.len() > 16 || !v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')) { return Err(Error::bad("Ungültige Auswahl")); }
    state.db.lock().execute("INSERT OR REPLACE INTO looks (user, mode, color, lang) VALUES (?1, ?2, ?3, ?4)", params![user.name, look[0], look[1], look[2]])?;
    Ok(Json(json!({})))
}
