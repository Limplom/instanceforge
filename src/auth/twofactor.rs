//! Zwei-Faktor-Anmeldung, freiwillig je Konto: Codes aus einer App (TOTP, RFC 6238) und Notfallcodes.
//!
//! Der Schlüssel muss lesbar in der Datenbank stehen, sonst ließe sich kein Code nachrechnen. Lesen kann sie nur der Benutzer
//! des Panels. Heraus kommt er nur einmal, beim Einrichten.
//!
//! Raten: Drei Zeitschritte gelten, ein Versuch trifft also mit 3 zu 1 000 000. Nach je `ROUND` falschen Codes ist das Konto
//! gesperrt, erst 15 Minuten, dann immer doppelt so lang bis zu einem Tag. Auf Dauer bleiben 5 Versuche am Tag, im Jahr eine
//! Chance von 0,6 %. Aussperren kann damit nur, wer das Passwort kennt, und Notfallcodes gelten trotzdem.
use super::{Client, Input, User, detached, password, session, users};
use crate::{audit, error::{Error, Result}, state::AppState, steam};
use axum::{Json, extract::State, http::{HeaderMap, StatusCode}};
use qrcode::{Color, QrCode};
use rand::{RngExt, seq::IndexedRandom};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, net::IpAddr, sync::{LazyLock, Mutex, MutexGuard}, time::{Duration, Instant}};

type Answer = Result<Json<Value>>;
type Secret = [u8; 20];

const STEP: i64 = 30;
const ROUND: i64 = 5;
const DAY: i64 = 24 * 3600;
const RECOVERY_CODES: usize = 10;
/// Ohne leicht zu verwechselnde Zeichen. Zwölf davon sind 60 Bit, das lässt sich nicht raten.
const RECOVERY_CHARS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const WRONG: &str = "Der Code ist falsch oder abgelaufen";

fn hmac(key: &Secret, message: &[u8]) -> Secret {
    let pad = |with: u8| { let mut block = [with; 64]; for (b, k) in block.iter_mut().zip(key) { *b ^= k; } block };
    let inner = Sha1::new().chain_update(pad(0x36)).chain_update(message).finalize();
    Sha1::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

/// Code für einen Zeitschritt, RFC 4226.
pub(super) fn code(key: &Secret, step: i64) -> String {
    let mac = hmac(key, &step.to_be_bytes());
    let at = usize::from(mac[19] & 15);
    let n = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]);
    format!("{:06}", n % 1_000_000)
}

/// Base32 nach RFC 4648, so wollen es die Apps.
fn base32(key: &Secret) -> String {
    key.chunks(5).flat_map(|part| {
        let bits = part.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        (0..8).rev().map(move |i| char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[(bits >> (5 * i) & 31) as usize]))
    }).collect()
}

/// Zeilen aus `0` und `1` samt weißem Rand, wie bei Steam. Fragt keinen fremden Dienst.
fn picture(name: &str, secret: &str) -> Result<Vec<String>> {
    let qr = QrCode::new(format!("otpauth://totp/InstanceForge:{name}?secret={secret}&issuer=InstanceForge")).map_err(Error::internal)?;
    let width = qr.width() + 8;
    let edge = || std::iter::repeat_n("0".repeat(width), 4);
    let colors = qr.to_colors();
    let rows = colors.chunks(qr.width()).map(|r| format!("0000{}0000", r.iter().map(|c| if *c == Color::Dark { '1' } else { '0' }).collect::<String>()));
    Ok(edge().chain(rows).chain(edge()).collect())
}

/// Leerzeichen und Striche dürfen mit abgetippt werden.
fn tidy(code: &str) -> String { code.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect() }

fn hash(user: &str, code: &str) -> String { Sha256::digest(format!("{user}:{code}")).iter().map(|b| format!("{b:02x}")).collect() }

/// Ersetzt alle Notfallcodes. Lesbar gibt es sie nur hier.
fn new_recovery(c: &Connection, user: &str) -> Result<Vec<String>> {
    let mut rng = rand::rng();
    c.execute("DELETE FROM recovery WHERE user = ?1", [user])?;
    (0..RECOVERY_CODES).map(|_| {
        let code: String = (0..12).map(|_| char::from(*RECOVERY_CHARS.choose(&mut rng).expect("nicht leer"))).collect();
        c.execute("INSERT INTO recovery (user, hash) VALUES (?1, ?2)", [user, &hash(user, &code)])?;
        Ok(format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]))
    }).collect()
}

