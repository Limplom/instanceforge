//! Benutzer verwalten.
use super::{Client, Input, User, detached, password, session, twofactor};
use crate::{audit, auth::Admin, error::{Error, Result}, state::AppState, steam};
use axum::{Json, extract::State, http::HeaderMap};
use rand::distr::{Alphanumeric, SampleString};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::BTreeSet, net::IpAddr};

type Answer = Result<Json<Value>>;

pub fn valid_name(n: &str) -> bool {
    (2..=32).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub fn role_of(c: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT role FROM users WHERE name = ?1", [name], |r| r.get(0)).optional()
}

fn servers_of(c: &Connection, name: &str) -> rusqlite::Result<BTreeSet<String>> {
    c.prepare("SELECT server FROM access WHERE user = ?1")?.query_map([name], |r| r.get(0))?.collect()
}

/// Admin anlegen, wenn es noch keinen Benutzer gibt. Liefert das Passwort nur, wenn es hier erzeugt wurde.
pub async fn create_first_admin(state: &AppState, given: Option<String>) -> Result<Option<String>> {
    if state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM users)", [], |r| r.get(0))? {
        return Ok(None);
    }
    let generated = given.is_none();
    let password = given.unwrap_or_else(|| Alphanumeric.sample_string(&mut rand::rng(), 20));
    let hash = password::hash(&password).await?;
    state.db.lock().execute("INSERT INTO users (name, role, hash, main) VALUES ('admin', 'admin', ?1, 1)", [hash])?;
    Ok(generated.then_some(password))
}

pub async fn change_password(State(state): State<AppState>, user: User, Client(address): Client, headers: HeaderMap, input: Input) -> Answer {
    detached(async move {
        let what = input.describe(|| "Eigenes Panel-Passwort geändert".into());
        let result = replace_password(&state, &user, address, &headers, &input).await;
        audit::record_result(&state, &user.name, "", &what, result)
    })
    .await
}

async fn replace_password(state: &AppState, user: &User, address: Option<IpAddr>, headers: &HeaderMap, input: &Input) -> Answer {
    input.check()?;
    let wrong = || Error::bad("Altes Passwort falsch");
    // Sonst ließe sich das Passwort mit einer fremden Sitzung hier durchprobieren
    let attempt = password::check_address(address)?;
    let Some(old) = password::verify(state, &user.name, input.text("old")).await? else {
        attempt.failed();
        return Err(wrong());
    };
    let new = password::hash(input.text("new")).await?;
    let mut c = state.db.lock();
    let tx = c.transaction()?;
    if tx.execute("UPDATE users SET hash = ?1 WHERE name = ?2 AND hash = ?3", params![new, user.name, old])? == 0 {
        return Err(wrong()); // inzwischen von anderer Stelle geändert
    }
    twofactor::forgive(&tx, &user.name)?;
    let current = session::token_hash(headers).unwrap_or_default();
    tx.execute("DELETE FROM sessions WHERE user = ?1 AND token_hash <> ?2", params![user.name, current])?;
    tx.commit()?;
    Ok(Json(json!({})))
}

pub async fn list(State(state): State<AppState>, _: Admin) -> Answer {
    let c = state.db.lock();
    let users = c
        .prepare("SELECT name, role, main, EXISTS (SELECT 1 FROM twofactor WHERE user = name) FROM users ORDER BY rowid")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<Vec<(String, String, bool, bool)>>>()?;
    let mut out = Vec::new();
    for (name, role, main, twofactor) in users {
        // `password` bleibt für die Oberfläche im Format, Passwörter sind aber nicht mehr lesbar
        out.push(json!({ "servers": servers_of(&c, &name)?, "name": name, "role": role, "main": main, "twofactor": twofactor, "password": null }));
    }
    Ok(Json(out.into()))
}

// Die schreibenden Endpunkte nehmen `User` statt `Admin`, damit auch abgelehnte Versuche ins Protokoll kommen.

pub async fn save(State(state): State<AppState>, user: User, input: Input) -> Answer {
    let exists = role_of(&state.db.lock(), input.text("name"))?.is_some();
    let what = input.describe(|| {
        let name: String = input.text("name").chars().take(200).collect();
        if input.flag("delete") {
            return format!("Benutzer {name} gelöscht");
        }
        format!(
            "Benutzer {name} {} ({}{})",
            if exists { "geändert" } else { "angelegt" },
            if input.text("role") == "admin" { "Admin" } else { "Benutzer" },
            if input.text("password").is_empty() { "" } else { ", neues Passwort" },
        )
    });
    let result = save_user(&state, &user, &input).await;
    audit::record_result(&state, &user.name, "", &what, result)
}

