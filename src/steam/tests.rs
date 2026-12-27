//! Konten und Steam-Server, erst mit einer nachgebauten Laufzeit, dann in echten Containern mit nachgebautem
//! SteamCMD (`test-image`). Eine echte Anmeldung bei Steam gibt es hier nie.
use crate::{
    auth::testing::{PASSWORD, Panel},
    error::Result,
    model::{Role, ServerSpec},
    runtime::{ContainerSpec, docker::Docker},
};
use axum::http::StatusCode;
use futures_util::FutureExt;
use serde_json::{Value, json};
use sha2::Digest;
use std::{os::unix::fs::{PermissionsExt, symlink}, path::{Path, PathBuf}, process::Command, sync::Arc, time::Duration};
use tokio::sync::mpsc;

pub fn spec() -> ServerSpec {
    serde_json::from_value(json!({"name": "s", "type": "steam", "game": "x", "port": 25565, "ram": null, "cores": null})).unwrap()
}

pub const IMAGE: &str = "gptest-steam-konto:latest";

/// SteamCMD der nachgebauten Laufzeit: Accountname `app` braucht den Code AB2CD, alle anderen nur das Passwort „x“.
pub async fn fake_talk(spec: &ContainerSpec, mut input: mpsc::Receiver<String>, output: mpsc::Sender<Vec<u8>>) -> Result<i64> {
    let say = async |text: &str| { let _ = output.send(text.as_bytes().to_vec()).await; };
    say("Cached credentials not found.\n\npass").await;
    say("word: \x1b[0m").await;
    if input.recv().await.as_deref() != Some("x\n") { say("ERROR (Invalid Password)\n").await; return Ok(5); }
    if spec.command.iter().any(|a| a == "app") {
        say("\nTwo-factor code:").await;
        while input.recv().await.as_deref() != Some("AB2CD\n") { say("FAILED (Two-factor code mismatch)\nTwo-factor code:").await; }
    }
    std::fs::write(spec.account.as_ref().unwrap().join("token"), "geheim").unwrap();
    say("OK").await;
    Ok(0)
}

