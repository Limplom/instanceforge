//! Hilfen für Tests, auch in anderen Modulen: ein Panel mit eigener Datenbank, angesprochen über den Router.
use super::{Access, session};
use crate::{config::Config, model::Role, state::AppState};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header::{COOKIE, SET_COOKIE}},
    routing::get,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use tower::ServiceExt;

/// Passwort aller mit `Panel::user` angelegten Benutzer.
pub const PASSWORD: &str = "richtig-geheim";

pub struct Panel {
    pub state: AppState,
    app: Router,
    data: PathBuf,
    /// Zweiter Schlüssel je Cookie. `send` schickt ihn mit wie die Oberfläche.
    keys: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl Drop for Panel {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.data); }
}

impl Panel {
    pub fn new() -> Self { Self::with_runtime().0 }

    pub fn with_runtime() -> (Self, std::sync::Arc<crate::servers::tests::Fake>) {
        let runtime = std::sync::Arc::new(crate::servers::tests::Fake::default());
        (Self::on(runtime.clone()), runtime)
    }

    pub fn on(runtime: std::sync::Arc<dyn crate::runtime::Runtime>) -> Self { Self::listening(runtime, "127.0.0.1:0") }

    pub fn listening(runtime: std::sync::Arc<dyn crate::runtime::Runtime>, listen: &str) -> Self {
        let data = std::env::temp_dir().join(format!("instanceforge-test-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&data).unwrap();
        let state = AppState::new(Config { data: data.clone(), listen: listen.parse().unwrap(), https: Some(data.join("https-status")), netguard: Some(data.join("netguard-status")) }, runtime).unwrap();
        // Probe für den Extraktor `Access`, unabhängig vom Modul `servers`
        let probe = Router::new().route("/probe/{n}", get(async |a: Access| a.server)).with_state(state.clone());
        Self { app: crate::app(state.clone()).merge(probe), state, data, keys: Default::default() }
    }

    pub fn user(&self, name: &str, role: Role) {
        use argon2::PasswordHasher;
        static HASH: std::sync::LazyLock<String> =
            std::sync::LazyLock::new(|| argon2::Argon2::default().hash_password(PASSWORD.as_bytes()).unwrap().to_string());
        let role = if role == Role::Admin { "admin" } else { "user" };
        self.state.db.lock().execute("INSERT INTO users (name, role, hash) VALUES (?1, ?2, ?3)", [name, role, &HASH]).unwrap();
    }

    pub fn server(&self, name: &str) {
        self.state.db.lock().execute("INSERT INTO servers (name, spec) VALUES (?1, '{}')", [name]).unwrap();
    }

    /// Server zuweisen, Rechte mit Leerzeichen getrennt.
    pub fn grant(&self, user: &str, server: &str, rights: &str) {
        self.state.db.lock().execute("INSERT OR REPLACE INTO access (user, server, rights) VALUES (?1, ?2, ?3)", [user, server, rights]).unwrap();
    }

    /// Sitzung ohne Anmeldung öffnen. Rückgabe: Cookie-Header.
    pub fn session(&self, name: &str) -> String {
        let hash: String = self.state.db.lock().query_row("SELECT hash FROM users WHERE name = ?1", [name], |r| r.get(0)).unwrap();
        let new = session::open(&self.state.db.lock(), name, &hash).unwrap().unwrap();
        self.keep(&new.token, &new.key)
    }
    fn keep(&self, token: &str, key: &str) -> String {
        let cookie = format!("instanceforge_session={token}");
        self.keys.lock().unwrap().insert(cookie.clone(), key.into());
        cookie
    }

    pub async fn send(&self, mut request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let cookies = request.headers().get(COOKIE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let key = cookies.split("; ").find_map(|c| self.keys.lock().unwrap().get(c).cloned());
        if let Some(key) = key { request.headers_mut().insert("x-key", key.parse().unwrap()); }
        self.send_plain(request).await
    }

    /// Zweiter Schlüssel zu einem Cookie, für Anfragen an `send` vorbei.
    pub fn key(&self, cookie: &str) -> String { self.keys.lock().unwrap()[cookie].clone() }

    /// Ohne zweiten Schlüssel, wie jemand, der nur das Cookie hat.
    pub async fn send_plain(&self, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let r = self.app.clone().oneshot(request).await.unwrap();
        (r.status(), r.headers().clone(), to_bytes(r.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    pub async fn get(&self, path: &str, cookie: &str) -> (StatusCode, Value) {
        let (code, _, body) = self.send(Request::get(path).header(COOKIE, cookie).body(Body::empty()).unwrap()).await;
        (code, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    pub async fn post(&self, path: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
        let (code, _, body) = self.send(post(path, cookie, body.to_string())).await;
        (code, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Echte Anmeldung. Rückgabe: Status und Set-Cookie.
    pub async fn login(&self, name: &str, password: &str) -> (StatusCode, String) {
        let (code, headers, body) = self.send(post("/api/login", "", json!({ "name": name, "password": password }).to_string())).await;
        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
        if let (Some(key), Some(set)) = (answer["key"].as_str(), headers.get(SET_COOKIE)) { self.keep(set.to_str().unwrap().split(['=', ';']).nth(1).unwrap(), key); }
        (code, headers.get(SET_COOKIE).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default())
    }

    /// Protokoll, älteste zuerst: Benutzer, Text, Fehler.
    pub fn audit(&self) -> Vec<(String, String, String)> {
        let c = self.state.db.lock();
        let mut q = c.prepare("SELECT user, what, error FROM audit ORDER BY id").unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
    }
}

pub fn post(path: &str, cookie: &str, body: String) -> Request<Body> {
    Request::builder().method(Method::POST).uri(path).header("x-panel", "1").header("content-type", "application/json").header(COOKIE, cookie).body(Body::from(body)).unwrap()
}