fn left(c: &Connection, user: &str) -> rusqlite::Result<i64> { c.query_row("SELECT count(*) FROM recovery WHERE user = ?1", [user], |r| r.get(0)) }

pub fn is_on(c: &Connection, user: &str) -> rusqlite::Result<bool> { c.query_row("SELECT EXISTS (SELECT 1 FROM twofactor WHERE user = ?1)", [user], |r| r.get(0)) }

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nicht eingeschaltet, oder der Code stimmt. Bei einem Notfallcode die Zahl der übrigen.
    Passed(Option<i64>),
    /// Eingeschaltet, aber es kam kein Code.
    Missing,
    /// Falsch, zählt für die Sperren. Mit dem Text für den Benutzer.
    Wrong(&'static str),
    /// Zu viele falsche Codes, noch so viele Minuten.
    Locked(i64),
}

/// Code prüfen und verbrauchen, erst nach richtigem Passwort aufrufen. Läuft in einer Transaktion des Aufrufers: So zählen auch
/// gleichzeitige Versuche nacheinander, und kein Code gilt doppelt. Auch nach einem falschen Code muss er sie abschließen.
pub fn check(c: &Connection, user: &str, given: &str, now: i64) -> Result<Outcome> {
    let row: Option<(Secret, i64, i64, i64)> = c.query_row("SELECT secret, step, failed, locked FROM twofactor WHERE user = ?1", [user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
    let Some((secret, last, failed, locked)) = row else { return Ok(Outcome::Passed(None)) };
    let given = tidy(given);
    if given.is_empty() { return Ok(Outcome::Missing); }
    if given.len() != 6 || !given.bytes().all(|b| b.is_ascii_digit()) {
        let used = c.execute("DELETE FROM recovery WHERE user = ?1 AND hash = ?2", [user, &hash(user, &given)])?;
        return Ok(if used == 1 { Outcome::Passed(Some(left(c, user)?)) } else { Outcome::Wrong(WRONG) });
    }
    // Liegt das Ende der Sperre zu weit weg, wurde die Uhr zurückgestellt
    if (1..=DAY).contains(&(locked - now)) { return Ok(Outcome::Locked((locked - now + 59) / 60)); }
    let step = now / STEP;
    // Ebenso der letzte Zeitschritt: Sonst gälte kein Code mehr, bis die Uhr ihn wieder erreicht
    let last = if last > step + 1 { 0 } else { last };
    let hit = (step - 1..=step + 1).rev().find(|s| code(&secret, *s) == given);
    if let Some(hit) = hit && hit > last {
        // Tippfehler sind damit vergessen, die Länge der nächsten Sperre nicht: Sonst hülfe jede Anmeldung des Besitzers beim Raten
        c.execute("UPDATE twofactor SET step = ?2, failed = failed - failed % ?3 WHERE user = ?1", params![user, hit, ROUND])?;
        return Ok(Outcome::Passed(None));
    }
    let failed = if now - locked > 7 * DAY { failed % ROUND } else { failed } + 1;
    let locked = if failed % ROUND == 0 { now + (15 * 60 << (failed / ROUND - 1).min(10)).min(DAY) } else { locked };
    c.execute("UPDATE twofactor SET failed = ?2, locked = ?3 WHERE user = ?1", [&user as &dyn rusqlite::ToSql, &failed, &locked])?;
    Ok(Outcome::Wrong(if hit.is_some() { "Dieser Code wurde schon benutzt. Warte auf den nächsten" } else { WRONG }))
}

pub fn locked(minutes: i64) -> Error {
    Error::User(StatusCode::TOO_MANY_REQUESTS, format!("Zu viele falsche Codes. Bitte in {minutes} Minuten wieder versuchen oder einen Notfallcode nehmen"))
}

/// Nach einem neuen Passwort: Wer mit dem alten geraten hat, kommt nicht mehr bis zum Code.
pub fn forgive(c: &Connection, user: &str) -> rusqlite::Result<()> { c.execute("UPDATE twofactor SET failed = 0, locked = 0 WHERE user = ?1", [user]).map(drop) }

/// `false`, wenn sie gar nicht an war.
pub fn turn_off(c: &Connection, user: &str) -> rusqlite::Result<bool> {
    c.execute("DELETE FROM recovery WHERE user = ?1", [user])?;
    Ok(c.execute("DELETE FROM twofactor WHERE user = ?1", [user])? == 1)
}

pub fn record_recovery(state: &AppState, user: &str, left: i64) { audit::record(state, user, "", &format!("Notfallcode benutzt, noch {left} übrig"), ""); }

/// Begonnenes Einrichten je Sitzung. Gespeichert wird der Schlüssel erst, wenn die App einen richtigen Code gezeigt hat.
static PENDING: LazyLock<Mutex<HashMap<String, (Secret, Instant)>>> = LazyLock::new(Mutex::default);
const PENDING_TIME: Duration = Duration::from_secs(15 * 60);

fn pending() -> MutexGuard<'static, HashMap<String, (Secret, Instant)>> {
    let mut all = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, (_, at)| at.elapsed() < PENDING_TIME);
    all
}

