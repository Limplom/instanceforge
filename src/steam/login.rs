//! Anmeldung bei Steam: SteamCMD läuft in einem Terminal, das Panel beantwortet dessen Fragen. So steht das
//! Passwort in keiner Befehlszeile, darf alle Sonderzeichen enthalten, und nach dem Code wird erst gefragt, wenn
//! Steam ihn will.
use super::{Command, InUse, LOG_LINES, Step, account_job, home, job_name, plain, private_dir, qr, save_user, wipe};
use crate::servers::public;
use std::time::Duration;
use tokio::{sync::mpsc, time::{Instant, sleep_until}};

const WRONG_PASSWORD: &str = "Accountname oder Passwort ist falsch.";
/// So lange hat der Benutzer Zeit für einen Code.
const FOR_CODE: Duration = Duration::from_secs(300);
/// So lange darf Steam brauchen, auch für die Bestätigung in der App.
const FOR_STEAM: Duration = Duration::from_secs(180);

fn explain(reason: &str) -> String {
    match reason {
        "Invalid Password" => WRONG_PASSWORD,
        "Rate Limit Exceeded" => "Zu viele Versuche. Steam sperrt die Anmeldung für eine Weile, bitte später noch einmal probieren.",
        "Two-factor code mismatch" => "Der Code war falsch oder abgelaufen.",
        "Invalid Login Auth Code" => "Der Code war falsch.",
        "Expired Login Auth Code" => "Der Code ist abgelaufen.",
        "No Connection" => "Steam ist gerade nicht erreichbar.",
        "Timeout" => "Steam hat nicht rechtzeitig geantwortet.",
        other => return format!("Steam meldet: {other}"),
    }.into()
}

/// Grund aus `ERROR (…)` oder `FAILED (…)`.
fn failure(line: &str) -> Option<&str> {
    ["ERROR", "FAILED"].iter().find_map(|word| {
        let rest = line.split_once(word)?.1;
        rest.strip_prefix(" (").or_else(|| rest.strip_prefix('('))?.split_once(')').map(|(reason, _)| reason).filter(|r| !r.is_empty())
    })
}

/// Ohne Name und Passwort: mit QR-Code.
pub async fn run(account: InUse, credentials: Option<(String, String)>, commands: mpsc::Receiver<Command>) {
    let (state, who) = (account.state.clone(), account.who.clone());
    let by_qr = credentials.is_none();
    // Reste einer Anmeldung, die ein Neustart des Panels unterbrochen hat
    let ready = wipe(&state, &who).and_then(|()| private_dir(&home(&state, &who))).map_err(|e| public(&e.into()));
    let mut result = match (ready, credentials) {
        (Err(e), _) => Err(e),
        (_, Some((user, password))) => talk(&account, &user, &password, commands).await.map(|()| user),
        (_, None) => qr::login(&account, commands).await,
    };
    // Nach einem Abbruch läuft der Container noch einen Moment. Erst wenn er weg ist, schreibt niemand mehr in den Ordner.
    if let Err(e) = state.runtime.remove(&job_name(&who)).await { tracing::warn!("Anmeldung bei Steam nicht aufgeräumt: {e}"); }
    if let Ok(user) = &result && let Err(e) = save_user(&state, &who, user, by_qr) { result = Err(public(&e.into())); }
    if result.is_err() && let Err(e) = wipe(&state, &who) { tracing::error!("Reste der Steam-Anmeldung nicht gelöscht: {e}"); }
    account.change(|p| {
        p.commands = None;
        p.qr.clear();
        p.step = Some(if result.is_ok() { Step::Ok } else { Step::Error });
        p.error = result.err().unwrap_or_default();
        p.log.push_back(format!("[Panel] {}", if p.error.is_empty() { "Anmeldung erfolgreich." } else { &p.error }));
    });
}

