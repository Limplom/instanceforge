//! Protokoll: wer hat wann was gemacht. Lesen dürfen es nur Admins.
//!
//! Die Tabelle ist begrenzt. Ist sie voll, verdrängt jeder nur eigene Einträge, und zwar am vollsten Tag an zufälliger Stelle.
//! Wer Spuren überschreiben will, löscht so vor allem seine eigene Flut, und eine Zeile dort zeigt, wie viel fehlt. Wer noch
//! wenig geschrieben hat, darf darüber hinaus schreiben. Erst wenn das sehr viele Konten tun, weicht etwas von dem mit den meisten.
use crate::{auth::Admin, error::{Error, Result}, state::AppState};
use axum::{Json, Router, extract::{Query, State}, routing::get};
use rand::RngExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{borrow::Cow, collections::HashMap, time::{SystemTime, UNIX_EPOCH}};

/// Ab so vielen Einträgen, alle Benutzer zusammen, ist das Protokoll voll. Mehr als doppelt so viele werden es nie.
const MAX_ROWS: i64 = 200_000;
/// Wer höchstens diesen Teil davon belegt, darf auch in ein volles Protokoll schreiben, ohne dass etwas weicht.
const SHARE: i64 = 10;
/// Gleiche Einträge eines Benutzers in dieser Zeit (Sekunden): So viele stehen einzeln da, weitere zählt der letzte davon mit.
const REPEAT_TIME: i64 = 600;
const REPEATS: i64 = 5;
/// Unter so vielen letzten Einträgen wird nach gleichen gesucht.
const LOOK_BACK: i64 = 50;
/// Längere Texte werden gekürzt, in Bytes.
const WHAT_BYTES: usize = 500;
const ERROR_BYTES: usize = 250;
const PAGE: i64 = 100;
/// Statt eines Benutzers, wenn das Panel von selbst handelt. Kein gültiger Benutzername.
pub const PANEL: &str = "(Panel)";
pub const LOGIN: &str = "Am Panel angemeldet";

// Arten von Einträgen, Spalte `kind`
const EVERYDAY: i64 = 0;
/// Rechte, Konten, Passwörter, Löschen, Mods und alles, was nicht ausdrücklich Alltag ist. Weicht zuletzt.
const IMPORTANT: i64 = 1;
/// Zählt nicht als Eintrag des Benutzers: Fremde können sie auf jeden Namen auslösen.
const LOGIN_FAILED: i64 = 2;
/// Abgelehnt oder fehlgeschlagen. Eigene Art, weil sich davon ohne jedes Recht beliebig viele erzeugen lassen.
const FAILED: i64 = 3;
/// Hinweis, dass hier Einträge fehlen, und dasselbe für Fehlanmeldungen. Bleiben immer.
const GAP: i64 = 10;
const LOGIN_GAP: i64 = 12;

/// Anfänge der Texte, die zum Alltag gehören und in großer Zahl vorkommen.
const EVERYDAY_TEXTS: &[&str] = &[
    "Server gestartet", "Server gestoppt", "Server neu gestartet", "Server abgewürgt", "Server automatisch gestartet",
    "Konsolenbefehl: ", "Datei bearbeitet: ", "Datei hochgeladen: ", "Config geändert", "Whitelist: ", "Blacklist: ",
    "Backup erstellt", "Backup heruntergeladen: ", "Automatisches Backup erstellt", "Ältestes Backup gelöscht: ",
];

fn kind(what: &str, error: &str) -> i64 {
    match () {
        () if !error.is_empty() => if what == LOGIN { LOGIN_FAILED } else { FAILED },
        () if EVERYDAY_TEXTS.iter().any(|t| what.starts_with(t)) => EVERYDAY,
        () => IMPORTANT,
    }
}