pub(super) async fn show(State(state): State<AppState>, user: User) -> Answer {
    let c = state.db.lock();
    Ok(Json(json!({ "on": is_on(&c, &user.name)?, "left": left(&c, &user.name)? })))
}

pub(super) async fn change(State(state): State<AppState>, user: User, Client(address): Client, headers: HeaderMap, input: Input) -> Answer {
    detached(async move {
        let session = session::token_hash(&headers).unwrap_or_default();
        let (what, result) = match input.text("do") {
            "begin" => ("Zwei-Faktor-Anmeldung: Einrichten begonnen", begin(&state, &user.name, address, session, &input).await),
            "confirm" => ("Zwei-Faktor-Anmeldung eingeschaltet", confirm(&state, &user.name, &session, &input)),
            "codes" => ("Neue Notfallcodes erzeugt", with_code(&state, &user.name, address, &input, |c, name| Ok(json!({ "codes": new_recovery(c, name)? }))).await),
            "off" => ("Zwei-Faktor-Anmeldung ausgeschaltet", with_code(&state, &user.name, address, &input, |c, name| { turn_off(c, name)?; Ok(json!({})) }).await),
            _ => ("Unvollständige oder ungültige Anfrage", Err(Error::bad("Ungültige Anfrage"))),
        };
        audit::record_result(&state, &user.name, "", what, result)
    }).await
}

/// Mit einer fremden Sitzung allein geht hier nichts, sonst ließe sich der Besitzer damit aussperren.
async fn password(state: &AppState, name: &str, address: Option<IpAddr>, input: &Input) -> Result<password::Try> {
    let attempt = password::check_address(address)?;
    if password::verify(state, name, input.text("password")).await?.is_none() { attempt.failed(); return Err(Error::bad("Passwort falsch")); }
    Ok(attempt)
}

fn already() -> Error { Error::conflict("Die Zwei-Faktor-Anmeldung ist schon eingeschaltet") }

async fn begin(state: &AppState, name: &str, address: Option<IpAddr>, session: String, input: &Input) -> Answer {
    password(state, name, address, input).await?;
    if is_on(&state.db.lock(), name)? { return Err(already()); }
    let secret: Secret = rand::rng().random();
    let text = base32(&secret);
    let qr = picture(name, &text)?;
    pending().insert(session, (secret, Instant::now()));
    Ok(Json(json!({ "secret": text, "qr": qr })))
}

fn confirm(state: &AppState, name: &str, session: &str, input: &Input) -> Answer {
    let secret = pending().get(session).map(|x| x.0).ok_or_else(|| Error::bad("Das hat zu lange gedauert. Bitte noch einmal von vorn beginnen"))?;
    let (given, now) = (tidy(input.text("code")), audit::now() / STEP);
    let step = (now - 1..=now + 1).rev().find(|s| code(&secret, *s) == given).ok_or_else(|| Error::bad(WRONG))?;
    let mut c = state.db.lock();
    let tx = c.transaction_with_behavior(Immediate)?;
    if tx.execute("INSERT OR IGNORE INTO twofactor (user, secret, step) VALUES (?1, ?2, ?3)", params![name, secret, step])? == 0 { return Err(already()); }
    let codes = new_recovery(&tx, name)?;
    tx.execute("DELETE FROM sessions WHERE user = ?1 AND token_hash <> ?2", [name, session])?;
    tx.commit()?;
    pending().remove(session);
    Ok(Json(json!({ "codes": codes })))
}

