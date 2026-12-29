//! Sitzungen: zufälliges Token im Cookie, in der Datenbank nur dessen SHA-256.
use super::{Client, Input, User, detached, password};
use crate::{audit, error::{Error, Result}, model::Role, state::AppState};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header::{COOKIE, SET_COOKIE}},
    response::{AppendHeaders, IntoResponse},
};
use rand::distr::{Alphanumeric, SampleString};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
pub fn user(state: &AppState, headers: &HeaderMap) -> Result<Option<User>> {
    let Some(hash) = token_hash(headers) else { return Ok(None) };
    Ok(state
        .db
        .lock()
        .query_row(
            "SELECT u.name, u.role FROM sessions s JOIN users u ON u.name = s.user WHERE s.token_hash = ?1 AND s.expires > ?2",
            params![hash, audit::now()],
            |r| Ok(User { name: r.get(0)?, role: if r.get::<_, String>(1)? == "admin" { Role::Admin } else { Role::User } }),
        )
        .optional()?)
}

/// Gilt die Sitzung mit diesem Schlüssel noch?
pub fn valid(state: &AppState, hash: &str) -> Result<bool> {
    Ok(state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = ?1 AND expires > ?2)", params![hash, audit::now()], |r| r.get(0))?)
}

/// Sitzung anlegen und das Token liefern. `None`, wenn sich das Passwort seit der Prüfung geändert hat.
pub fn open(state: &AppState, name: &str, password_hash: &str) -> Result<Option<String>> {
    let token = Alphanumeric.sample_string(&mut rand::rng(), 43); // 256 Bit
    let c = state.db.lock();
    c.execute("DELETE FROM sessions WHERE expires <= ?1", [audit::now()])?;
    let added = c.execute(
        "INSERT INTO sessions (token_hash, user, expires) SELECT ?1, name, ?2 FROM users WHERE name = ?3 AND hash = ?4",
        params![digest(&token), audit::now() + LIFETIME, name, password_hash],
    )?;
    // Mit einem einzigen Konto ließe sich die Tabelle sonst endlos füllen
    c.execute("DELETE FROM sessions WHERE user = ?1 AND rowid NOT IN (SELECT rowid FROM sessions WHERE user = ?1 ORDER BY expires DESC, rowid DESC LIMIT ?2)", params![name, PER_USER])?;
    Ok((added == 1).then_some(token))
}

fn close(state: &AppState, headers: &HeaderMap) -> Result<()> {
    if let Some(hash) = token_hash(headers) {
        state.db.lock().execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?;
    }
    Ok(())
}

pub async fn login(State(state): State<AppState>, Client(address): Client, headers: HeaderMap, input: Input) -> Result<impl IntoResponse> {
    let cookie = |token: &str| cookie(&headers, token, LIFETIME);
    let old = headers.clone();
    let token = detached(async move {
        let attempt = password::check_address(address)?;
        let name = input.text("name");
        let result = match password::verify(&state, name, input.text("password")).await {
            Ok(Some(hash)) => open(&state, name, &hash),
            Ok(None) => Ok(None),
            // Abgewiesen, bevor etwas geprüft wurde: nicht protokollieren, sonst ließe sich das Protokoll fluten
            Err(e) => return Err(e),
        };
        let result = result.and_then(|t| t.ok_or_else(|| Error::User(StatusCode::UNAUTHORIZED, "Name oder Passwort falsch".into())));
        match &result {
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
    Ok((cookie(&token), Json(json!({}))))
}

pub async fn logout(State(state): State<AppState>, user: User, headers: HeaderMap) -> Result<impl IntoResponse> {
    audit::record_result(&state, &user.name, "", "Vom Panel abgemeldet", close(&state, &headers))?;
    Ok((cookie(&headers, "", 0), Json(json!({}))))
}

/// Eigenes Konto samt Aussehen der Oberfläche, das jedes Profil für sich wählt.
pub async fn me(State(state): State<AppState>, user: User) -> Result<Json<Value>> {
    let look = state.db.lock().query_row("SELECT mode, color, lang FROM looks WHERE user = ?1", [&user.name], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?])).optional()?;
    let [mode, color, lang]: [String; 3] = look.unwrap_or_default();
    Ok(Json(json!({ "name": user.name, "role": user.role, "mode": mode, "color": color, "lang": lang })))
}

/// Die Oberfläche kennt die Auswahl, hier zählt nur die Form. Unbekanntes behandelt sie wie „nicht gewählt“.
pub async fn save_look(State(state): State<AppState>, user: User, input: Input) -> Result<Json<Value>> {
    input.check()?;
    let look = ["mode", "color", "lang"].map(|k| input.text(k));
    if look.iter().any(|v| v.len() > 16 || !v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')) { return Err(Error::bad("Ungültige Auswahl")); }
    state.db.lock().execute("INSERT OR REPLACE INTO looks (user, mode, color, lang) VALUES (?1, ?2, ?3, ?4)", params![user.name, look[0], look[1], look[2]])?;
    Ok(Json(json!({})))
}
