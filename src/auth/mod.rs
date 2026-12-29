//! Anmeldung, Sitzungen, Benutzer und ihre Rechte auf den Servern.
mod pace;
mod password;
mod rights;
#[cfg(test)]
mod rights_tests;
mod session;
#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;
pub mod twofactor;
mod users;
pub use pace::Pace;
pub use password::{hash, random as random_password};
pub use rights::{Right, Rights, of_user};

use crate::{audit, error::{Error, Result}, model::Role, state::AppState};
use axum::{
    Router,
    body::{Body, Bytes, HttpBody},
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, Path, Request, State},
    http::{HeaderValue, Method, StatusCode, request::Parts},
    middleware::Next,
    response::Response,
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value};
use std::{collections::HashMap, convert::Infallible, net::{IpAddr, SocketAddr}, time::{Duration, Instant}};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/login", post(session::login))
        .route("/api/logout", post(session::logout))
        .route("/api/me", get(session::me).post(session::save_look))
        .route("/api/password", post(users::change_password))
        .route("/api/users", get(users::list).post(users::save))
        .route("/api/users/twofactor", post(twofactor::remove))
        .route("/api/twofactor", get(twofactor::show).post(twofactor::change))
        .route("/api/access", post(access_moved))
        .route("/api/servers/{n}/users", get(rights::list).post(rights::save))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

/// Angemeldeter Benutzer. Ohne gültige Sitzung antwortet der Extraktor mit 401.
#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub role: Role,
}

impl User {
    pub fn is_admin(&self) -> bool { self.role == Role::Admin }
    /// Bei Aufrufen zu einem Server stattdessen `Access::require_admin` nehmen.
    pub fn require_admin(&self) -> Result<()> {
        if self.is_admin() { Ok(()) } else { Err(Error::forbidden("Dafür brauchst du Admin-Rechte")) }
    }
}

fn signed_out() -> Error { Error::User(StatusCode::UNAUTHORIZED, "Bitte anmelden".into()) }

impl FromRequestParts<AppState> for User {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self> {
        let user = session::user_of(state, parts)?.ok_or_else(signed_out)?;
        // Alles, was im Protokoll landet. Dazu gehört auch das Herunterladen von Dateien und Backups
        if parts.method == Method::GET && !["/backups/", "/download/"].iter().any(|p| parts.uri.path().contains(p)) { return Ok(user); }
        let (wait, note) = state.pace.next(&user.name, Instant::now());
        if note { audit::record(state, &user.name, "", "Sehr viele Aktionen in kurzer Zeit, das Panel bremst", ""); }
        let wait = wait.ok_or_else(pace::too_many)?;
        if wait.is_zero() { return Ok(user); }
        tokio::time::sleep(wait).await;
        session::user_of(state, parts)?.ok_or_else(signed_out) // inzwischen kann er abgemeldet sein
    }
}

/// Angemeldeter Admin, sonst 401 oder 403.
#[derive(Clone, Debug)]
pub struct Admin(pub User);

impl FromRequestParts<AppState> for Admin {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self> {
        let user = User::from_request_parts(parts, state).await?;
        user.require_admin()?;
        Ok(Self(user))
    }
}

/// Zugriff auf den Server aus dem Pfadparameter `n`. Der Extraktor prüft nur, ob der Benutzer den Server sehen darf.
/// Jeder Endpunkt ruft zusätzlich `require` oder `require_admin` auf, und zwar erst direkt vor der Arbeit: Beide fragen
/// die Datenbank neu. Sonst ließe sich eine Anfrage vor einem Entzug der Rechte beginnen und danach zu Ende schicken.
#[derive(Clone)]
pub struct Access {
    pub user: User,
    pub server: String,
    /// Schlüssel der Sitzung in der Datenbank.
    session: String,
    state: AppState,
}

impl Access {
    /// Zusatz `?link=…`, mit dem der Browser `path` gleich selbst abrufen darf.
    pub fn link(&self, path: String) -> String { session::link(&self.session, path) }

