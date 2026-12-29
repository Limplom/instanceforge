//! Passwörter: Argon2id und Bremse gegen Durchprobieren.
use crate::{error::{Error, Result}, state::AppState};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::StatusCode;
use rand::seq::IndexedRandom;
use rusqlite::OptionalExtension;
use std::{collections::HashMap, net::IpAddr, sync::{LazyLock, Mutex, MutexGuard}, time::Duration};
use tokio::{sync::Semaphore, time::Instant};

/// Früheste Antwort auf ein falsches Passwort, gerechnet ab Beginn des Versuchs.
const FAILURE_DELAY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2000 });
/// Gleichzeitige Versuche je Benutzername und insgesamt.
const PER_NAME: usize = 5;
const TOTAL: usize = 200;

/// Nach so vielen falschen Passwörtern ist eine Adresse gesperrt, bis `LOCK` seit dem letzten vergangen ist.
const PER_ADDRESS: u32 = 10;
const LOCK: Duration = Duration::from_secs(15 * 60);
/// Mehr Adressen merkt sich das Panel nicht, sonst ließe sich der Speicher füllen.
const ADDRESSES: usize = 50_000;
static FAILED: LazyLock<Mutex<HashMap<IpAddr, Entry>>> = LazyLock::new(Mutex::default);

struct Entry { failed: u32, last: Instant, running: u32 }

/// Bei IPv6 gehört einem Anschluss ein ganzes /64.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(a) => IpAddr::V6((u128::from(a) >> 64 << 64).into()),
        v4 => v4,
    }
}

/// Ein laufender Versuch von einer Adresse. Er zählt bis zum Ergebnis mit, sonst kämen gleichzeitige Anfragen an der Sperre vorbei.
pub struct Try(Option<IpAddr>);

/// Abweisen, wenn von dieser Adresse zu viele falsche Passwörter kamen. `None`: Adresse unbekannt.
pub fn check_address(address: Option<IpAddr>) -> Result<Try> {
    let Some(address) = address.map(network) else { return Ok(Try(None)) };
    let mut all = Try::all();
    if all.len() >= ADDRESSES { all.retain(|_, e| e.running > 0 || e.last.elapsed() < LOCK); }
    if all.len() >= ADDRESSES && !all.contains_key(&address) { return Ok(Try(None)); }
    let entry = all.entry(address).or_insert_with(|| Entry { failed: 0, last: Instant::now(), running: 0 });
    if entry.last.elapsed() >= LOCK { entry.failed = 0; }
    if entry.failed >= PER_ADDRESS {
        return Err(Error::User(StatusCode::TOO_MANY_REQUESTS, "Zu viele falsche Anmeldungen von deiner Adresse. Bitte in 15 Minuten wieder versuchen".into()));
    }
    if entry.failed + entry.running >= PER_ADDRESS { return Err(busy()); }
    entry.running += 1;
    Ok(Try(Some(address)))
}

impl Try {
    fn all() -> MutexGuard<'static, HashMap<IpAddr, Entry>> { FAILED.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Das Passwort war falsch.
    pub fn failed(self) {
        let Some(address) = self.0 else { return };
        tracing::warn!("Falsche Anmeldung von {address}");
        if let Some(e) = Self::all().get_mut(&address) { (e.failed, e.last) = (e.failed + 1, Instant::now()); }
    }
}

impl Drop for Try {
    fn drop(&mut self) {
        let Some(address) = self.0 else { return };
        let mut all = Self::all();
        if let Some(e) = all.get_mut(&address) {
            e.running -= 1;
            if e.failed == 0 && e.running == 0 { all.remove(&address); }
        }
    }
}

fn busy() -> Error { Error::User(StatusCode::TOO_MANY_REQUESTS, "Zu viele Anmeldeversuche. Bitte kurz warten".into()) }

/// Jede Berechnung braucht 19 MB und einen Kern.
static HASHING: Semaphore = Semaphore::const_new(2);
/// Wird bei unbekannten Benutzern geprüft, damit die Antwort gleich lang dauert.
static DUMMY: LazyLock<String> = LazyLock::new(|| compute("kein Passwort").expect("Argon2 mit Standardwerten"));
static RUNNING: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);

fn compute(password: &str) -> Result<String> {
    Ok(Argon2::default().hash_password(password.as_bytes()).map_err(Error::internal)?.to_string())
}

/// Rechnet außerhalb der tokio-Threads. Der Platz wird erst nach der Berechnung frei, auch bei Abbruch der Anfrage.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let permit = HASHING.acquire().await.map_err(Error::internal)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(Error::internal)
}

