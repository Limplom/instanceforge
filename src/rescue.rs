//! Passwort-Rettung am Rechner: `instanceforge reset-password`. Arbeitet direkt an der Datenbank, übers Netz gibt es keinen Weg
//! hierher. Nach der Installation ruft `befehl.sh` das auf, mit den Rechten des Panels und nie als root.
use crate::{audit, auth, config, db::Db, error::Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use std::{os::unix::fs::MetadataExt, path::Path, process::ExitCode};

/// Deutsch oder Englisch, wie im Installer.
struct Say { german: bool }
impl Say {
    fn from_env() -> Self {
        let lang = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        Self { german: lang.is_some_and(|l| l.starts_with("de")) }
    }
    fn pick<'a>(&self, de: &'a str, en: &'a str) -> &'a str { if self.german { de } else { en } }

    fn usage(&self) -> &'static str {
        self.pick("Aufruf: sudo instanceforge reset-password [NAME] [--remove-2fa]
  Setzt ein neues, zufälliges Passwort und meldet das Konto überall ab. Ohne NAME: das Hauptkonto.
  --remove-2fa   auch die Zwei-Faktor-Anmeldung ausschalten, zum Beispiel wenn das Handy weg ist",
            "Usage: sudo instanceforge reset-password [NAME] [--remove-2fa]
  Sets a new random password and signs the account out everywhere. Without NAME: the main account.
  --remove-2fa   also turn off two-factor sign-in, for example if the phone is lost")
    }
}

#[derive(Debug, PartialEq)]
struct Wanted { name: Option<String>, remove: bool }

/// `None`: Hilfe zeigen.
fn parse(args: &[String]) -> std::result::Result<Option<Wanted>, ()> {
    if args.iter().any(|a| a == "-h" || a == "--help") { return Ok(None); }
    let Some(("reset-password", rest)) = args.split_first().map(|(a, r)| (a.as_str(), r)) else { return Err(()) };
    let mut wanted = Wanted { name: None, remove: false };
    for arg in rest {
        if arg == "--remove-2fa" { wanted.remove = true; }
        else if arg.starts_with('-') || arg.is_empty() || wanted.name.is_some() { return Err(()); }
        else { wanted.name = Some(arg.clone()); }
    }
    Ok(Some(wanted))
}

/// `None`: ohne Argumente gestartet, also als Panel.
pub async fn run() -> Option<ExitCode> {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if args.is_empty() { return None; }
    let say = Say::from_env();
    let wanted = match parse(&args) {
        Ok(Some(wanted)) => wanted,
        Ok(None) => { println!("{}", say.usage()); return Some(ExitCode::SUCCESS); }
        Err(()) => { eprintln!("{}", say.usage()); return Some(ExitCode::from(2)); }
    };
    Some(match reset(&config::data_dir(), wanted, &say).await {
        Ok(text) => { println!("{text}"); ExitCode::SUCCESS }
        Err(text) => { eprintln!("{text}"); ExitCode::FAILURE }
    })
}

/// Text für den Benutzer, im Guten wie im Schlechten.
async fn reset(data: &Path, wanted: Wanted, say: &Say) -> std::result::Result<String, String> {
    // Root folgte sonst Verweisen, die ein übernommenes Panel in seinem Ordner anlegt, und hinterließe dort Dateien von root
    if rustix::process::geteuid().is_root() && std::fs::metadata(data).is_ok_and(|m| m.uid() != 0) {
        return Err(say.pick("Bitte so aufrufen: sudo instanceforge reset-password", "Please run it like this: sudo instanceforge reset-password").into());
    }
    let failed = |e: String| format!("{} {}: {e}", say.pick("Die Datenbank ließ sich nicht ändern, das alte Passwort gilt weiter.", "The database could not be changed, the old password still applies."), data.join("panel.db").display());
    let db = Db::open_existing(&data.join("panel.db")).map_err(|e| failed(e.to_string()))?;
    let Some(name) = find(&db.lock(), wanted.name.as_deref()).map_err(|e| failed(e.to_string()))? else {
        let list = accounts(&db.lock(), say).map_err(|e| failed(e.to_string()))?;
        let missing = match &wanted.name {
            Some(n) if say.german => format!("Das Konto {n} gibt es nicht."),
            Some(n) => format!("There is no account {n}."),
            None => say.pick("Es gibt kein Hauptkonto. Bitte einen Namen angeben.", "There is no main account. Please give a name.").into(),
        };
        return Err(format!("{missing}\n\n{}\n{list}", say.pick("Vorhandene Konten:", "Existing accounts:")));
    };
    let password = auth::random_password();
    let hash = auth::hash(&password).await.map_err(|e| failed(e.to_string()))?;
    let still_on = save(&db, &name, &hash, wanted.remove).map_err(|e| failed(e.to_string()))?;
    let mut text = format!("\n  {}      {name}\n  {}  {password}\n\n{}", "Name:", say.pick("Passwort:", "Password:"),
        say.pick("Das Passwort wird nur jetzt angezeigt. Ändern kannst du es unter „Mein Konto“. Alle Geräte sind abgemeldet.", "The password is shown only now. You can change it under “My account”. All devices are signed out."));
    if still_on {
        text += "\n";
        text += say.pick("Die Zwei-Faktor-Anmeldung ist weiter an, du brauchst also auch einen Code oder Notfallcode. Fehlt dir beides: noch einmal mit --remove-2fa aufrufen.",
            "Two-factor sign-in is still on, so you also need a code or recovery code. If you have neither: run this again with --remove-2fa.");
    }
    text += "\n";
    text += say.pick("Meldet das Panel zu viele falsche Anmeldungen: 15 Minuten warten.", "If the panel reports too many wrong sign-ins: wait 15 minutes.");
    Ok(text)
}

fn find(c: &Connection, name: Option<&str>) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT name FROM users WHERE CASE WHEN ?1 IS NULL THEN main = 1 ELSE name = ?1 END", [name], |r| r.get(0)).optional()
}