    /// Stand von jetzt: Ist er Admin, und was darf er? 404, wenn er den Server nicht (mehr) sieht. 401, wenn die Sitzung
    /// inzwischen zu Ende ist, etwa durch ein neues Passwort: Ein Auftrag kann lange auf einen anderen gewartet haben.
    fn load(&self) -> Result<(bool, Rights)> {
        if !session::valid(&self.state, &self.session)? { return Err(signed_out()); }
        let row: Option<(bool, Option<String>)> = self.state.db.lock().query_row(
            "SELECT u.role = 'admin', a.rights FROM servers s JOIN users u ON u.name = ?1 LEFT JOIN access a ON a.user = u.name AND a.server = s.name WHERE s.name = ?2",
            params![self.user.name, self.server],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        match row {
            Some((true, _)) => Ok((true, Rights::all())),
            Some((false, Some(rights))) => Ok((false, Rights::parse(&rights))),
            _ => Err(Error::not_found("Server nicht gefunden")),
        }
    }
    /// Rechte auf diesem Server, bei Admins alle.
    pub fn rights(&self) -> Result<Rights> { Ok(self.load()?.1) }
    pub fn require(&self, right: Right) -> Result<()> {
        if self.rights()?.has(right) { Ok(()) } else { Err(Error::forbidden("Dafür fehlt dir auf diesem Server die Berechtigung")) }
    }
    /// Für alles, wofür es kein eigenes Recht gibt.
    pub fn require_admin(&self) -> Result<()> {
        if self.load()?.0 { Ok(()) } else { Err(Error::forbidden("Dafür brauchst du Admin-Rechte")) }
    }
}

impl FromRequestParts<AppState> for Access {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self> {
        let user = User::from_request_parts(parts, state).await?;
        let missing = || Error::not_found("Server nicht gefunden");
        let Path(mut path) = Path::<HashMap<String, String>>::from_request_parts(parts, state).await.map_err(|_| missing())?;
        let server = path.remove("n").ok_or_else(missing)?;
        let access = Self { user, server, session: session::token_hash(&parts.headers).unwrap_or_default(), state: state.clone() };
        access.load()?;
        Ok(access)
    }
}

/// Zugewiesen wird je Server über `/api/servers/{n}/users`.
async fn access_moved(_: User) -> Result<()> { Err(Error::not_found("Zugriff wird jetzt beim Server vergeben, unter /api/servers/{n}/users")) }

/// Adresse des Browsers. Dem Kopf `X-Forwarded-For` glaubt das Panel nur, wenn er von einem Reverse-Proxy auf demselben
/// Rechner kommt. Es zählt der letzte Eintrag, den dieser selbst angehängt hat.
struct Client(Option<IpAddr>);

impl FromRequestParts<AppState> for Client {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> std::result::Result<Self, Infallible> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        let named = || parts.headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok();
        // Lauscht das Panel nur auf einer Adresse im Heimnetz, kommt auch Caddy von dieser
        let own = |p: IpAddr| p.is_loopback() || p == state.config.listen.ip();
        Ok(Self(if peer.is_some_and(own) { named().or(peer) } else { peer }))
    }
}

