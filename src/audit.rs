//! Protokoll: wer hat wann was gemacht. Lesen dürfen es nur Admins.
use crate::{auth::Admin, error::{Error, Result}, state::AppState};
use axum::{Json, Router, extract::{Query, State}, routing::get};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{collections::HashMap, time::{SystemTime, UNIX_EPOCH}};

/// Ältere Einträge werden gelöscht.
const MAX_ROWS: i64 = 200_000;
const PAGE: i64 = 100;
/// Statt eines Benutzers, wenn das Panel von selbst handelt. Kein gültiger Benutzername.
pub const PANEL: &str = "(Panel)";
pub const LOGIN: &str = "Am Panel angemeldet";
/// So viele Fehlanmeldungen je Name und Minute werden einzeln protokolliert. Ohne Grenze könnte
/// jeder ohne Konto das Protokoll fluten und damit alte Einträge verdrängen.
const LOGIN_FAILURES_PER_MINUTE: i64 = 5;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/audit", get(list))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Eintrag schreiben. `server` und `error` dürfen leer sein. `what` darf keine Geheimnisse enthalten.
/// Schlägt das Schreiben fehl, läuft die Aktion trotzdem weiter.
pub fn record(state: &AppState, user: &str, server: &str, what: &str, error: &str) {
    if let Err(e) = insert(state, user, server, what, error, MAX_ROWS) {
        tracing::error!("Protokoll nicht schreibbar: {e}");
    }
}

/// Ergebnis einer Aktion protokollieren und unverändert weitergeben. Von internen Fehlern
/// erscheinen keine Einzelheiten.
pub fn record_result<T>(state: &AppState, user: &str, server: &str, what: &str, result: Result<T>) -> Result<T> {
    let error = match &result {
        Ok(_) => String::new(),
        Err(Error::User(_, msg)) => msg.clone(),
        Err(Error::Internal(_)) => "Interner Fehler".into(),
    };
    record(state, user, server, what, &error);
    result
}

/// Fehlgeschlagene Anmeldung, gegen Fluten begrenzt.
pub fn record_login_failure(state: &AppState, user: &str, error: &str) {
    let recent: rusqlite::Result<i64> = state.db.lock().query_row(
        "SELECT count(*) FROM (SELECT * FROM audit ORDER BY id DESC LIMIT 100) WHERE user = ?1 AND what = ?2 AND error <> '' AND t > ?3",
        params![user, LOGIN, now() - 60],
        |r| r.get(0),
    );
    if recent.unwrap_or(0) < LOGIN_FAILURES_PER_MINUTE {
        record(state, user, "", LOGIN, error);
    }
}

/// Wie `record`, aber in der Transaktion des Aufrufers.
pub fn record_in(c: &Connection, user: &str, server: &str, what: &str) -> rusqlite::Result<()> { write(c, user, server, what, "", MAX_ROWS) }

fn insert(state: &AppState, user: &str, server: &str, what: &str, error: &str, keep: i64) -> rusqlite::Result<()> { write(&state.db.lock(), user, server, what, error, keep) }

fn write(c: &Connection, user: &str, server: &str, what: &str, error: &str, keep: i64) -> rusqlite::Result<()> {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    c.execute(
        "INSERT INTO audit (t, user, server, what, error) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now(), user, server, cut(what, 400), cut(error, 200)],
    )?;
    // Gelöscht wird nur am alten Ende, die Nummern sind also lückenlos
    c.execute("DELETE FROM audit WHERE id <= ?1", [c.last_insert_rowid() - keep])?;
    Ok(())
}