/// Neues Passwort prüfen und als Argon2id-Hash (PHC-Text) liefern.
pub async fn hash(password: &str) -> Result<String> {
    if password.chars().count() < 8 {
        return Err(Error::bad("Passwort: mindestens 8 Zeichen"));
    }
    let password = password.to_owned();
    blocking(move || compute(&password)).await?
}

/// Zufällig und ohne leicht zu verwechselnde Zeichen, zum Abtippen. Gut 90 Bit.
pub fn random() -> String {
    let mut rng = rand::rng();
    (0..16).map(|_| char::from(*b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789".choose(&mut rng).expect("nicht leer"))).collect()
}

/// Wartezeit nach einem falschen Code.
pub async fn pause() { tokio::time::sleep(FAILURE_DELAY).await; }

/// Belegt einen Platz für einen laufenden Versuch.
struct Attempt(String);

impl Attempt {
    fn running() -> MutexGuard<'static, HashMap<String, usize>> { RUNNING.lock().unwrap_or_else(|e| e.into_inner()) }
    fn begin(name: &str) -> Result<Self> {
        let mut running = Self::running();
        if running.values().sum::<usize>() >= TOTAL || running.get(name).is_some_and(|n| *n >= PER_NAME) {
            return Err(busy());
        }
        *running.entry(name.to_owned()).or_default() += 1;
        Ok(Self(name.to_owned()))
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let mut running = Self::running();
        if let Some(n) = running.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                running.remove(&self.0);
            }
        }
    }
}

/// Passwort prüfen. Stimmt es, kommt der gespeicherte Hash zurück, sonst nach einer Wartezeit `None`.
/// Unbekannte Benutzer verhalten sich genauso. In `auth::detached` aufrufen.
pub async fn verify(state: &AppState, name: &str, password: &str) -> Result<Option<String>> {
    // Ungültige Namen teilen sich einen Platz, damit niemand den Speicher mit langen Namen füllt
    let _attempt = Attempt::begin(if super::users::valid_name(name) { name } else { "" })?;
    let answer = Instant::now() + FAILURE_DELAY;
    let stored: Option<String> = state.db.lock().query_row("SELECT hash FROM users WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    let password = password.to_owned();
    let matched = blocking(move || {
        let against: &str = stored.as_deref().unwrap_or_else(|| DUMMY.as_str());
        let ok = Argon2::default().verify_password(password.as_bytes(), against).is_ok();
        stored.filter(|_| ok)
    })
    .await?;
    if matched.is_none() {
        tokio::time::sleep_until(answer).await;
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hashes_are_argon2id_and_salted() {
        let (a, b) = (hash("geheim123").await.unwrap(), hash("geheim123").await.unwrap());
        assert!(a.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{a}");
        assert_ne!(a, b);
        assert!(hash("1234567").await.is_err());
        assert!(hash("äöüäöüäö").await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn addresses_are_locked_for_a_while() {
        let ip = |s: &str| Some(s.parse().unwrap());
        for _ in 0..PER_ADDRESS { check_address(ip("2001:db8::1")).unwrap().failed(); }
        assert!(check_address(ip("2001:db8::ffff:2")).is_err(), "gleicher Anschluss");
        assert!(check_address(ip("2001:db8:0:1::1")).is_ok() && check_address(ip("192.0.2.1")).is_ok() && check_address(None).is_ok());
        tokio::time::advance(LOCK).await;
        assert!(check_address(ip("2001:db8::1")).is_ok());
        check_address(ip("2001:db8::1")).unwrap().failed();
        assert!(check_address(ip("2001:db8::1")).is_ok(), "zählt wieder von vorn");
    }

    #[test]
    fn simultaneous_attempts_count_too() {
        let ip = Some("192.0.2.77".parse().unwrap());
        let held: Vec<_> = (0..PER_ADDRESS).map(|_| check_address(ip).unwrap()).collect();
        assert!(check_address(ip).is_err());
        drop(held);
        assert!(!Try::all().contains_key(&ip.unwrap()), "gelungene Anmeldungen zählen nicht");
        let held: Vec<_> = (0..PER_ADDRESS).map(|_| check_address(ip).unwrap()).collect();
        held.into_iter().for_each(Try::failed);
        assert!(check_address(ip).is_err());
    }

    #[test]
    fn attempts_are_limited_per_name() {
        let held: Vec<_> = (0..PER_NAME).map(|_| Attempt::begin("bremse").unwrap()).collect();
        assert!(matches!(Attempt::begin("bremse"), Err(Error::User(StatusCode::TOO_MANY_REQUESTS, _))));
        assert!(Attempt::begin("bremse-andere").is_ok());
        drop(held);
        assert!(Attempt::begin("bremse").is_ok());
        assert!(!Attempt::running().contains_key("bremse"));
    }
}