fn accounts(c: &Connection, say: &Say) -> rusqlite::Result<String> {
    let lines = c.prepare("SELECT name, role = 'admin', main FROM users ORDER BY main DESC, name")?.query_map([], |r| {
        let kind = if r.get(2)? { say.pick("Hauptkonto", "main account") } else if r.get(1)? { "Admin" } else { say.pick("Benutzer", "user") };
        Ok(format!("  {} ({kind})", r.get::<_, String>(0)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(lines.join("\n"))
}

/// Alles oder nichts. Rückgabe: Ist die Zwei-Faktor-Anmeldung noch an?
fn save(db: &Db, name: &str, hash: &str, remove: bool) -> Result<bool> {
    let mut c = db.lock();
    let tx = c.transaction_with_behavior(Immediate)?;
    if tx.execute("UPDATE users SET hash = ?2 WHERE name = ?1", params![name, hash])? != 1 { return Err(rusqlite::Error::QueryReturnedNoRows.into()); }
    tx.execute("DELETE FROM sessions WHERE user = ?1", [name])?;
    let removed = remove && auth::twofactor::turn_off(&tx, name)?;
    auth::twofactor::forgive(&tx, name)?;
    audit::record_in(&tx, audit::PANEL, "", &if removed { format!("Passwort von {name} am Rechner zurückgesetzt und Zwei-Faktor-Anmeldung ausgeschaltet") } else { format!("Passwort von {name} am Rechner zurückgesetzt") })?;
    let on = auth::twofactor::is_on(&tx, name)?;
    tx.commit()?;
    Ok(on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::{PASSWORD, Panel}, model::Role};
    use axum::http::StatusCode;

    const DE: Say = Say { german: true };
    async fn go(p: &Panel, name: Option<&str>, remove: bool) -> std::result::Result<String, String> { reset(&p.state.config.data, Wanted { name: name.map(Into::into), remove }, &DE).await }
    fn password(text: &str) -> &str { text.split("Passwort:").nth(1).unwrap().split_whitespace().next().unwrap() }

    #[test]
    fn arguments() {
        let parse = |a: &str| super::parse(&a.split_whitespace().map(String::from).collect::<Vec<_>>());
        let want = |name: Option<&str>, remove| Ok(Some(Wanted { name: name.map(Into::into), remove }));
        assert_eq!(parse("reset-password"), want(None, false));
        assert_eq!(parse("reset-password kim --remove-2fa"), want(Some("kim"), true));
        assert_eq!(parse("reset-password --remove-2fa"), want(None, true));
        for help in ["--help", "-h", "reset-password --help", "reset-password kim -h"] { assert_eq!(parse(help), Ok(None), "{help}"); }
        for bad in ["kim", "reset", "reset-password a b", "reset-password --remove", "--remove-2fa"] { assert_eq!(parse(bad), Err(()), "{bad}"); }
    }

    /// Das Panel läuft dabei weiter, mit eigener offener Verbindung.
    #[tokio::test]
    async fn resets_while_the_panel_runs() {
        let p = Panel::new();
        p.user("chef", Role::Admin);
        p.user("kim", Role::User);
        p.state.db.lock().execute_batch("UPDATE users SET main = 1 WHERE name = 'chef'; INSERT INTO twofactor (user, secret, step, failed, locked) SELECT name, zeroblob(20), 0, 9, 9e9 FROM users; INSERT INTO recovery VALUES ('chef', 'x'), ('kim', 'x');").unwrap();
        let (chef, kim) = (p.session("chef"), p.session("kim"));

        let text = go(&p, None, false).await.unwrap();
        assert!(text.contains("chef") && text.contains("--remove-2fa"), "{text}");
        assert_eq!((p.get("/api/me", &chef).await.0, p.get("/api/me", &kim).await.0), (StatusCode::UNAUTHORIZED, StatusCode::OK), "nur dieses Konto");
        assert_eq!(p.login("chef", PASSWORD).await.0, StatusCode::UNAUTHORIZED);
        let new = password(&text);
        assert_eq!((new.len(), p.login("chef", new).await), (16, (StatusCode::OK, String::new())), "Passwort stimmt, ein Code fehlt noch");

        let text = go(&p, Some("kim"), true).await.unwrap();
        assert!(!text.contains("--remove-2fa"), "{text}");
        assert!(p.login("kim", password(&text)).await.1.contains("instanceforge_session="), "ohne Code");
        let rows = |table: &str| p.state.db.lock().query_row(&format!("SELECT count(*), max(user) FROM {table}"), [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((rows("twofactor"), rows("recovery")), ((1, "chef".to_owned()), (1, "chef".to_owned())));

        let log = p.audit();
        let ours: Vec<_> = log.iter().filter(|x| x.0 == audit::PANEL).map(|x| x.1.as_str()).collect();
        assert_eq!(ours, ["Passwort von chef am Rechner zurückgesetzt", "Passwort von kim am Rechner zurückgesetzt und Zwei-Faktor-Anmeldung ausgeschaltet"]);
        assert!(!format!("{log:?}").contains(new) && !format!("{log:?}").contains(password(&text)));
    }

    #[tokio::test]
    async fn names_the_accounts_and_creates_nothing() {
        let p = Panel::new();
        p.user("eva", Role::Admin);
        p.user("kim", Role::User);
        for (name, start) in [(Some("Kim"), "Das Konto Kim gibt es nicht."), (None, "Es gibt kein Hauptkonto.")] {
            let text = go(&p, name, false).await.unwrap_err();
            assert!(text.starts_with(start) && text.ends_with("Vorhandene Konten:\n  eva (Admin)\n  kim (Benutzer)"), "{text}");
        }
        assert_eq!(p.audit().len(), 0);
        let empty = crate::files::TestDir::new();
        assert!(reset(&empty.root(), Wanted { name: None, remove: false }, &DE).await.is_err());
        assert_eq!(std::fs::read_dir(empty.root()).unwrap().count(), 0, "legt keine Datenbank an");
    }
}
