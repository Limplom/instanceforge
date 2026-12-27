//! Was ein normaler Benutzer auf einem ihm zugewiesenen Server darf. Vergeben wird das nur von Admins, je Server.
use super::{Access, Input, detached};
use crate::{audit, error::{Error, Result}, state::AppState};
use axum::{Json, extract::State};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

type Answer = Result<Json<Value>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right { Start, Stop, Restart, Kill, Console, Command, Config, Players, Mods, Backup, Restore, Files }

/// Recht, Schlüssel (Schnittstelle und Datenbank), Text im Protokoll.
const ALL: [(Right, &str, &str); 12] = [
    (Right::Start, "start", "Starten"),
    (Right::Stop, "stop", "Stoppen"),
    (Right::Restart, "restart", "Neu starten"),
    (Right::Kill, "kill", "Sofort beenden"),
    (Right::Console, "console", "Konsole ansehen"),
    (Right::Command, "command", "Konsolenbefehle"),
    (Right::Config, "config", "Config"),
    (Right::Players, "players", "Whitelist & Blacklist"),
    (Right::Mods, "mods", "Mods & Plugins"),
    (Right::Backup, "backup", "Backups erstellen"),
    (Right::Restore, "restore", "Backups zurückspielen"),
    (Right::Files, "files", "Dateien"),
];

/// Leer heißt: nur sehen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rights(BTreeSet<Right>);

impl Rights {
    pub fn all() -> Self { Self(ALL.iter().map(|x| x.0).collect()) }
    pub fn has(&self, right: Right) -> bool { self.0.contains(&right) }
    pub fn keys(&self) -> Vec<&'static str> { self.select(|x| x.1) }
    fn labels(&self) -> Vec<&'static str> { self.select(|x| x.2) }
    fn select(&self, field: impl Fn(&(Right, &'static str, &'static str)) -> &'static str) -> Vec<&'static str> {
        ALL.iter().filter(|x| self.has(x.0)).map(field).collect()
    }
    /// Aus der Datenbank: Schlüssel mit Leerzeichen getrennt. Unbekannte geben kein Recht.
    pub(super) fn parse(text: &str) -> Self { Self(text.split(' ').filter_map(find).collect()) }
    /// Aus einer Anfrage, ergänzt um das, was ein Recht voraussetzt.
    fn from_input(input: &Input) -> Result<Self> {
        let list = input.get("rights").and_then(Value::as_array).ok_or_else(|| Error::bad("Ungültige Anfrage"))?;
        let mut all = list.iter()
            .map(|v| v.as_str().and_then(find).ok_or_else(|| Error::bad(format!("Unbekanntes Recht: {}", short(v.as_str().unwrap_or("?"))))))
            .collect::<Result<BTreeSet<_>>>()?;
        for (right, needs) in [(Right::Command, Right::Console), (Right::Restore, Right::Backup)] {
            if all.contains(&right) { all.insert(needs); }
        }
        Ok(Self(all))
    }
}

fn find(key: &str) -> Option<Right> { ALL.iter().find(|x| x.1 == key).map(|x| x.0) }
fn short(text: &str) -> String { text.chars().take(100).collect() }

/// Rechte eines normalen Benutzers auf allen Servern, die er sieht.
pub fn of_user(state: &AppState, user: &str) -> Result<HashMap<String, Rights>> {
    let c = state.db.lock();
    let rows = c.prepare("SELECT server, rights FROM access WHERE user = ?1")?
        .query_map([user], |r| Ok((r.get(0)?, Rights::parse(&r.get::<_, String>(1)?))))?.collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub async fn list(State(state): State<AppState>, a: Access) -> Answer {
    a.require_admin()?;
    overview(&state.db.lock(), &a.server)
}

fn overview(c: &Connection, server: &str) -> Answer {
    let users = c.prepare("SELECT user, rights FROM access WHERE server = ?1 ORDER BY user")?
        .query_map([server], |r| Ok(json!({ "name": r.get::<_, String>(0)?, "rights": Rights::parse(&r.get::<_, String>(1)?).keys() })))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let available = c.prepare("SELECT name FROM users WHERE role = 'user' AND name NOT IN (SELECT user FROM access WHERE server = ?1) ORDER BY name")?
        .query_map([server], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(Json(json!({ "users": users, "available": available })))
}

pub async fn save(State(state): State<AppState>, a: Access, input: Input) -> Answer {
    detached(async move {
        // Vorläufiger Text für Abgelehntes, `change` ersetzt ihn durch das, was sich wirklich geändert hat
        let mut what = input.describe(|| {
            let name = short(input.text("name"));
            if input.flag("remove") { return format!("Zugriff von {name} entfernt"); }
            format!("Rechte von {name} geändert: {}", list_text(Rights::from_input(&input).unwrap_or_default().labels()))
        });
        let result = change(&state, &a, &input, &mut what);
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

fn list_text(labels: Vec<&str>) -> String { if labels.is_empty() { "nur ansehen".into() } else { labels.join(", ") } }

fn change(state: &AppState, a: &Access, input: &Input, what: &mut String) -> Answer {
    a.require_admin()?;
    input.check()?;
    let (name, server) = (input.text("name"), a.server.as_str());
    let new = if input.flag("remove") { None } else { Some(Rights::from_input(input)?) };
    let c = state.db.lock();
    match c.query_row("SELECT role FROM users WHERE name = ?1", [name], |r| r.get::<_, String>(0)).optional()?.as_deref() {
        None => return Err(Error::bad("Unbekannter Benutzer")),
        Some("user") => {}
        Some(_) => return Err(Error::bad("Admins dürfen ohnehin alles, Rechte gibt es nur für normale Benutzer")),
    }
    let Some(new) = new else {
        c.execute("DELETE FROM access WHERE user = ?1 AND server = ?2", [name, server])?;
        return overview(&c, server);
    };
    let old: Option<String> = c.query_row("SELECT rights FROM access WHERE user = ?1 AND server = ?2", [name, server], |r| r.get(0)).optional()?;
    *what = match old.map(|x| Rights::parse(&x)) {
        None => format!("Zugriff für {name} eingerichtet: {}", list_text(new.labels())),
        Some(old) => {
            let only = |a: &Rights, b: &Rights, sign: &str| Rights(&a.0 - &b.0).labels().iter().map(|l| format!("{sign}{l}")).collect::<Vec<_>>();
            let diff = [only(&new, &old, "+"), only(&old, &new, "−")].concat();
            format!("Rechte von {name} geändert: {}", if diff.is_empty() { "nichts geändert".into() } else { diff.join(", ") })
        }
    };
    c.execute(
        "INSERT INTO access (user, server, rights) VALUES (?1, ?2, ?3) ON CONFLICT (user, server) DO UPDATE SET rights = excluded.rights",
        params![name, server, new.keys().join(" ")],
    )?;
    overview(&c, server)
}