/// Welche Konten ein Admin überhaupt ändern darf.
pub fn may_change(state: &AppState, user: &User, name: &str) -> Result<()> {
    if !valid_name(name) {
        return Err(Error::bad("Name: 2 bis 32 Zeichen, ohne Leerzeichen"));
    }
    if name == user.name {
        return Err(Error::bad("Das eigene Konto kann hier nicht geändert werden"));
    }
    // Sonst könnte jeder, den das Hauptkonto zum Admin macht, es herabstufen, aussperren oder löschen
    if state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM users WHERE name = ?1 AND main = 1)", [name], |r| r.get(0))? {
        return Err(Error::forbidden("Das Hauptkonto kann nur sein Besitzer ändern"));
    }
    Ok(())
}

pub fn steam_busy() -> Error { Error::conflict("Das Steam-Konto dieses Profils wird gerade benutzt. Bitte kurz warten") }

async fn save_user(state: &AppState, user: &User, input: &Input) -> Answer {
    user.require_admin()?;
    input.check()?;
    let (name, role, delete) = (input.text("name"), input.text("role"), input.flag("delete"));
    may_change(state, user, name)?;
    let hash = match input.get("password") {
        _ if delete => None,
        _ if !["admin", "user"].contains(&role) => return Err(Error::bad("Unbekannte Rolle")),
        None => None,
        Some(Value::String(p)) if p.is_empty() => None,
        Some(Value::String(p)) => Some(password::hash(p).await?),
        Some(_) => return Err(Error::bad("Ungültige Anfrage")),
    };

    // Wer gelöscht oder herabgestuft wird oder von anderen ein neues Passwort bekommt, verliert die Steam-Anmeldung.
    // Sonst käme ein anderer Admin so an das Konto. Belegt wird es, bevor sich am Benutzer etwas ändert.
    let account = steam::claim(state, name).ok_or_else(steam_busy)?;
    let mut c = state.db.lock();
    let tx = c.transaction()?;
    // Während der Hash berechnet wurde, kann der Aufrufer seine Rechte verloren haben. Weil er hier sicher Admin
    // ist und sich nicht selbst ändern kann, bleibt auch immer mindestens ein Admin übrig.
    if role_of(&tx, &user.name)?.as_deref() != Some("admin") {
        return Err(Error::forbidden("Dafür brauchst du Admin-Rechte"));
    }
    let old = role_of(&tx, name)?;
    let drop_account = delete || hash.is_some() || role != "admin" || old.is_none();
    if delete {
        tx.execute("DELETE FROM users WHERE name = ?1", [name])?; // Sitzungen und Zuweisungen hängen daran
    } else {
        match (&old, &hash) {
            (None, None) => return Err(Error::bad("Passwort: mindestens 8 Zeichen")),
            (None, Some(h)) => tx.execute("INSERT INTO users (name, role, hash) VALUES (?1, ?2, ?3)", params![name, role, h])?,
            (Some(_), _) => tx.execute("UPDATE users SET role = ?2, hash = coalesce(?3, hash) WHERE name = ?1", params![name, role, hash])?,
        };
        if hash.is_some() || old.as_deref() != Some(role) {
            tx.execute("DELETE FROM sessions WHERE user = ?1", [name])?;
        }
        if hash.is_some() { twofactor::forgive(&tx, name)?; }
        if hash.is_some() || role != "admin" {
            // Sonst käme ein anderer Admin über das neue Passwort an den Schlüssel
            tx.execute("DELETE FROM curseforge WHERE user = ?1", [name])?;
        }
        if role == "admin" {
            tx.execute("DELETE FROM access WHERE user = ?1", [name])?; // Admins dürfen ohnehin alle
        }
    }
    if delete || old.is_none() {
        // Ein späterer Benutzer gleichen Namens erbt nichts. Laden geht erst wieder, wenn ein Admin den Server übernimmt
        tx.execute("UPDATE servers SET spec = json_set(spec, '$.account', '-') WHERE json_extract(spec, '$.account') = ?1", [name])?;
    }
    if drop_account { steam::forget(&account)?; }
    tx.commit()?;
    Ok(Json(json!({})))
}
