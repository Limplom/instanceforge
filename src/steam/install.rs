//! Steam-Server laden, aktualisieren, starten und ihre Version anzeigen.
use super::{InUse, by_qr, home, image, plain, qr, steam_user};
use crate::{
    error::{Error, Result},
    files::ServerDir,
    games,
    model::ServerSpec,
    runtime::ContainerSpec,
    servers::{Live, container, dir, disk},
    state::AppState,
};
use std::sync::atomic::{AtomicBool, Ordering};

/// Laden mit Konto. Der Serverordner stammt von fremdem Code, der dort Fallen hinterlassen haben kann, während
/// SteamCMD zugleich die Anmeldung unter /account sieht. Deshalb vor und nach SteamCMD:
/// - Verweise weg, die aus /server führen könnten. SteamCMD folgt ihnen und überschriebe sonst Dateien in /account.
///   Bleiben dürfen nur relative mit `..` ausschließlich am Anfang und höchstens bis /server.
/// - Pipes und Sockets weg, an denen SteamCMD hängen bliebe.
/// - Steams eigene Buchführung (`steamapps`) nicht aus dem Serverordner übernehmen, sondern die Fassung vom letzten
///   Laden, die im Kontoordner liegt. `workshop` und `common` füllen manche Server selbst, die bleiben.
///
/// Es läuft nur ein Auftrag und kein Server im Ordner, also ändert ihn währenddessen niemand.
const BEFORE: &str = r#"
set -eo pipefail
server=$1 app=$2 validate=$3; shift 3
links() {
  find /server -type l -printf '%d %l\0%p\0' | while IFS= read -r -d '' x && IFS= read -r -d '' link; do
    depth=${x%% *} to=${x#* }
    while [[ $to == ../* ]]; do to=${to#../} depth=$((depth - 1)); done
    if [[ $depth -lt 1 || $to == /* || /$to/ == */../* ]]; then
      rm -- "$link"
      [[ $link == /server/.steam/sdk* ]] || printf '[Panel] Verweis nach außen entfernt: %q\n' "${link#/server/}"
    fi
  done
}
find /server ! -type f ! -type d ! -type l -delete
links
mkdir -p /server/steamapps /account/manifests
find /server/steamapps/ -mindepth 1 -maxdepth 1 ! -name workshop ! -name common -exec rm -rf {} +
manifest=/server/steamapps/appmanifest_$app.acf saved=/account/manifests/$server-$app.acf
"#;
const STEAMCMD: &str = r#"
if [ -n "$validate" ]; then rm -f "$saved"; elif [ -f "$saved" ]; then cp "$saved" "$manifest"; fi
steamcmd "$@"
links
if [ -f "$manifest" ]; then cp "$manifest" "$saved"; fi
"#;

/// Anfang eines Befehls mit Konto, dahinter folgen die Angaben für `load`.
fn guarded(spec: &ServerSpec, validate: bool, load: &str) -> Vec<String> {
    let app = spec.steam.appid.unwrap_or_default().to_string();
    ["bash", "-c", &[BEFORE, load].concat(), "bash", &spec.name, &app, if validate { "1" } else { "" }].map(String::from).to_vec()
}

/// Workshop-Einträge mit dem Konto laden, das zum Server gehört. Es sieht dieselben Schutzschritte wie beim Laden des Servers.
pub fn workshop_job(state: &AppState, spec: &ServerSpec, account: &InUse, app: u32, ids: &[String]) -> Result<ContainerSpec> {
    let user = steam_user(state, &account.who).ok_or_else(|| Error::bad(NO_LOGIN))?;
    let mut job = container(state, spec, image(), Vec::new());
    (job.ports, job.memory_bytes) = (Vec::new(), Some(2 << 30));
    job.account = Some(home(state, &account.who));
    if by_qr(state, &account.who) {
        job.command = guarded(spec, false, &[qr::FETCH, qr::WORKSHOP].concat());
        job.command.extend([app.to_string(), user]);
        job.command.extend(ids.iter().cloned());
        return Ok(job);
    }
    job.command = guarded(spec, false, STEAMCMD);
    job.command.extend(["+force_install_dir", "/server", "+login", &user].map(String::from));
    for id in ids { job.command.extend(["+workshop_download_item".into(), app.to_string(), id.clone()]); }
    job.command.push("+quit".into());
    Ok(job)
}
const NO_LOGIN: &str = "Für diesen Server ist kein Steam-Konto angemeldet. Bitte in den Einstellungen unter „Steam-Konto“ anmelden";

fn arguments(spec: &ServerSpec, user: &str, validate: bool) -> Result<Vec<String>> {
    let s = &spec.steam;
    let app = s.appid.ok_or_else(|| Error::bad("Server-App-ID fehlt"))?.to_string();
    let mut a = Vec::new();
    if games::of(spec).is_some_and(|g| g.windows_package) { a.extend(["+@sSteamCmdForcePlatformType", "windows"]); }
    a.extend(["+force_install_dir", "/server", "+login", user]);
    if let Some(m) = &s.mod_ { a.extend(["+app_set_config", "90", "mod", m]); }
    a.extend(["+app_update", &app]);
    if let Some(b) = &s.beta { a.extend(["-beta", b]); }
    if validate { a.push("validate"); }
    a.push("+quit");
    Ok(a.into_iter().map(String::from).collect())
}

/// Serverdateien laden (`validate`: auch vorhandene prüfen). Der Server ist belegt, `account` gehört zu ihm.
pub async fn install(state: &AppState, spec: &ServerSpec, live: &Live, account: Option<&InUse>, validate: bool) -> Result<()> {
    let _files = live.files.lock().await;
    let result = load(state, spec, live, account, validate).await;
    if result.as_ref().is_err_and(disk::is_no_room) { tidy(state, spec).await; }
    result
}

/// Halb Geladenes wegräumen, sonst bliebe der Platz belegt. Steam legt Neues zuerst hier ab, das Spiel selbst bleibt.
pub async fn tidy(state: &AppState, spec: &ServerSpec) {
    let Ok(dir) = dir(state, &spec.name) else { return };
    let work = move || for p in ["steamapps/downloading", "steamapps/temp", "steamapps/workshop/downloads", "steamapps/workshop/temp", ".DepotDownloader/staging"] {
        if let Err(e) = dir.remove(p) { tracing::debug!("{p}: {e}"); }
    };
    if let Err(e) = tokio::task::spawn_blocking(work).await { tracing::warn!("{}: {e}", spec.name); }
}

async fn load(state: &AppState, spec: &ServerSpec, live: &Live, account: Option<&InUse>, validate: bool) -> Result<()> {
    let mut job = container(state, spec, image(), Vec::new());
    (job.ports, job.memory_bytes) = (Vec::new(), Some(2 << 30));
    if spec.steam.account.as_deref() != account.map(|a| a.who.as_str()) { return Err(Error::conflict("Das Steam-Konto des Servers wurde gerade geändert")); }
    match account {
        None => {
            job.command = [vec!["steamcmd".into()], arguments(spec, "anonymous", validate)?].concat();
            job.env = vec![("HOME".into(), "/tmp/home".into())];
        }
        Some(a) => {
            let user = steam_user(state, &a.who).ok_or_else(|| Error::bad(NO_LOGIN))?;
            job.command = if by_qr(state, &a.who) { [guarded(spec, validate, &[qr::FETCH, qr::SERVER].concat()), qr::arguments(spec, &user, validate)?].concat() }
                else { [guarded(spec, validate, STEAMCMD), arguments(spec, &user, validate)?].concat() };
            job.account = Some(home(state, &a.who));
        }
    }
    let (with_qr, quiet) = (account.is_some_and(|a| by_qr(state, &a.who)), qr::Quiet::default());
    let [expired, unknown, denied, broken] = [const { AtomicBool::new(false) }; 4];
    let log = |line: String| {
        let line = plain(&line);
        let l = line.to_lowercase();
        if ["cached credentials not found", "cached credential not found", "cached credentials is invalid", "cached credential is invalid", "invalid cached credentials",
            "enter account password for", "access token was rejected"].iter().any(|x| l.contains(x)) {
            expired.store(true, Ordering::Relaxed);
        }
        if ["(no subscription)", "is not available from this account", "from 0 depots"].iter().any(|x| l.contains(x)) { denied.store(true, Ordering::Relaxed); }
        if l.contains("state is 0x6") { broken.store(true, Ordering::Relaxed); }
        if l.contains("(missing configuration)") { unknown.store(true, Ordering::Relaxed); }
        if with_qr && !quiet.shows(&line) { return; }
        if !line.trim().is_empty() { live.log(anonymous(&line)); }
    };
    let mut exit = disk::run_job(state, live, &job, &log).await?;
    // Beim ersten Mal kennt SteamCMD manche Apps noch nicht, gleich darauf schon
    if exit != 0 && unknown.load(Ordering::Relaxed) {
        live.log("[Panel] Steam kannte das Spiel noch nicht, zweiter Versuch ...");
        exit = disk::run_job(state, live, &job, &log).await?;
    }
    // 0x602 und Verwandte: Steam hat mitten im Laden aufgehört, der nächste Anlauf macht dort weiter
    if exit != 0 && broken.load(Ordering::Relaxed) {
        live.log("[Panel] Steam hat das Laden abgebrochen, zweiter Versuch ...");
        exit = disk::run_job(state, live, &job, &log).await?;
    }
    match exit {
        // Ohne Konto meldet Steam bei manchen Spielen (Terraria) Erfolg, ohne etwas zu laden
        0 if account.is_none() && empty(&dir(state, &spec.name)?, spec) => Err(Error::bad(NEEDS_ACCOUNT)),
        0 => Ok(()),
        _ if denied.load(Ordering::Relaxed) => Err(Error::bad(if account.is_some() { "Das angemeldete Steam-Konto besitzt dieses Spiel nicht" } else { NEEDS_ACCOUNT })),
        _ if account.is_some() && expired.load(Ordering::Relaxed) => Err(Error::bad("Die Anmeldung bei Steam ist abgelaufen. Bitte in den Einstellungen unter „Steam-Konto“ abmelden und neu anmelden")),
        127 if with_qr => Err(Error::bad(qr::NO_PROGRAM)),
        _ if with_qr => Err(Error::bad("DepotDownloader-Fehler, bitte erneut installieren")),
        _ => Err(Error::bad("SteamCMD-Fehler, bitte erneut installieren")),
    }
}

const NEEDS_ACCOUNT: &str = "Steam gibt dieses Spiel nur mit einem Konto heraus, das es besitzt. Bitte in den Einstellungen des Servers das eigene Steam-Konto auswählen";

/// Hat Steam nach seiner eigenen Buchführung gar keine Dateien geladen?
fn empty(dir: &ServerDir, spec: &ServerSpec) -> bool {
    let file = format!("steamapps/appmanifest_{}.acf", spec.steam.appid.unwrap_or_default());
    dir.read(&file, 1 << 20).is_ok_and(|t| String::from_utf8_lossy(&t).lines().any(|l| l.split_whitespace().eq(["\"SizeOnDisk\"", "\"0\""])))
}

/// Die Konsole sehen auch andere Benutzer: Kontoname und Steam-ID weglassen.
pub fn anonymous(line: &str) -> String {
    if line.starts_with("Logging '") { return "Logging in to Steam".into(); }
    if line.starts_with("Enter account password for") { return "Not logged in to Steam".into(); }
    const LOGIN: &str = "Logging in user '";
    let Some((before, rest)) = line.split_once(LOGIN) else { return line.to_owned() };
    let rest = rest.split_once('\'').map_or("", |(_, r)| r);
    let rest = rest.strip_prefix(" [U:").and_then(|r| r.split_once(']')).map_or(rest, |(_, r)| r);
    format!("{before}Logging in{rest}")
}

pub fn start_command(spec: &ServerSpec) -> Result<Vec<String>> {
    let cmd = spec.cmd.as_ref().ok_or_else(|| Error::bad("Startbefehl fehlt"))?;
    if spec.port == 0 && cmd.contains("{PORT}") { return Err(Error::bad("Bitte zuerst einen Port speichern")); }
    let game = games::of(spec);
    // Damit lädt der Server von ARK Mods selbst: Ohne eigenes SteamCMD stürzt er ab, und die Mods vom Panel wirft er weg
    let ark = game.is_some_and(|g| matches!(g.mods, Some(games::Mods::Workshop { layout: games::Layout::Ark, .. })));
    let cmd = if ark { games::set_flag(cmd, "-AutoManagedMods", false).unwrap_or_else(|_| cmd.clone()) } else { cmd.clone() };
    let prepare = game.and_then(|g| g.prepare.as_ref()).map_or(String::new(), |p| format!("{p}; "));
    // Das Startskript von Valve startet den Server sonst nach `quit` von selbst neu
    let once = if ["srcds_run", "hlds_run"].iter().any(|r| cmd.contains(r)) && !cmd.contains("-norestart") { " -norestart" } else { "" };
    let cmd = format!("{prepare}exec {}{once}", cmd.replace("{PORT}", &spec.port.to_string()));
    // Source-Server lesen ihre Konsole nur von einem Terminal, `script` stellt eines bereit
    let words: &[&str] = if game.is_some_and(|g| g.terminal) { &["env", "SHELL=/bin/bash", "script", "-qefc", &cmd, "/dev/null"] } else { &["bash", "-c", &cmd] };
    Ok(words.iter().map(|w| (*w).to_owned()).collect())
}

/// Spielversion aus einer Konsolenzeile, soweit bekannt: Valheim und Necesse.
pub fn live_version(line: &str) -> Option<&str> {
    let end = |s: &str, ok: fn(char) -> bool| s.find(|c| !ok(c)).unwrap_or(s.len());
    if line.contains("BepInEx") { return None; } // „BepInExPack Valheim version 5.4“ ist der Mod-Lader
    // „Terraria Server v1.4.6.2“, auf Deutsch „Terraria-Server v1.4.6.2“
    if let Some(v) = ["Terraria Server v", "Terraria-Server v"].iter().find_map(|t| line.split_once(t)) {
        let v = v.1.split_whitespace().next()?;
        return v.bytes().all(|b| b.is_ascii_digit() || b == b'.').then_some(v);
    }
    if let Some((_, v)) = line.split_once("Valheim version") {
        let v = v.strip_prefix(':').unwrap_or(v).trim_start_matches(' ');
        let v = if v.as_bytes().first().is_some_and(u8::is_ascii_lowercase) && v.as_bytes().get(1) == Some(&b'-') { &v[2..] } else { v };
        let v = &v[..end(v, |c| c.is_ascii_alphanumeric() || c == '_' || c == '.')];
        return v.starts_with(|c: char| c.is_ascii_digit()).then_some(v);
    }
    let rest = line.split_once("using port ")?.1;
    let v = rest[end(rest, |c| c.is_ascii_digit())..].strip_prefix(' ')?.rsplit_once("game version ")?.1;
    let v = v[..end(v, |c| c.is_ascii_digit() || c == '.')].trim_end_matches('.');
    (v.contains('.') && v.starts_with(|c: char| c.is_ascii_digit())).then_some(v)
}

/// Kurzer Text für die Oberfläche: was installiert ist bzw. gerade läuft.
pub fn version_text(dir: &ServerDir, spec: &ServerSpec, live: Option<&str>) -> String {
    let file = format!("steamapps/appmanifest_{}.acf", spec.steam.appid.unwrap_or_default());
    let acf = dir.read(&file, 1 << 20).unwrap_or_default();
    let acf = String::from_utf8_lossy(&acf);
    let number = |key: &str| {
        let value = acf.lines().find_map(|l| l.trim().strip_prefix(&format!("\"{key}\""))?.trim().strip_prefix('"')?.strip_suffix('"'));
        value.and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0)
    };
    let build = number("buildid");
    // DepotDownloader nennt keine Build-Nummer
    let loaded = dir.read(&format!("steamapps/geladen_{}", spec.steam.appid.unwrap_or_default()), 1 << 10).ok()
        .and_then(|t| String::from_utf8_lossy(&t).split('"').nth(3)?.parse::<u32>().ok()).filter(|_| build.is_none());
    if live.is_none() && build.is_none() && loaded.is_none() { return "Noch nicht installiert".into(); }
    let mut parts = Vec::new();
    if let Some(v) = live { parts.push(format!("Version {v}")); }
    if let Some(b) = build { parts.push(format!("Build {b}{}", number("LastUpdated").map_or(String::new(), |t| format!(" (geladen am {})", date(t))))); }
    if let Some(t) = loaded { parts.push(format!("Geladen am {}", date(t))); }
    if let Some(b) = &spec.steam.beta { parts.push(format!("Zweig {b}")); }
    parts.join(" · ")
}

/// Tag in UTC als `TT.MM.JJJJ`.
fn date(unix: u32) -> String {
    let (mut day, mut year) = (unix / 86400, 1970);
    let leap = |y: u32| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    while day >= 365 + u32::from(leap(year)) { day -= 365 + u32::from(leap(year)); year += 1; }
    let mut month = 0;
    for days in [31, 28 + u32::from(leap(year)), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        month += 1;
        if day < days { break; }
        day -= days;
    }
    format!("{:02}.{month:02}.{year}", day + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::TestDir, steam::tests::spec};

    #[test]
    fn versions() {
        for (line, want) in [
            ("01/02/2026 12:00:00: Valheim version: l-0.219.14 (network version 27)", Some("0.219.14")),
            ("Terraria Server v1.4.6.2", Some("1.4.6.2")), (": : Terraria-Server v1.4.6.2", Some("1.4.6.2")), ("Terraria Server v<b>", None),
            ("Valheim version:0.1", Some("0.1")), ("Valheim version unbekannt", None), ("[Info :BepInEx] User is running BepInExPack Valheim version 5.4.2360", None),
            ("Started server using port 14159 with 10 slots on world \"W\", game version 1.0.1.", Some("1.0.1")),
            ("using port 1 x game version 7", None), ("using port 1", None), ("Hallo", None),
        ] { assert_eq!(live_version(line), want, "{line}"); }
        for (t, want) in [(0, "01.01.1970"), (951_782_400, "29.02.2000"), (1_798_148_646, "24.12.2026"), (1_798_761_599, "31.12.2026"), (1_798_761_600, "01.01.2027")] { assert_eq!(date(t), want); }

        let t = TestDir::new();
        let mut s = spec();
        s.steam.appid = Some(5);
        assert_eq!(version_text(&t.dir(), &s, None), "Noch nicht installiert");
        assert_eq!(version_text(&t.dir(), &s, Some("1.2")), "Version 1.2");
        t.dir().create_dir("steamapps").unwrap();
        t.dir().write("steamapps/appmanifest_5.acf", b"\"AppState\"\n{\n\t\"LastUpdated\"\t\t\"1798148646\"\n\t\"buildid\"\t\t\"274\"\n}").unwrap();
        s.steam.beta = Some("unity".into());
        assert_eq!(version_text(&t.dir(), &s, Some("1.2")), "Version 1.2 · Build 274 (geladen am 24.12.2026) · Zweig unity");
        t.dir().write("steamapps/appmanifest_5.acf", b"\"buildid\"\t\t\"<b>\"").unwrap();
        assert_eq!(version_text(&t.dir(), &s, None), "Noch nicht installiert");
        t.dir().write("steamapps/geladen_5", b"\"LastUpdated\" \"1798148646\"\n").unwrap();
        assert_eq!(version_text(&t.dir(), &s, None), "Geladen am 24.12.2026 · Zweig unity");
    }

    #[test]
    fn commands() {
        let mut s = spec();
        assert!(arguments(&s, "anonymous", true).is_err() && start_command(&s).is_err());
        (s.steam.appid, s.steam.mod_, s.steam.beta) = (Some(90), Some("cstrike".into()), Some("b1".into()));
        assert_eq!(arguments(&s, "anonymous", true).unwrap().join(" "), "+force_install_dir /server +login anonymous +app_set_config 90 mod cstrike +app_update 90 -beta b1 validate +quit");
        (s.steam.mod_, s.steam.beta) = (None, None);
        assert_eq!(arguments(&s, "kim", false).unwrap().join(" "), "+force_install_dir /server +login kim +app_update 90 +quit");
        s.game = "ac".into();
        assert_eq!(arguments(&s, "kim", false).unwrap().join(" "), "+@sSteamCmdForcePlatformType windows +force_install_dir /server +login kim +app_update 90 +quit");
        s.game = "x".into();
        s.cmd = Some("./srv -p {PORT} -q {PORT}".into());
        assert_eq!(start_command(&s).unwrap(), ["bash", "-c", "exec ./srv -p 25565 -q 25565"]);
        s.game = "gmod".into();
        assert_eq!(start_command(&s).unwrap(), ["env", "SHELL=/bin/bash", "script", "-qefc", "exec ./srv -p 25565 -q 25565", "/dev/null"]);
        s.cmd = Some("./srcds_run -game garrysmod".into());
        assert_eq!(start_command(&s).unwrap()[4], "exec ./srcds_run -game garrysmod -norestart");
        s.cmd = Some("./srv -p {PORT}".into());
        s.game = "ins".into();
        assert!(start_command(&s).unwrap()[4].starts_with("sed -i 's/\\r$//' srcds_run; exec ./srv"));
        s.game = "ark".into();
        s.cmd = Some("./srv Karte -Port={PORT} -AutoManagedMods -Crossplay".into());
        assert!(start_command(&s).unwrap()[2].ends_with("; exec ./srv Karte -Port=25565 -Crossplay"));
        s.cmd = Some("./srv -p {PORT}".into());
        s.game = "steam".into();
        s.port = 0;
        assert!(start_command(&s).is_err());
        s.cmd = Some("./srv".into());
        assert!(start_command(&s).is_ok());
        assert_eq!(anonymous("Logging in user 'kim' [U:1:123] to Steam Public...OK"), "Logging in to Steam Public...OK");
        assert_eq!(anonymous("Logging in user 'kim"), "Logging in");
    }
}