/// Beim Öffnen der Datenbank: Spalten für Datenbanken von früher und die Zählung je Benutzer, Art und Tag. Die liegt nur im
/// Speicher und entsteht bei jedem Start neu. Schreibt ein anderes Programm in die Datenbank, fehlt das bis dahin nur in der Zählung.
pub fn prepare(c: &mut Connection) -> rusqlite::Result<()> {
    if !c.column_exists(None, "audit", "kind")? {
        let tx = c.transaction()?;
        tx.execute_batch("ALTER TABLE audit ADD COLUMN n INTEGER NOT NULL DEFAULT 1;
            ALTER TABLE audit ADD COLUMN last INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE audit ADD COLUMN kind INTEGER NOT NULL DEFAULT 1;")?;
        tx.execute("UPDATE audit SET kind = CASE what WHEN ?1 THEN ?2 ELSE ?3 END WHERE error <> ''", params![LOGIN, LOGIN_FAILED, FAILED])?;
        for text in EVERYDAY_TEXTS {
            tx.execute("UPDATE audit SET kind = ?1 WHERE error = '' AND substr(what, 1, length(?2)) = ?2", params![EVERYDAY, text])?;
        }
        tx.commit()?;
    }
    c.pragma_update(None, "temp_store", "MEMORY")?;
    c.execute_batch("
        CREATE INDEX IF NOT EXISTS audit_user ON audit(user, kind, id);
        CREATE TEMP TABLE audit_days (
          user TEXT NOT NULL, kind INTEGER NOT NULL, day INTEGER NOT NULL,
          n INTEGER NOT NULL, lo INTEGER NOT NULL, hi INTEGER NOT NULL, -- Zahl der Einträge, kleinste und größte Nummer
          PRIMARY KEY (user, kind, day)
        ) STRICT, WITHOUT ROWID;
        CREATE TEMP TABLE audit_total (n INTEGER NOT NULL) STRICT;
        INSERT INTO audit_days SELECT user, kind, t / 86400, count(*), min(id), max(id) FROM audit GROUP BY 1, 2, 3;
        INSERT INTO audit_total SELECT count(*) FROM audit;
        CREATE TEMP TRIGGER audit_added AFTER INSERT ON main.audit BEGIN
          INSERT INTO audit_days VALUES (new.user, new.kind, new.t / 86400, 1, new.id, new.id)
            ON CONFLICT DO UPDATE SET n = n + 1, lo = min(lo, new.id), hi = max(hi, new.id);
          UPDATE audit_total SET n = n + 1;
        END;
        CREATE TEMP TRIGGER audit_removed AFTER DELETE ON main.audit BEGIN
          UPDATE audit_days SET n = n - 1 WHERE user = old.user AND kind = old.kind AND day = old.t / 86400;
          DELETE FROM audit_days WHERE user = old.user AND kind = old.kind AND day = old.t / 86400 AND n <= 0;
          UPDATE audit_total SET n = n - 1;
        END;")
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/audit", get(list))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Eintrag schreiben. `server` und `error` dürfen leer sein. `what` darf keine Geheimnisse enthalten.
/// Schlägt das Schreiben fehl (Platte voll), läuft die Aktion trotzdem weiter und der Eintrag steht in der Ausgabe des Panels.
pub fn record(state: &AppState, user: &str, server: &str, what: &str, error: &str) {
    if let Err(e) = insert(state, user, server, what, error, now(), MAX_ROWS) {
        let (what, error) = (cut(what, WHAT_BYTES), cut(error, ERROR_BYTES));
        tracing::error!("Protokoll nicht schreibbar: {e}. Eintrag: {user:?} {server:?} {what:?} {error:?}");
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

/// Fehlgeschlagene Anmeldung unter diesem Namen.
pub fn record_login_failure(state: &AppState, user: &str, error: &str) { record(state, user, "", LOGIN, error); }

fn cut(s: &str, bytes: usize) -> Cow<'_, str> {
    if s.len() <= bytes { s.into() } else { format!("{}…", &s[..s.floor_char_boundary(bytes)]).into() }
}

/// Wie `record`, aber in der Transaktion des Aufrufers.
pub fn record_in(c: &Connection, user: &str, server: &str, what: &str) -> rusqlite::Result<()> { write(c, user, server, what, "", now(), MAX_ROWS) }

fn insert(state: &AppState, user: &str, server: &str, what: &str, error: &str, now: i64, keep: i64) -> rusqlite::Result<()> {
    let mut c = state.db.lock();
    let tx = c.transaction()?;
    write(&tx, user, server, what, error, now, keep)?;
    tx.commit()
}

fn write(c: &Connection, user: &str, server: &str, what: &str, error: &str, now: i64, keep: i64) -> rusqlite::Result<()> {
    let (kind, what, error) = (kind(what, error), cut(what, WHAT_BYTES), cut(error, ERROR_BYTES));
    let (same, last): (i64, Option<i64>) = c.prepare_cached(
        "SELECT count(*), max(id) FROM (SELECT id, t, server, what, error FROM audit WHERE user = ?1 AND kind = ?2 ORDER BY id DESC LIMIT ?3)
         WHERE t > ?4 AND t <= ?5 AND server = ?6 AND what = ?7 AND error = ?8",
    )?.query_row(params![user, kind, LOOK_BACK, now - REPEAT_TIME, now, server, what, error], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if same >= REPEATS {
        c.prepare_cached("UPDATE audit SET n = n + 1, last = ?2 WHERE id = ?1")?.execute(params![last, now])?;
    } else {
        c.prepare_cached("INSERT INTO audit (t, user, server, what, error, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?
            .execute(params![now, user, server, what, error, kind])?;
        make_room(c, user, kind == LOGIN_FAILED, c.last_insert_rowid(), now, keep)?;
    }
    Ok(())
}

/// Nach dem Schreiben von `new` Platz schaffen, sodass ein volles Protokoll nicht weiter wächst. `new` selbst bleibt.
fn make_room(c: &Connection, user: &str, login: bool, new: i64, now: i64, keep: i64) -> rusqlite::Result<()> {
    // Fehlanmeldungen zählen für sich, `kind IN (2, 12)`
    let total = || c.prepare_cached("SELECT n FROM audit_total")?.query_row([], |r| r.get::<_, i64>(0));
    let goal = keep.max(total()? - 1);
    for _ in 0..3 { // ein neuer Hinweis belegt den frei gewordenen Platz selbst
        let total = total()?;
        if total <= goal { break; }
        let own: i64 = c.prepare_cached("SELECT coalesce(sum(n), 0) FROM audit_days WHERE user = ?1 AND (kind IN (2, 12)) = ?2")?
            .query_row(params![user, login], |r| r.get(0))?;
        let (user, login) = if own > keep / SHARE { (user.to_owned(), login) } else if total <= keep * 2 { break } else {
            c.prepare_cached("SELECT user, kind IN (2, 12) FROM audit_days GROUP BY 1, 2 ORDER BY sum(n) DESC LIMIT 1")?.query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?
        };
        let bucket = c.prepare_cached("SELECT kind, day, lo, hi FROM audit_days WHERE user = ?1 AND kind < ?2 AND (kind = ?3) = ?4 ORDER BY n * iif(kind = ?5, 1, 4) DESC LIMIT 1")?
            .query_row(params![user, GAP, LOGIN_FAILED, login, IMPORTANT], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
        let Some((kind, day, lo, hi)): Option<(i64, i64, i64, i64)> = bucket else { break };
        let gap_kind = if login { LOGIN_GAP } else { GAP };
        // Zufällig, sonst wüsste man, wie viel Harmloses davor oder danach einen Eintrag sicher verschwinden lässt
        let mut found = None;
        for from in [rand::rng().random_range(lo..=hi), lo] {
            found = c.prepare_cached("SELECT id, t, n FROM audit WHERE user = ?1 AND kind = ?2 AND id BETWEEN ?3 AND ?4 AND id <> ?5 AND t / 86400 = ?6 ORDER BY id LIMIT 1")?
                .query_row(params![user, kind, from, hi, new, day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            if found.is_some() { break; }
        }
        let Some((id, t, n)): Option<(i64, i64, i64)> = found else { break };
        c.prepare_cached("DELETE FROM audit WHERE id = ?1")?.execute([id])?;
        let gap: Option<i64> = c.prepare_cached("SELECT lo FROM audit_days WHERE user = ?1 AND kind = ?2 AND day = ?3")?.query_row(params![user, gap_kind, day], |r| r.get(0)).optional()?;
        match gap {
            Some(gap) => c.prepare_cached("UPDATE audit SET n = n + ?2, last = ?3 WHERE id = ?1")?.execute(params![gap, n, now])?,
            // Nimmt den Platz des ersten entfernten ein, steht also an der richtigen Stelle
            None => c.prepare_cached("INSERT INTO audit (id, t, user, what, n, last, kind) VALUES (?1, ?2, ?3, '', ?4, ?5, ?6)")?.execute(params![id, t, user, n, now, gap_kind])?,
        };
    }
    Ok(())
}

async fn list(State(state): State<AppState>, _: Admin, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>> {
    let filter = |k: &str| q.get(k).map_or("", String::as_str);
    let (server, user) = (filter("server"), filter("user"));
    let offset = filter("offset").parse::<i64>().unwrap_or(0).max(0);
    let c = state.db.lock();
    // Nur vorhandene Filter abfragen, sonst nützt der Index nichts
    let hits = format!("FROM audit WHERE {} AND {}", if server.is_empty() { "?1 = ''" } else { "server = ?1" }, if user.is_empty() { "?2 = ''" } else { "user = ?2" });
    let total: i64 = c.query_row(&format!("SELECT count(*) {hits}"), [server, user], |r| r.get(0))?;
    let rows = c
        .prepare(&format!("SELECT t, user, server, what, error, n, last, kind {hits} ORDER BY id DESC LIMIT {PAGE} OFFSET ?3"))?
        .query_map(params![server, user, offset], |r| {
            let (mut what, mut n): (String, i64) = (r.get(3)?, r.get(5)?);
            if r.get::<_, i64>(7)? >= GAP {
                what = if n == 1 { "Protokoll voll: 1 Eintrag dieses Benutzers von diesem Tag entfernt".into() } else { format!("Protokoll voll: {n} Einträge dieses Benutzers von diesem Tag entfernt") };
                n = 1;
            }
            Ok(json!({
                "t": r.get::<_, i64>(0)?, "user": r.get::<_, String>(1)?, "server": r.get::<_, String>(2)?,
                "what": what, "error": r.get::<_, String>(4)?, "n": n, "last": if n > 1 { r.get(6)? } else { r.get::<_, i64>(0)? },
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

    const DAY: i64 = 86400;
    fn count(p: &Panel, filter: &str) -> i64 { p.state.db.lock().query_row(&format!("SELECT count(*) FROM audit WHERE {filter}"), [], |r| r.get(0)).unwrap() }
    fn log(p: &Panel, user: &str, what: &str, error: &str, t: i64, keep: i64) { insert(&p.state, user, "", what, error, t, keep).unwrap(); }
    /// Die Zählung im Speicher muss der Tabelle entsprechen
    fn check_counts(p: &Panel) {
        let c = p.state.db.lock();
        let wrong: i64 = c.query_row("SELECT count(*) FROM (SELECT user, kind, t / 86400, count(*) FROM audit GROUP BY 1, 2, 3 EXCEPT SELECT user, kind, day, n FROM audit_days)", [], |r| r.get(0)).unwrap();
        let same: bool = c.query_row("SELECT (SELECT n FROM audit_total) = (SELECT count(*) FROM audit) AND (SELECT sum(n) FROM audit_days) = (SELECT count(*) FROM audit)", [], |r| r.get(0)).unwrap();
        assert!(wrong == 0 && same);
    }

    #[test]
    fn long_text_is_cut() {
        let p = Panel::new();
        record(&p.state, "a", "", &"ü".repeat(5000), &"😀".repeat(5000));
        record(&p.state, "a", "", &"x".repeat(WHAT_BYTES), "");
        let log = p.audit();
        assert!(log[0].1.len() <= WHAT_BYTES + 3 && log[0].1.ends_with("ü…") && log[0].2.len() <= ERROR_BYTES + 3 && log[0].2.ends_with("😀…"));
        assert!(!log[1].1.contains('…'));
    }

    #[test]
    fn a_flood_only_displaces_itself() {
        let p = Panel::new();
        for i in 0..100 { log(&p, "chef", &format!("Benutzer u{i} angelegt"), "", i * DAY / 10, 1000); }
        for i in 0..30 { log(&p, "anna", &format!("Konsolenbefehl: {i}"), "", 50 * DAY, 1000); }
        log(&p, "eva", "Mod installiert: Böse", "", 90 * DAY, 1000);
        log(&p, "eva", "Konsolenbefehl: op eva", "", 99 * DAY, 1000);
        log(&p, "eva", "Rechte von x geändert", "", 100 * DAY, 1000);
        for i in 0..5000 {
            log(&p, "eva", &format!("Konsolenbefehl: say {i}"), "", 100 * DAY + i, 1000);
            log(&p, "eva", &format!("Version geändert: 1 → {i}"), "Nein", 100 * DAY + i, 1000);
        }
        assert_eq!((count(&p, "1"), count(&p, "user = 'chef'"), count(&p, "user = 'anna'")), (1000, 100, 30));
        for x in ["Mod installiert: Böse", "Konsolenbefehl: op eva", "Rechte von x geändert", "Konsolenbefehl: say 4999"] {
            assert_eq!(count(&p, &format!("what = '{x}'")), 1, "{x}: ältere und wichtige eigene Einträge bleiben, der neueste auch");
        }
        let kept: i64 = p.state.db.lock().query_row("SELECT (SELECT n FROM audit WHERE kind = 10) + (SELECT count(*) FROM audit WHERE user = 'eva' AND kind <> 10)", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 10_003, "der Hinweis nennt, wie viele fehlen");
        check_counts(&p);
    }

    #[test]
    fn small_writers_displace_nobody() {
        let p = Panel::new();
        for i in 0..100 { log(&p, "chef", &format!("Benutzer u{i} angelegt"), "", i, 200); }
        for i in 0..100 { log(&p, PANEL, &format!("Ältestes Backup gelöscht: {i}"), "", i, 200); }
        for i in 0..100 { log(&p, "viel", &format!("Konsolenbefehl: {i}"), "", DAY + i, 200); }
        assert_eq!((count(&p, "user = 'viel' AND kind = 0"), count(&p, "1")), (19, 220), "mit dem Hinweis 20: über dem eigenen Anteil zahlt jeder selbst");
        for i in 0..15 { log(&p, "neu", &format!("Konsolenbefehl: {i}"), "", DAY + i, 200); }
        assert_eq!((count(&p, "user = 'neu'"), count(&p, "user = 'viel' AND kind = 0"), count(&p, "1")), (15, 19, 235));
        assert_eq!((count(&p, "user = 'chef'"), count(&p, &format!("user = '{PANEL}'"))), (100, 100));
        // Ganz viele Konten: Erst jetzt weicht etwas, und zwar von denen mit den meisten Einträgen
        for i in 0..250 { log(&p, &format!("u{}", i / 10), &format!("Konsolenbefehl: {i}"), "", 2 * DAY + i, 200); }
        assert_eq!((count(&p, "1"), count(&p, "user = 'neu'")), (400, 15));
        assert!(count(&p, "user = 'chef'") < 80);
        check_counts(&p);
    }

    #[test]
    fn strangers_cannot_displace_with_wrong_logins() {
        let p = Panel::new();
        for i in 0..90 { log(&p, "anna", &format!("Konsolenbefehl: {i}"), "", i, 100); }
        for i in 0..500 { log(&p, "anna", LOGIN, "Name oder Passwort falsch", i * 200, 100); }
        assert_eq!(count(&p, "user = 'anna' AND kind = 0"), 90, "Fehlanmeldungen verdrängen nur einander");
        check_counts(&p);
    }

    #[tokio::test]
    async fn repeated_entries_are_counted() {
        let p = Panel::new();
        for i in 0..500 { log(&p, "unbekannt", LOGIN, "falsch", 1000 + i, 1000); }
        log(&p, "anna", LOGIN, "falsch", 1500, 1000);
        log(&p, "unbekannt", LOGIN, "", 1500, 1000);
        p.user("chef", Role::Admin);
        let rows = p.get("/api/audit", &p.session("chef")).await.1["rows"].clone();
        assert_eq!(rows.as_array().unwrap().len(), REPEATS as usize + 2);
        assert_eq!((&rows[0]["n"], &rows[0]["last"], &rows[0]["t"]), (&json!(1), &json!(1500), &json!(1500)));
        assert_eq!((&rows[2]["n"], &rows[2]["last"], &rows[2]["t"]), (&json!(496), &json!(1499), &json!(1004)));
        log(&p, "unbekannt", LOGIN, "falsch", 1000 + REPEAT_TIME, 1000);
        assert_eq!(count(&p, "1"), REPEATS + 3, "nach einer Weile wieder einzeln");
        // Uhr zurückgestellt: nicht für immer am alten Eintrag weiterzählen
        log(&p, "unbekannt", LOGIN, "falsch", 10, 1000);
        assert_eq!(count(&p, "1"), REPEATS + 4);
    }

    #[test]
    fn every_kind_is_told_apart() {
        for (what, error, want) in [
            ("Konsolenbefehl: op x", "", EVERYDAY), ("Server gestartet", "", EVERYDAY), ("Server gelöscht", "", IMPORTANT), (LOGIN, "", IMPORTANT),
            ("Etwas Neues", "", IMPORTANT), (LOGIN, "falsch", LOGIN_FAILED), ("Server gestartet", "Nein", FAILED),
        ] { assert_eq!(kind(what, error), want, "{what}"); }
    }
}