async fn talk(account: &InUse, user: &str, password: &str, mut commands: mpsc::Receiver<Command>) -> Result<(), String> {
    let state = &account.state;
    // Ohne Echo, sonst käme das Passwort mit der Ausgabe zurück
    let command = ["sh", "-c", "stty -echo && exec steamcmd \"$@\"", "sh", "+login", user, "+quit"].map(String::from).to_vec();
    let spec = account_job(account, command);
    let ((input, stdin), (stdout, mut output)) = (mpsc::channel(8), mpsc::channel(64));
    let job = state.runtime.talk(&spec, stdin, stdout);
    tokio::pin!(job);
    let (mut rest, mut sent, mut asked, mut error) = (Vec::new(), false, false, None);
    let mut end = Instant::now() + FOR_CODE;
    let say = |text: &str| input.try_send(format!("{text}\n")).map_err(|_| "SteamCMD nimmt keine Eingaben an.".to_owned());
    let mut exit = None;
    loop {
        let chunk: Vec<u8> = if exit.is_some() {
            // Fertig, aber die letzte Ausgabe kann noch ungelesen sein
            match output.recv().await { Some(chunk) => chunk, None => break }
        } else { tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Code(code)) => { say(&code)?; end = Instant::now() + FOR_STEAM; continue }
                Some(Command::Cancel) | None => return Err("Anmeldung abgebrochen.".into()),
            },
            Some(chunk) = output.recv() => chunk,
            code = &mut job => { exit = Some(code.map_err(|e| public(&e))?); continue }
            () = sleep_until(end) => return Err("Zeit abgelaufen, bitte noch einmal anmelden.".into()),
        } };
        rest.extend(chunk);
        if rest.len() > 64 * 1024 { return Err("SteamCMD antwortet unverständlich.".into()); }
        let text = |raw: &[u8]| plain(&String::from_utf8_lossy(raw));
        while let Some(n) = rest.iter().position(|b| *b == b'\n') {
            let line = text(&rest.drain(..=n).collect::<Vec<_>>());
            if line.trim().is_empty() { continue; }
            if let Some(reason) = failure(&line) { error = Some(explain(reason)); }
            let confirm = line.contains("confirm the login in the Steam Mobile app");
            if confirm { end = Instant::now() + FOR_STEAM; }
            account.change(|p| {
                if confirm && p.step == Some(Step::Busy) { p.step = Some(Step::Confirm); }
                if p.log.len() == LOG_LINES { p.log.pop_front(); }
                // Erst ersetzen, dann kürzen: Das Passwort kann mit Leerzeichen beginnen oder enden
                p.log.push_back(line.replace(password, "***").trim().to_owned());
            });
        }
        // Fragen enden ohne Zeilenumbruch
        let ask = text(&rest).trim().to_lowercase();
        if ask.ends_with("password:") {
            if sent { return Err(error.unwrap_or_else(|| WRONG_PASSWORD.into())); }
            say(password)?;
            sent = true;
        } else if ask.ends_with("two-factor code:") || ask.ends_with("steam guard code:") {
            let source = if ask.contains("two-factor") { "app" } else { "mail" };
            account.change(|p| (p.step, p.source, p.again) = (Some(Step::Code), Some(source), asked));
            (asked, error, end) = (true, None, Instant::now() + FOR_CODE);
        } else { continue; }
        rest.clear();
    }
    match error {
        None if exit == Some(0) => Ok(()),
        error => Err(error.unwrap_or_else(|| "Anmeldung fehlgeschlagen. Einzelheiten stehen im Protokoll.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_steamcmd() {
        assert_eq!(failure("Logging in user 'x' [U:1:0] to Steam Public...ERROR (Invalid Password)"), Some("Invalid Password"));
        assert_eq!(failure("FAILED(Timeout)"), Some("Timeout"));
        assert_eq!((failure("ERROR! Failed"), failure("OK")), (None, None));
        assert_eq!(explain("Quatsch"), "Steam meldet: Quatsch");
        assert_eq!(plain("\x1b[0m\x1b[1;31mpassword: \x1b[0m"), "password: ");
        assert_eq!(plain("a\x1b[Kb \x1b["), "aKb ");
    }
}