/// Middleware: Kein fremdes Skript, und keine fremde Seite darf das Panel in einem Rahmen zeigen. Bilder kommen auch von Steam und den
/// Mod-Seiten, von anderen Rechnern nicht: Sie erführen sonst, wer das Panel wann benutzt.
pub async fn protect(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in [
        ("content-security-policy", "default-src 'self'; img-src 'self' data: https://cdn.modrinth.com https://media.forgecdn.net https://*.thunderstore.io https://umod.org https://*.umod.org https://oxidemodusercontent.com https://*.steamstatic.com https://*.steamusercontent.com https://steamuserimages-a.akamaihd.net; style-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
    ] { response.headers_mut().insert(name, HeaderValue::from_static(value)); }
    response
}

/// Middleware: Alles außer GET braucht den Header `X-Panel: 1`. Fremde Webseiten können ihn nicht setzen.
pub async fn require_panel_header(request: Request, next: Next) -> Result<Response> {
    if request.method() != Method::GET && request.headers().get("x-panel").is_none_or(|v| v != "1") {
        return Err(Error::forbidden("Anfrage abgelehnt: Header X-Panel fehlt"));
    }
    Ok(next.run(request).await)
}

/// Middleware: Endet die Sitzung, während der Inhalt noch ankommt, bricht er ab. Die Extraktoren prüfen sie vorher, sonst
/// ließe sich eine Anfrage beginnen und erst nach einem Passwortwechsel oder dem Löschen des Kontos zu Ende schicken.
pub async fn recheck_session(State(state): State<AppState>, request: Request, next: Next) -> Response {
    // Bei der Anmeldung darf ein altes Cookie dabei sein
    if request.method() == Method::GET || request.uri().path() == "/api/login" || request.body().is_end_stream() { return next.run(request).await; }
    let (parts, body) = request.into_parts();
    let headers = parts.headers.clone();
    let check = move || match session::user(&state, &headers) {
        Ok(Some(_)) => Ok(()),
        _ => Err(axum::Error::new(std::io::Error::other("Sitzung beendet"))),
    };
    let (at_end, mut last) = (check.clone(), Instant::now());
    let body = body.into_data_stream().map(move |part| {
        if last.elapsed() > Duration::from_secs(1) { check()?; last = Instant::now(); }
        part
    }).chain(stream::once(async move { at_end().map(|()| Bytes::new()) }));
    next.run(Request::from_parts(parts, Body::from_stream(body))).await
}

/// Beim ersten Start den Admin anlegen.
pub async fn ensure_admin(state: &AppState) -> Result<()> {
    let given = std::env::var("INSTANCEFORGE_ADMIN_PASSWORD").ok().filter(|p| !p.is_empty());
    if let Some(password) = users::create_first_admin(state, given).await? {
        println!("\nErster Start: Admin angelegt.\n  Name:     admin\n  Passwort: {password}\nDas Passwort wird nur dieses eine Mal angezeigt.\n");
    }
    Ok(())
}

/// So lange darf der Inhalt einer kleinen Anfrage brauchen.
const BODY_TIME: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 20_000 });

/// JSON-Objekt der Anfrage. Der Extraktor schlägt nie fehl, damit auch ungültige Versuche ins Protokoll kommen.
struct Input(Option<Map<String, Value>>);

impl FromRequest<AppState> for Input {
    type Rejection = Infallible;
    async fn from_request(request: Request, state: &AppState) -> std::result::Result<Self, Infallible> {
        // Ohne Frist hielte jeder ohne Konto beliebig viele Verbindungen offen, auch durch Caddy hindurch
        let body = tokio::time::timeout(BODY_TIME, Bytes::from_request(request, state)).await.ok();
        Ok(Self(body.and_then(|b| b.ok()).and_then(|b| serde_json::from_slice(&b).ok())))
    }
}

impl Input {
    fn get(&self, key: &str) -> Option<&Value> { self.0.as_ref()?.get(key).filter(|v| !v.is_null()) }
    /// Text oder "", wenn das Feld fehlt oder kein Text ist.
    fn text(&self, key: &str) -> &str { self.get(key).and_then(Value::as_str).unwrap_or("") }
    fn flag(&self, key: &str) -> bool { self.get(key).and_then(Value::as_bool).unwrap_or(false) }
    fn check(&self) -> Result<()> {
        if self.0.is_some() { Ok(()) } else { Err(Error::bad("Ungültige Anfrage")) }
    }
    /// Beschreibung fürs Protokoll.
    fn describe(&self, text: impl FnOnce() -> String) -> String {
        if self.0.is_some() { text() } else { "Unvollständige oder ungültige Anfrage".into() }
    }
}

/// Bis zum Ende ausführen, auch wenn der Client die Verbindung trennt. Sonst ließen sich
/// Wartezeit und Protokoll nach einem Fehlversuch durch Abbrechen umgehen.
async fn detached<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
    tokio::spawn(work).await.map_err(Error::internal)?
}