/// Was Passwort und Code braucht. Ein Notfallcode reicht nur zum Ausschalten.
async fn with_code(state: &AppState, name: &str, address: Option<IpAddr>, input: &Input, work: impl FnOnce(&Connection, &str) -> Result<Value>) -> Answer {
    let attempt = password(state, name, address, input).await?;
    let given = input.text("code");
    if input.text("do") == "codes" && tidy(given).len() > 6 { return Err(Error::bad("Dafür brauchst du einen Code aus der App")); }
    let (outcome, answer) = {
        let mut c = state.db.lock();
        let tx = c.transaction_with_behavior(Immediate)?;
        if !is_on(&tx, name)? { return Err(Error::bad("Die Zwei-Faktor-Anmeldung ist nicht eingeschaltet")); }
        let outcome = check(&tx, name, given, audit::now())?;
        let answer = if let Outcome::Passed(_) = outcome { work(&tx, name)? } else { Value::Null };
        tx.commit()?;
        (outcome, answer)
    };
    match outcome {
        Outcome::Passed(recovery) => {
            if let Some(left) = recovery { record_recovery(state, name, left); }
            Ok(Json(answer))
        }
        Outcome::Missing => Err(Error::bad("Bitte den Code eingeben")),
        Outcome::Locked(minutes) => Err(locked(minutes)),
        Outcome::Wrong(text) => { attempt.failed(); password::pause().await; Err(Error::bad(text)) }
    }
}

/// Ein Admin schaltet sie für jemanden aus, der sein Handy verloren hat.
pub(super) async fn remove(State(state): State<AppState>, user: User, input: Input) -> Answer {
    let what = input.describe(|| format!("Zwei-Faktor-Anmeldung von {} ausgeschaltet", input.text("name").chars().take(200).collect::<String>()));
    audit::record_result(&state, &user.name, "", &what, remove_for(&state, &user, &input))
}