async fn list(State(state): State<AppState>, _: Admin, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    let filter = |k: &str| q.get(k).map_or("", String::as_str);
    let (server, user) = (filter("server"), filter("user"));
    let offset = filter("offset").parse::<i64>().unwrap_or(0).max(0);
    let c = state.db.lock();
    const HITS: &str = "FROM audit WHERE (?1 = '' OR server = ?1) AND (?2 = '' OR user = ?2)";
    let total: i64 = c.query_row(&format!("SELECT count(*) {HITS}"), [server, user], |r| r.get(0))?;
    let rows = c
        .prepare(&format!("SELECT t, user, server, what, error {HITS} ORDER BY id DESC LIMIT {PAGE} OFFSET ?3"))?
        .query_map(params![server, user, offset], |r| {
            Ok(json!({
                "t": r.get::<_, i64>(0)?, "user": r.get::<_, String>(1)?, "server": r.get::<_, String>(2)?,
                "what": r.get::<_, String>(3)?, "error": r.get::<_, String>(4)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let names = |sql: &str| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>();
    let next = offset.saturating_add(PAGE);
    Ok(Json(json!({
        "rows": rows,
        "next": (total > next).then_some(next),
        "total": total,
        "servers": names("SELECT DISTINCT server FROM audit WHERE server <> '' ORDER BY server")?,
        "users": names("SELECT DISTINCT user FROM audit ORDER BY user")?,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::Panel, model::Role};
    use axum::http::StatusCode;

    #[tokio::test]
    async fn filters_and_pages() {
        let p = Panel::new();
        p.user("chef", Role::Admin);
        for i in 0..150 {
            record(&p.state, if i % 2 == 0 { "anna" } else { "bernd" }, if i < 120 { "mc" } else { "" }, &format!("Nr {i}"), "");
        }
        let chef = p.session("chef");
        let (code, j) = p.get("/api/audit", &chef).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!((j["total"].as_i64(), j["next"].as_i64(), j["rows"].as_array().unwrap().len()), (Some(150), Some(100), 100));
        assert_eq!(j["rows"][0]["what"], "Nr 149", "neueste zuerst");
        assert_eq!(j["servers"], json!(["mc"]));
        assert_eq!(j["users"], json!(["anna", "bernd"]));
        let (_, j) = p.get("/api/audit?offset=100", &chef).await;
        assert_eq!((j["next"].clone(), j["rows"].as_array().unwrap().len()), (Value::Null, 50));
        let (_, j) = p.get("/api/audit?server=mc&user=anna", &chef).await;
        assert_eq!(j["total"], 60);
        for odd in ["/api/audit?offset=-5", "/api/audit?offset=abc", "/api/audit?offset=9223372036854775807"] {
            assert_eq!(p.get(odd, &chef).await.0, StatusCode::OK, "{odd}");
        }
        let (_, j) = p.get("/api/audit?server=%27%20OR%201%3D1--", &chef).await;
        assert_eq!(j["total"], 0);
    }

    #[tokio::test]
    async fn only_admins_read() {
        let p = Panel::new();
        p.user("anna", Role::User);
        assert_eq!(p.get("/api/audit", "").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(p.get("/api/audit", &p.session("anna")).await.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn old_rows_are_dropped_and_long_text_is_cut() {
        let p = Panel::new();
        for i in 0..8 {
            insert(&p.state, "a", "", &format!("{i}{}", "ü".repeat(500)), &"ß".repeat(500), 5).unwrap();
        }
        let c = p.state.db.lock();
        let (n, first, what, error): (i64, String, i64, i64) = c
            .query_row("SELECT count(*), min(substr(what, 1, 1)), max(length(what)), max(length(error)) FROM audit", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!((n, first.as_str(), what, error), (5, "3", 400, 200));
    }

    #[test]
    fn login_failures_cannot_flood() {
        let p = Panel::new();
        for _ in 0..50 {
            record_login_failure(&p.state, "unbekannt", "falsch");
        }
        record_login_failure(&p.state, "anna", "falsch");
        let n: i64 = p.state.db.lock().query_row("SELECT count(*) FROM audit", [], |r| r.get(0)).unwrap();
        assert_eq!(n, LOGIN_FAILURES_PER_MINUTE + 1);
    }
}