/// Laden dauert einen Moment; App 13 schlägt fehl, App 14 ist beim ersten Mal unbekannt,
/// App 15 meldet Erfolg ohne Dateien, App 16 gehört dem Konto nicht.
pub async fn fake_run(spec: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64> {
    let command = spec.command.join(" ");
    if command.contains("+logout") { return Ok(0); }
    assert_eq!(spec.account.is_some(), !command.contains("+login anonymous"));
    tokio::time::sleep(Duration::from_millis(150)).await;
    if command.contains("+workshop_download_item") { return crate::addons::testing::download(spec, line); }
    line("Logging in user 'kim' [U:1:1] to Steam Public...OK".into());
    line(if command.contains("validate") { "geprüft" } else { "aktualisiert" }.into());
    if command.contains("+app_update 13 ") { return Ok(8); }
    if command.contains("+app_update 16 ") { line("ERROR! Failed to install app '16' (No subscription)".into()); return Ok(8); }
    let known = spec.files.join("steamapps").is_dir();
    std::fs::create_dir_all(spec.files.join("steamapps"))?;
    if command.contains("+app_update 14 ") && !known { line("ERROR! Failed to install app '14' (Missing configuration)".into()); return Ok(8); }
    if command.contains("+app_update 15 ") { std::fs::write(spec.files.join("steamapps/appmanifest_15.acf"), "\t\"SizeOnDisk\"\t\t\"0\"\n")?; }
    std::fs::write(spec.files.join("steamapps/appmanifest_5.acf"), "\"buildid\"\t\t\"42\"\n")?;
    Ok(0)
}

struct Test { p: Panel, chef: String, zwei: String }
impl Test {
    fn new(p: Panel) -> Self {
        for name in ["chef", "zwei"] { p.user(name, Role::Admin); }
        Self { chef: p.session("chef"), zwei: p.session("zwei"), p }
    }
    async fn post(&self, path: &str, body: Value) -> StatusCode { self.p.post(path, &self.chef, body).await.0 }
    async fn login(&self, user: &str, password: &str) -> StatusCode { self.post("/api/steam", json!({"user": user, "password": password})).await }
    async fn status(&self) -> Value { self.p.get("/api/steam", &self.chef).await.1 }
    async fn step(&self, want: &str) -> Value {
        for _ in 0..600 { let s = self.status().await; if s["step"] == want { return s; } tokio::time::sleep(Duration::from_millis(25)).await; }
        panic!("{want} nicht erreicht: {}", self.status().await);
    }
    async fn done(&self, user: &str, password: &str) -> Value {
        assert_eq!(self.login(user, password).await, StatusCode::OK);
        for _ in 0..600 { let s = self.status().await; if s["step"] == "ok" || s["step"] == "error" { return s; } tokio::time::sleep(Duration::from_millis(25)).await; }
        panic!("Anmeldung hängt: {}", self.status().await);
    }
    async fn create(&self, name: &str, appid: u32, account: bool) -> (StatusCode, Value) {
        self.p.post("/api/servers", &self.chef, json!({"name": name, "type": "steam", "game": "nec", "appid": appid, "cmd": "echo Port {PORT}; sleep 60", "port": "25831", "ram": "", "mem": "1", "account": account})).await
    }
    async fn server(&self, name: &str, cookie: &str) -> Value {
        self.p.get("/api/servers", cookie).await.1.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap().clone()
    }
    async fn wait(&self, name: &str, want: &str) -> String {
        for _ in 0..600 {
            let s = self.p.get(&format!("/api/servers/{name}/log"), &self.chef).await.1;
            if s["state"] == want { return s["log"].as_str().unwrap().into(); }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{want} nicht erreicht: {}", self.p.get(&format!("/api/servers/{name}/log"), &self.chef).await.1);
    }
    fn profile(&self, who: &str) -> PathBuf { self.p.state.config.data.join("accounts").join(format!("profil-{who}")) }
}

#[tokio::test]
async fn login_and_rights() {
    let t = Test::new(Panel::new());
    t.p.user("lena", Role::User);
    let lena = t.p.session("lena");
    assert_eq!(t.p.get("/api/steam", &lena).await.0, StatusCode::FORBIDDEN);
    for path in ["", "/code", "/cancel", "/logout"] {
        assert_eq!(t.p.post(&format!("/api/steam{path}"), &lena, json!({"user": "app", "password": "x", "code": "AB2CD"})).await.0, StatusCode::FORBIDDEN);
        assert_eq!(t.p.post(&format!("/api/steam{path}"), "", json!({})).await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(t.p.audit().iter().filter(|a| a.0 == "lena" && a.2 == "Dafür brauchst du Admin-Rechte").count(), 4);
    assert_eq!(t.status().await["step"], Value::Null);
    for (user, password) in [("a b", "x"), ("+quit", "x"), ("ä1", "x"), ("a", "x"), ("app", ""), ("app", "a\nb"), ("app", &"x".repeat(257))] {
        assert_eq!(t.login(user, password).await, StatusCode::BAD_REQUEST, "{user} {password}");
    }
    assert_eq!(t.post("/api/steam", json!([1])).await, StatusCode::BAD_REQUEST);

    assert!(t.done("app", "geheim-falsch").await["error"].as_str().unwrap().starts_with("Accountname oder"));
    assert_eq!(t.post("/api/steam/code", json!({"code": "AB2CD"})).await, StatusCode::CONFLICT);
    assert_eq!(t.login("app", "x").await, StatusCode::OK);
    let s = t.step("code").await;
    assert_eq!((s["source"].as_str(), s["again"].as_bool(), s["user"].as_str()), (Some("app"), Some(false), None));
    assert_eq!(t.login("app", "x").await, StatusCode::CONFLICT);
    // Solange jemand das Konto benutzt, lässt sich das Profil nicht ändern
    assert_eq!(t.p.post("/api/users", &t.zwei, json!({"name": "chef", "delete": true})).await.0, StatusCode::CONFLICT);
    assert_eq!(t.post("/api/steam/code", json!({"code": "AB 2"})).await, StatusCode::BAD_REQUEST);
    assert_eq!(t.post("/api/steam/code", json!({"code": "xxxxx"})).await, StatusCode::OK);
    while t.status().await["again"] != true { tokio::time::sleep(Duration::from_millis(5)).await; }
    assert_eq!(t.post("/api/steam/code", json!({"code": " ab2cd "})).await, StatusCode::OK);
    assert_eq!(t.step("ok").await["user"], "app");
    assert_eq!(t.p.get("/api/steam", &t.zwei).await.1["user"], Value::Null, "nur im eigenen Profil");
    assert_eq!(t.login("app", "x").await, StatusCode::CONFLICT);
    for dir in ["", "steam"] { assert_eq!(std::fs::metadata(t.profile("chef").join(dir)).unwrap().permissions().mode() & 0o777, 0o700); }
    assert_eq!(std::fs::metadata(t.profile("chef").join("steam.json")).unwrap().permissions().mode() & 0o777, 0o600);

    assert_eq!(t.post("/api/steam/logout", json!({})).await, StatusCode::OK);
    assert_eq!((t.status().await["user"].clone(), t.status().await["log"].clone()), (Value::Null, "".into()));
    assert!(!t.profile("chef").join("steam").exists());
    // Abbruch hinterlässt nichts
    t.login("app", "x").await;
    t.step("code").await;
    t.post("/api/steam/cancel", json!({})).await;
    assert_eq!(t.step("error").await["error"], "Anmeldung abgebrochen.");
    assert!(!t.profile("chef").join("steam").exists());
}

#[tokio::test]
async fn account_is_dropped_with_the_profile() {
    let t = Test::new(Panel::new());
    let users = async |body| t.p.post("/api/users", &t.zwei, body).await.0;
    for (body, dropped) in [
        (json!({"name": "chef", "role": "admin"}), false),
        (json!({"name": "chef", "role": "admin", "password": "neu-neu-neu"}), true),
        (json!({"name": "chef", "role": "user"}), true),
        (json!({"name": "chef", "delete": true}), true),
    ] {
        let _ = t.p.state.db.lock().execute("UPDATE users SET role = 'admin' WHERE name = 'chef'", []);
        let chef = t.p.session("chef");
        if t.p.get("/api/steam", &chef).await.1["user"].is_null() {
            assert_eq!(t.p.post("/api/steam", &chef, json!({"user": "kim", "password": "x"})).await.0, StatusCode::OK);
            while t.p.get("/api/steam", &chef).await.1["step"] != "ok" { tokio::time::sleep(Duration::from_millis(5)).await; }
        }
        if body["delete"] == true {
            assert_eq!(t.p.post("/api/servers", &chef, json!({"name": "a", "type": "steam", "appid": 5, "cmd": "x", "port": "25831", "account": true})).await.0, StatusCode::OK);
            assert_eq!(users(body.clone()).await, StatusCode::CONFLICT, "Konto wird gerade benutzt");
            while t.server("a", &t.zwei).await["state"] != "stopped" { tokio::time::sleep(Duration::from_millis(5)).await; }
        }
        assert!(t.profile("chef").join("steam/token").exists());
        assert_eq!(users(body.clone()).await, StatusCode::OK, "{body}");
        assert_eq!(!t.profile("chef").join("steam/token").exists(), dropped, "{body}");
        assert_eq!(!t.profile("chef").join("steam.json").exists(), dropped, "{body}");
    }
    // Ein neuer Benutzer gleichen Namens bekommt auch den Server nicht
    t.p.state.db.lock().execute("DELETE FROM users WHERE name = 'chef'", []).unwrap();
    users(json!({"name": "chef", "role": "admin", "password": PASSWORD})).await;
    let chef = t.p.session("chef");
    assert_eq!(t.server("a", &chef).await["steam"], "other");
    assert_eq!(t.p.post("/api/servers/a/install", &chef, json!({})).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn servers_and_their_accounts() {
    let t = Test::new(Panel::new());
    for bad in [json!({"appid": ""}), json!({"appid": "5 +quit"}), json!({"appid": 0}), json!({"cmd": " "}), json!({"mod": "+quit"}), json!({"beta": "a b"}), json!({"beta": "-x"}), json!({"port": "0"})] {
        let mut j = json!({"name": "x", "type": "steam", "appid": "5", "cmd": "x", "port": "25831"});
        j.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert_eq!(t.p.post("/api/servers", &t.chef, j).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(t.create("offen", 5, false).await.0, StatusCode::OK);
    let log = t.wait("offen", "stopped").await;
    assert!(log.contains("geprüft") && log.contains("Logging in to Steam") && !log.contains("kim"), "{log}");
    let s = t.server("offen", &t.chef).await;
    assert_eq!((&s["ver"], &s["steam"], &s["mem"], &s["appid"]), (&json!("Build 42"), &json!(""), &json!(1), &json!(5)));
    assert!(s.get("account").is_none());

    // Update beim Start, läuft im Hintergrund; danach sofort „läuft“
    assert_eq!(t.post("/api/servers/offen/start", json!({})).await, StatusCode::OK);
    assert_eq!(t.server("offen", &t.chef).await["state"], "updating");
    assert_eq!(t.post("/api/servers/offen/start", json!({})).await, StatusCode::CONFLICT);
    assert!(t.wait("offen", "running").await.contains("aktualisiert"));
    assert_eq!(t.post("/api/servers/offen/steam", json!({"use": true})).await, StatusCode::CONFLICT);
    assert_eq!(t.post("/api/servers/offen/cmd", json!({"cmd": "stop"})).await, StatusCode::OK);
    assert_eq!(t.post("/api/servers/offen/restart", json!({})).await, StatusCode::OK);
    assert_eq!(t.wait("offen", "running").await.matches("aktualisiert").count(), 2);
    t.post("/api/servers/offen/stop", json!({})).await;
    t.wait("offen", "stopped").await;
    assert_eq!(t.post("/api/servers/offen/port", json!({"port": "25832", "ram": "", "cores": "", "autoupdate": false})).await, StatusCode::OK);
    assert!(t.p.audit().iter().any(|a| a.1 == "Einstellungen geändert: Port: 25831 → 25832, RAM: 1 → –, Update beim Start: an → aus"));
    assert_eq!(t.post("/api/servers/offen/command", json!({"cmd": " "})).await, StatusCode::BAD_REQUEST);
    assert_eq!(t.post("/api/servers/offen/command", json!({"cmd": "echo -pw geheim; sleep 60"})).await, StatusCode::OK);
    assert_eq!(t.server("offen", &t.chef).await["cmd"], "echo -pw geheim; sleep 60");
    assert!(t.p.audit().iter().any(|a| a.1 == "Startbefehl geändert") && !t.p.audit().iter().any(|a| a.1.contains("geheim")));
    t.post("/api/servers/offen/start", json!({})).await;
    assert_eq!(t.wait("offen", "running").await.matches("aktualisiert").count(), 2);
    t.post("/api/servers/offen/kill", json!({})).await;

    // Mit Konto
    assert_eq!(t.create("ohne", 5, true).await.0, StatusCode::OK);
    assert!(t.wait("ohne", "stopped").await.contains("kein Steam-Konto angemeldet"));
    assert_eq!(t.done("kim", "x").await["step"], "ok");
    assert_eq!(t.create("eins", 5, true).await.0, StatusCode::OK);
    // Das Konto ist belegt
    assert_eq!(t.create("noch", 5, true).await.0, StatusCode::CONFLICT);
    assert!(!t.p.state.config.data.join("servers/noch").exists());
    assert_eq!(t.post("/api/servers/ohne/install", json!({})).await, StatusCode::CONFLICT);
    assert_eq!(t.post("/api/steam/logout", json!({})).await, StatusCode::CONFLICT);
    t.wait("eins", "stopped").await;
    assert_eq!((&t.server("eins", &t.chef).await["steam"], &t.server("eins", &t.zwei).await["steam"]), (&json!("own"), &json!("other")));

    // Ein anderer Admin startet ohne Update und lädt nicht
    assert_eq!(t.p.post("/api/servers/eins/install", &t.zwei, json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.p.post("/api/servers/eins/start", &t.zwei, json!({})).await.0, StatusCode::OK);
    let log = t.wait("eins", "running").await;
    assert!(log.contains("Update übersprungen: Es läuft über") && !log.contains("aktualisiert"));
    t.post("/api/servers/eins/stop", json!({})).await;
    t.wait("eins", "stopped").await;
    assert_eq!(t.p.post("/api/servers/eins/steam", &t.zwei, json!({"use": true})).await.0, StatusCode::OK);
    assert_eq!(t.post("/api/servers/eins/install", json!({})).await, StatusCode::FORBIDDEN);
    assert_eq!(t.p.post("/api/servers/eins/install", &t.zwei, json!({})).await.0, StatusCode::OK);
    assert!(t.wait("eins", "stopped").await.contains("kein Steam-Konto angemeldet"), "das Konto von chef darf nicht einspringen");
    assert_eq!(t.p.post("/api/servers/eins/steam", &t.zwei, json!({"use": false})).await.0, StatusCode::OK);
    assert_eq!(t.server("eins", &t.zwei).await["steam"], "");

    // Schlägt das Update fehl, startet der Server trotzdem
    assert_eq!(t.create("neu", 14, false).await.0, StatusCode::OK);
    let log = t.wait("neu", "stopped").await;
    assert!(log.contains("zweiter Versuch") && !log.contains("Fehler:"), "{log}");
    assert_eq!(t.create("kaputt", 13, false).await.0, StatusCode::OK);
    assert!(t.wait("kaputt", "stopped").await.contains("SteamCMD-Fehler"));
    for (name, app, account, want) in [("leer", 15, false, "nur mit einem Konto"), ("verweigert", 16, false, "nur mit einem Konto"), ("fremd", 16, true, "besitzt dieses Spiel nicht")] {
        assert_eq!(t.create(name, app, account).await.0, StatusCode::OK);
        let log = t.wait(name, "stopped").await;
        assert!(log.contains(want) && !log.contains("Installation fertig"), "{log}");
    }
    t.post("/api/servers/kaputt/start", json!({})).await;
    t.wait("kaputt", "running").await;
}

/// Löscht Image, Container und Netz auch nach einem Fehlschlag.
struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let ids = docker(&["ps", "-aq", "--filter", &format!("label=instanceforge.instance={}", self.0)]).1;
        for id in ids.lines() { docker(&["rm", "-f", id]); }
        docker(&["network", "rm", &self.0]);
        docker(&["image", "rm", IMAGE]);
    }
}
fn docker(args: &[&str]) -> (bool, String) {
    let Ok(o) = Command::new("docker").args(args).output() else { return (false, String::new()) };
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}
/// Dateien unter `dir`, die `needle` enthalten.
fn containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let (path, kind) = { let e = e.unwrap(); (e.path(), e.file_type().unwrap()) };
        if kind.is_dir() { found.extend(containing(&path, needle)); }
        else if kind.is_file() && std::fs::read(&path).unwrap().windows(needle.len()).any(|w| w == needle.as_bytes()) { found.push(path); }
    }
    found
}

#[tokio::test]
async fn in_real_containers() {
    let build = concat!(env!("CARGO_MANIFEST_DIR"), "/src/steam/test-image");
    let (built, why) = docker(&["build", "-q", "-t", IMAGE, build]);
    if !built { return eprintln!("ÜBERSPRUNGEN: Test-Image nicht gebaut: {why}"); }
    let instance = format!("gptest-steam-{}", std::process::id());
    let _cleanup = Cleanup(instance.clone());
    let t = Test::new(Panel::on(Arc::new(Docker::connect(&instance).await.unwrap())));
    // Erst nach dem Aufräumen der Container verschwindet der Datenordner
    let result = std::panic::AssertUnwindSafe(async { logins(&t, &instance).await; servers(&t, &instance).await }).catch_unwind().await;
    if let Err(e) = result { std::panic::resume_unwind(e) }
}

async fn logins(t: &Test, instance: &str) {
    let long = "x".repeat(256);
    for password in ["a\"b'c", "\"", "'; rm -rf / #", "c\\d\\", "$HOME `id` $(id) %s", "ä€ß漢 🔑", " vorn hinten ", "+quit", "password:", &long, "!@#^&*()[]{}<>|~?=,.:-_"] {
        let s = t.done("gut", password).await;
        assert_eq!(s["step"], "ok", "{password}: {s}");
        assert!(password.len() < 3 || !s["log"].as_str().unwrap().contains(password), "{s}");
        assert!(s["log"].as_str().unwrap().contains("Geschwätzig: ***"), "{password}: {s}");
        let sum: String = sha2::Sha256::digest(password).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(std::fs::read_to_string(t.profile("chef").join("steam/pruefsumme")).unwrap().trim(), sum, "{password}");
        assert_eq!(t.post("/api/steam/logout", json!({})).await, StatusCode::OK);
        assert!(!t.profile("chef").join("steam").exists());
    }
    const SECRET: &str = "Geheim-7f3a-Passwort";
    for (user, error) in [("falsch", "Accountname oder Passwort"), ("nochmal", "Accountname oder Passwort"), ("limit", "Zu viele Versuche")] {
        let s = t.done(user, SECRET).await;
        assert!(s["error"].as_str().unwrap().starts_with(error) && s["user"].is_null(), "{s}");
        assert!(!t.profile("chef").join("steam").exists());
    }
    t.login("handy", SECRET).await;
    t.step("confirm").await;
    assert_eq!(t.step("ok").await["user"], "handy");
    t.post("/api/steam/logout", json!({})).await;

    t.login("mail", SECRET).await;
    assert_eq!(t.step("code").await["source"], "mail");
    // Während SteamCMD wartet: Das Passwort ist angekommen, steht aber nirgends
    let container = format!("{instance}_steam.chef");
    let (ok, inspect) = docker(&["inspect", &container]);
    assert!(ok && inspect.contains("/account") && !inspect.contains(SECRET), "{inspect}");
    assert!(!docker(&["logs", &container]).1.contains(SECRET));
    assert!(!docker(&["top", &container, "-eo", "pid,args"]).1.contains(SECRET));
    assert_eq!(containing(&t.p.state.config.data, SECRET), Vec::<PathBuf>::new(), "auch nicht in der Datenbank");
    assert!(!t.status().await.to_string().contains(SECRET));
    t.post("/api/steam/cancel", json!({})).await;
    assert_eq!(t.step("error").await["error"], "Anmeldung abgebrochen.");
    assert!(!docker(&["inspect", &container]).0, "Container ist weg, bevor der Ordner gelöscht wird");
    assert!(!t.profile("chef").join("steam").exists());

    t.login("app", SECRET).await;
    assert_eq!(t.step("code").await["source"], "app");
    t.post("/api/steam/code", json!({"code": "XXXXX"})).await;
    while t.status().await["again"] != true { tokio::time::sleep(Duration::from_millis(20)).await; }
    t.post("/api/steam/code", json!({"code": "ab2cd"})).await;
    assert_eq!(t.step("ok").await["user"], "app");
}

/// Setzt eine Anmeldung als `app` voraus.
async fn servers(t: &Test, instance: &str) {
    const TOKEN: &str = "ANMELDETOKEN";
    let token = t.profile("chef").join("steam/Steam/config/config.vdf");
    assert_eq!(t.create("spiel", 5, true).await.0, StatusCode::OK);
    let log = t.wait("spiel", "stopped").await;
    assert!(log.contains("Success!") && log.contains("Arbeitsordner /\n") && !log.contains("'app'") && !log.contains("4711"), "{log}");
    assert_eq!(t.server("spiel", &t.chef).await["ver"], "Build 42 (geladen am 24.12.2026)");

    // Fallen, wie sie ein Spielserver in seinem Ordner hinterlassen kann
    let dir = t.p.state.config.data.join("servers/spiel");
    let clean = std::fs::read(&token).unwrap();
    std::fs::remove_dir_all(dir.join("config")).unwrap();
    std::fs::remove_file(dir.join("start.sh")).unwrap();
    std::fs::remove_dir_all(dir.join("steamapps")).unwrap();
    std::fs::create_dir_all(dir.join("tief/er")).unwrap();
    std::fs::create_dir_all(dir.join("steamapps/workshop")).unwrap();
    std::fs::write(dir.join("steamapps/workshop/mod"), "").unwrap();
    std::fs::write(dir.join("steamapps/appmanifest_999.acf"), "\"installdir\" \"../../account\"").unwrap();
    for (link, target) in [
        ("config", "/account/Steam/config"), ("start.sh", "../account/Steam/config/config.vdf"), ("steamapps/downloading", "/account/Steam"),
        ("tief/er/raus", "../../../account"), ("tief/um", "er/../../../account"), ("tief/a\nb", "/proc/self/root/account"), ("selbst", ".."),
        // Diese führen nicht hinaus und bleiben
        ("lib.so", "lib.so.1"), ("tief/er/zurueck", "../../gut"),
    ] { symlink(target, dir.join(link)).unwrap(); }
    assert!(Command::new("mkfifo").arg(dir.join("pipe")).status().unwrap().success());
    assert_eq!(t.post("/api/servers/spiel/install", json!({})).await, StatusCode::OK);
    let log = t.wait("spiel", "stopped").await;
    assert!(log.contains("Verweis nach außen entfernt: start.sh") && !log.contains("FALLE"), "{log}");
    assert!(log.trim_end().ends_with("[Panel] Installation fertig."), "{log}");
    assert_eq!(std::fs::read(&token).unwrap(), clean, "Anmeldung überschrieben");
    assert!(!t.profile("chef").join("steam/Steam/x").exists());
    assert_eq!(std::fs::read_to_string(dir.join("config/config.vdf")).unwrap(), "Spieldatei\n", "als eigene Datei angelegt");
    for gone in ["tief/er/raus", "tief/um", "tief/a\nb", "selbst", "pipe"] { assert!(dir.join(gone).symlink_metadata().is_err(), "{gone}"); }
    for kept in ["lib.so", "tief/er/zurueck", "steamapps/workshop/mod"] { assert!(dir.join(kept).symlink_metadata().is_ok(), "{kept}"); }
    assert!(containing(&t.p.state.config.data.join("servers"), TOKEN).is_empty());

    // Der Server selbst sucht nach der Anmeldung. Das Update davor nimmt die eigene Buchführung, nicht die des Servers
    let search = "bash -c 'ls -d /account; grep -rls ANMELDE[T]OKEN / --exclude-dir=proc --exclude-dir=sys; env; grep -c /account /proc/self/mountinfo; echo fertig; sleep 60'";
    let mut s = crate::servers::tests::spec_of(&t.p.state, "spiel");
    s["cmd"] = search.into();
    t.p.state.db.lock().execute("UPDATE servers SET spec = ?1 WHERE name = 'spiel'", [s.to_string()]).unwrap();
    std::fs::write(dir.join("steamapps/appmanifest_5.acf"), "gefälscht").unwrap();
    t.post("/api/servers/spiel/start", json!({})).await;
    t.wait("spiel", "running").await;
    let log = loop { let l = t.wait("spiel", "running").await; if l.contains("fertig\n") || l.ends_with("fertig") { break l; } tokio::time::sleep(Duration::from_millis(50)).await; };
    let own = log.rsplit_once("[Panel] Update fertig.").unwrap().1;
    assert!(log.contains("Buchführung vorhanden") && own.contains("HOME=/server") && own.contains("\n0\nfertig"), "{own}");
    assert!(!own.contains("config.vdf") && own.contains("cannot access '/account'") && !own.contains("PASS"), "{own}");
    let inspect = docker(&["inspect", "-f", "{{json .HostConfig}} {{json .Mounts}}", &format!("{instance}.spiel")]).1;
    assert!(inspect.contains("servers/spiel") && !inspect.contains("account"), "{inspect}");
    t.post("/api/servers/spiel/kill", json!({})).await;
    t.wait("spiel", "stopped").await;

    // Abgelaufene Anmeldung: Das Token ist weg, der Accountname noch gespeichert
    std::fs::remove_file(&token).unwrap();
    t.post("/api/servers/spiel/install", json!({})).await;
    let log = t.wait("spiel", "stopped").await;
    assert!(log.contains("[Panel] Fehler: Die Anmeldung bei Steam ist abgelaufen."), "{log}");
}

#[tokio::test]
async fn interrupted_download_continues_after_a_panel_restart() {
    let t = Test::new(Panel::new());
    assert_eq!(t.create("offen", 5, false).await.0, StatusCode::OK);
    t.wait("offen", "stopped").await;
    let mark = crate::servers::store(&t.p.state, "offen").join("laden");
    assert!(!mark.exists(), "fertig geladen");
    crate::servers::resume(&t.p.state).await.unwrap();
    assert_eq!(t.wait("offen", "stopped").await.matches("geprüft").count(), 1, "nichts zu tun");
    std::fs::write(&mark, "").unwrap();
    crate::servers::resume(&t.p.state).await.unwrap();
    let log = t.wait("offen", "stopped").await;
    assert!(log.contains("geht weiter") && log.matches("geprüft").count() == 2 && !mark.exists(), "{log}");
}

#[test]
fn console_lines_without_control_characters() {
    for (line, want) in [("\x1b[1;32mgrün\x1b[0m da", "grün da"), ("\x1b]2;Titel 0/16\x07Karte", "Karte"), ("a\x1b]0;x\x1b\\b", "ab"), ("a\x1b]2;offen", "a"), ("ab\x08\x08cd", "cd"), ("\x08x", "x"), ("a\x1b]2;t\x1b[31mrot", "arot"), ("ä [x] ]", "ä [x] ]")] {
        assert_eq!(crate::steam::plain(line), want, "{line:?}");
    }
}