fn remove_for(state: &AppState, user: &User, input: &Input) -> Answer {
    user.require_admin()?;
    input.check()?;
    let name = input.text("name");
    users::may_change(state, user, name)?;
    // Wie bei einem neuen Passwort: Kein anderer Admin soll so an das Steam-Konto oder den CurseForge-Schlüssel kommen
    let account = steam::claim(state, name).ok_or_else(users::steam_busy)?;
    let mut c = state.db.lock();
    let tx = c.transaction_with_behavior(Immediate)?;
    if users::role_of(&tx, &user.name)?.as_deref() != Some("admin") { return Err(Error::forbidden("Dafür brauchst du Admin-Rechte")); }
    if users::role_of(&tx, name)?.is_none() { return Err(Error::bad("Unbekannter Benutzer")); }
    if !turn_off(&tx, name)? { return Err(Error::bad("Die Zwei-Faktor-Anmeldung ist nicht eingeschaltet")); }
    tx.execute("DELETE FROM sessions WHERE user = ?1", [name])?;
    tx.execute("DELETE FROM curseforge WHERE user = ?1", [name])?;
    steam::forget(&account)?;
    tx.commit()?;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_from_the_rfcs() {
        let key = b"12345678901234567890";
        for (step, want) in ["755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871", "520489"].iter().enumerate() { assert_eq!(code(key, step as i64), *want, "RFC 4226 {step}"); }
        // Dort stehen 8 Stellen, die letzten 6 davon sind der kurze Code
        for (time, want) in [(59, "94287082"), (1111111109, "07081804"), (1111111111, "14050471"), (1234567890, "89005924"), (2000000000, "69279037"), (20000000000i64, "65353130")] { assert_eq!(code(key, time / STEP), want[2..], "RFC 6238 {time}"); }
        assert_eq!(base32(key), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn picture_is_square_with_an_edge() {
        let rows = picture("kim", &base32(&[7; 20])).unwrap();
        assert!(rows.iter().all(|r| r.len() == rows.len() && r.starts_with("0000") && r.ends_with("0000") && r.bytes().all(|b| b == b'0' || b == b'1')));
        assert!(!rows[3].contains('1') && rows[4].starts_with("000011111110"));
    }

    const KEY: Secret = [9; 20];
    const T: i64 = 1_800_000_000;
    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../schema.sql")).unwrap();
        c.execute("INSERT INTO users (name, role, hash) VALUES ('kim', 'user', 'x')", []).unwrap();
        c.execute("INSERT INTO twofactor (user, secret, step) VALUES ('kim', ?1, 0)", [KEY]).unwrap();
        c
    }
    fn wrong(now: i64) -> &'static str { ["000000", "111111", "222222", "333333"].into_iter().find(|w| (-1..=1).all(|d| code(&KEY, now / STEP + d) != *w)).unwrap() }

    #[test]
    fn each_step_counts_once_and_the_clock_may_be_a_little_off() {
        let c = db();
        let at = |step: i64, now: i64| check(&c, "kim", &code(&KEY, step), now).unwrap();
        let s = T / STEP;
        assert_eq!(at(s - 2, T), Outcome::Wrong(WRONG));
        assert_eq!(at(s + 2, T), Outcome::Wrong(WRONG));
        for step in [s - 1, s, s + 1] {
            assert_eq!(at(step, T), Outcome::Passed(None));
            assert!(matches!(at(step, T), Outcome::Wrong(x) if x.contains("schon benutzt")));
            forgive(&c, "kim").unwrap();
        }
        assert!(matches!(at(s, T), Outcome::Wrong(_)), "ältere gelten nach einem neueren auch nicht mehr");
        assert_eq!(at(s - 1000, T - 1000 * STEP), Outcome::Passed(None), "Uhr zurückgestellt");
        assert_eq!(check(&c, "kim", " - ", T).unwrap(), Outcome::Missing);
        assert_eq!(check(&c, "lena", "", T).unwrap(), Outcome::Passed(None), "nicht eingeschaltet");
    }

    #[test]
    fn guessing_gets_slower_and_slower() {
        let c = db();
        let (mut now, mut tries, mut waits) = (T, 0, vec![]);
        while now < T + 365 * DAY {
            match check(&c, "kim", wrong(now), now).unwrap() {
                Outcome::Wrong(_) => tries += 1,
                Outcome::Locked(minutes) => { waits.push(minutes); now += minutes * 60; }
                x => panic!("{x:?}"),
            }
        }
        assert_eq!(waits[..8], [15, 30, 60, 120, 240, 480, 960, 1440]);
        assert!(tries < 1900, "{tries} Versuche im Jahr, zusammen {} %", tries as f64 * 3e-4);

        // Gesperrt gilt auch der richtige Code nicht, ein Notfallcode schon
        let codes = new_recovery(&c, "kim").unwrap();
        for _ in 0..5 { check(&c, "kim", wrong(now), now).unwrap(); }
        assert!(matches!(check(&c, "kim", &code(&KEY, now / STEP), now).unwrap(), Outcome::Locked(1440)));
        assert_eq!(check(&c, "kim", &codes[0], now).unwrap(), Outcome::Passed(Some(9)));
        assert_eq!(check(&c, "kim", &codes[0], now).unwrap(), Outcome::Wrong(WRONG));
        assert_eq!(check(&c, "kim", &codes[1].replace('-', " ").to_lowercase(), now).unwrap(), Outcome::Passed(Some(8)));
        // Eine Anmeldung des Besitzers verkürzt die nächste Sperre nicht, eine ruhige Woche schon
        now += DAY;
        assert_eq!(check(&c, "kim", &code(&KEY, now / STEP), now).unwrap(), Outcome::Passed(None));
        for _ in 0..5 { check(&c, "kim", wrong(now), now).unwrap(); }
        assert_eq!(check(&c, "kim", wrong(now), now).unwrap(), Outcome::Locked(1440));
        now += 9 * DAY;
        for _ in 0..5 { check(&c, "kim", wrong(now), now).unwrap(); }
        assert_eq!(check(&c, "kim", wrong(now), now).unwrap(), Outcome::Locked(15));
        forgive(&c, "kim").unwrap();
        assert_eq!(check(&c, "kim", &code(&KEY, now / STEP), now).unwrap(), Outcome::Passed(None));
    }

    #[test]
    fn typos_never_add_up() {
        let c = db();
        for i in 0..50 {
            let now = T + i * DAY / 2;
            for _ in 0..4 { assert!(matches!(check(&c, "kim", wrong(now), now).unwrap(), Outcome::Wrong(_))); }
            assert_eq!(check(&c, "kim", &code(&KEY, now / STEP), now).unwrap(), Outcome::Passed(None));
        }
    }

    #[test]
    fn recovery_codes_are_stored_as_hashes_only() {
        let c = db();
        let codes = new_recovery(&c, "kim").unwrap();
        assert_eq!((codes.len(), left(&c, "kim").unwrap()), (10, 10));
        let stored: Vec<String> = c.prepare("SELECT hash FROM recovery").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        for code in &codes { assert!(code.len() == 14 && stored.iter().all(|s| s.len() == 64 && !s.contains(&tidy(code)))); }
        let new = new_recovery(&c, "kim").unwrap();
        assert_eq!(check(&c, "kim", &codes[0], T).unwrap(), Outcome::Wrong(WRONG), "alte gelten nicht mehr");
        assert_eq!(check(&c, "kim", &new[0], T).unwrap(), Outcome::Passed(Some(9)));
    }
}
