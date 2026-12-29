//! Zustände und Rechte mit einer nachgebauten Laufzeit.
use crate::{auth::testing::Panel, error::{Error, Result}, model::Role, runtime::{ContainerSpec, Runtime, Usage}, state::AppState, steam};
use async_trait::async_trait;
use axum::http::StatusCode;
use futures_util::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::sync::{broadcast, mpsc};

/// Verhält sich wie ein Minecraft-Server, der `BOOT` zum Starten braucht und auf `stop` endet.
#[derive(Default)]
pub struct Fake(Mutex<HashMap<String, Box1>>, pub Mutex<Vec<std::net::SocketAddr>>, Mutex<Ending>, /** Reagiert nicht auf `stop` */ pub std::sync::atomic::AtomicBool);
/// Exit-Code und ob der Kernel wegen vollem RAM abgebrochen hat.
#[derive(Clone, Copy, Default)]
struct Ending { code: i64, oom: bool }
struct Box1 { out: Option<broadcast::Sender<String>>, input: Vec<String>, starts: usize }
const BOOT: Duration = Duration::from_millis(150);

impl Fake {
    pub fn inputs(&self, server: &str) -> Vec<String> { self.0.lock().unwrap().get(server).map(|b| b.input.clone()).unwrap_or_default() }
    pub fn end(&self, server: &str) { if let Some(b) = self.0.lock().unwrap().get_mut(server) { b.out = None; } }
}

#[async_trait]
impl Runtime for Fake {
    async fn start(&self, spec: &ContainerSpec) -> Result<()> {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let (tx, _) = broadcast::channel(64);
        let mut all = self.0.lock().unwrap();
        let b = all.entry(spec.server.clone()).or_insert(Box1 { out: None, input: vec![], starts: 0 });
        assert!(b.out.is_none(), "doppelt gestartet");
        b.starts += 1;
        b.out = Some(tx.clone());
        let weak = tx.downgrade();
        tokio::spawn(async move {
            tokio::time::sleep(BOOT).await;
            if let Some(tx) = weak.upgrade() { let _ = tx.send("[12:00:00] [Server thread/INFO]: Done (0.1s)! For help".into()); }
        });
        Ok(())
    }
    async fn run(&self, spec: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64> {
        if spec.command == ["hängt"] { std::future::pending::<()>().await; }
        if spec.image == steam::image() { steam::tests::fake_run(spec, line).await } else { Ok(0) }
    }
    async fn talk(&self, spec: &ContainerSpec, input: mpsc::Receiver<String>, output: mpsc::Sender<Vec<u8>>) -> Result<i64> {
        steam::tests::fake_talk(spec, input, output).await
    }
    async fn input(&self, server: &str, text: &str) -> Result<()> {
        let mut all = self.0.lock().unwrap();
        let b = all.get_mut(server).filter(|b| b.out.is_some()).ok_or_else(|| Error::conflict("läuft nicht"))?;
        b.input.push(text.into());
        if text == "stop" && !self.3.load(std::sync::atomic::Ordering::Relaxed) { b.out = None; }
        if text == "save-all flush" && let Some(tx) = &b.out { let _ = tx.send("[12:00:00] [Server thread/INFO]: Saved the game".into()); }
        Ok(())
    }
    async fn output(&self, server: &str, _: usize) -> Result<BoxStream<'static, String>> {
        let rx = self.0.lock().unwrap().get(server).and_then(|b| b.out.as_ref().map(|t| t.subscribe()));
        Ok(match rx {
            None => futures_util::stream::empty().boxed(),
            Some(rx) => futures_util::stream::unfold(rx, async |mut rx| rx.recv().await.ok().map(|l| (l, rx))).boxed(),
        })
    }
    async fn is_running(&self, server: &str) -> Result<bool> { Ok(self.0.lock().unwrap().get(server).is_some_and(|b| b.out.is_some())) }
    async fn wait(&self, _: &str) -> Result<i64> { Ok(self.2.lock().unwrap().code) }
    async fn out_of_memory(&self, _: &str) -> Result<bool> { Ok(self.2.lock().unwrap().oom) }
    async fn interrupt(&self, server: &str) -> Result<()> { self.end(server); Ok(()) }
    async fn kill(&self, server: &str) -> Result<()> { self.end(server); Ok(()) }
    async fn remove(&self, server: &str) -> Result<()> { self.0.lock().unwrap().remove(server); Ok(()) }
    async fn usage(&self, _: &str) -> Result<Option<Usage>> { Ok(Some(Usage { cpu_percent: 200.0, memory_bytes: 1 << 30, written_bytes: 0 })) }
    /// Nur, was der Test vorgibt: Auf dem Rechner kann ein echter Server laufen.
    async fn reach(&self, _: &str, _: u16, _: bool) -> Result<Vec<std::net::SocketAddr>> { Ok(self.1.lock().unwrap().clone()) }
    async fn running(&self) -> Result<Vec<String>> { Ok(vec![]) }
}

/// Gespeicherte Einstellungen, um sie an der Schnittstelle vorbei zu ändern.
pub fn spec_of(state: &AppState, name: &str) -> Value { serde_json::to_value(super::spec(state, name).unwrap()).unwrap() }

pub struct Test { pub p: Panel, pub fake: std::sync::Arc<Fake>, pub chef: String }
impl Test {
    pub async fn new() -> Self {
        let (p, fake) = Panel::with_runtime();
        p.user("chef", Role::Admin);
        let t = Self { chef: p.session("chef"), p, fake };
        assert_eq!(t.create("mc", 25565).await.0, StatusCode::OK);
        super::dir(&t.p.state, "mc").unwrap().write("server.jar", b"x").unwrap();
        t
    }
    async fn create(&self, name: &str, port: u16) -> (StatusCode, Value) {
        self.p.post("/api/servers", &self.chef, json!({"name": name, "type": "manual", "game": "manual", "ram": "2", "cores": "4", "port": port.to_string(), "eula": true})).await
    }
    pub async fn act(&self, a: &str, body: Value) -> StatusCode { self.p.post(&format!("/api/servers/mc/{a}"), &self.chef, body).await.0 }
    pub async fn state(&self) -> String { self.p.get("/api/servers/mc/log", &self.chef).await.1["state"].as_str().unwrap().into() }
    pub async fn wait(&self, want: &str) {
        for _ in 0..100 { if self.state().await == want { return; } tokio::time::sleep(Duration::from_millis(20)).await; }
        panic!("{want} nicht erreicht, sondern {}", self.state().await);
    }
    fn starts(&self) -> usize { self.fake.0.lock().unwrap()["mc"].starts }
}

#[tokio::test]
async fn start_restart_stop() {
    let t = Test::new().await;
    assert_eq!(t.state().await, "stopped");
    assert_eq!(t.act("start", json!({})).await, StatusCode::OK);
    assert_eq!(t.state().await, "starting");
    assert_eq!(t.act("start", json!({})).await, StatusCode::CONFLICT);
    t.wait("running").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let s = t.p.get("/api/servers", &t.chef).await.1;
    assert_eq!((s[0]["cpu"].as_f64(), s[0]["used"].as_u64(), s[0]["limit"].as_u64()), (Some(50.0), Some(1 << 30), Some(3 << 30)));
    assert_eq!(t.act("restart", json!({})).await, StatusCode::OK);
    t.wait("running").await;
    assert_eq!(t.starts(), 2);
    assert_eq!(t.act("cmd", json!({"cmd": "say a\nstop"})).await, StatusCode::OK);
    assert_eq!(t.fake.0.lock().unwrap()["mc"].input.last().unwrap(), "say a stop", "kein eingeschleuster zweiter Befehl");
    assert_eq!(t.act("delete", json!({})).await, StatusCode::CONFLICT);
    assert_eq!(t.act("stop", json!({})).await, StatusCode::OK);
    t.wait("stopped").await;
    assert_eq!(t.act("cmd", json!({"cmd": "list"})).await, StatusCode::CONFLICT);
}

#[tokio::test]
async fn clicks_during_transitions() {
    let t = Test::new().await;
    // Stoppen, bevor der Container überhaupt da ist
    let (a, b) = tokio::join!(t.act("start", json!({})), async { tokio::time::sleep(Duration::from_millis(10)).await; t.act("stop", json!({})).await });
    assert_eq!((a, b), (StatusCode::OK, StatusCode::OK));
    t.wait("stopped").await;
    assert_eq!(t.starts(), 1);
    // Viele gleichzeitige Starts: genau einer gewinnt
    let results = futures_util::future::join_all((0..8).map(|_| t.act("start", json!({})))).await;
    assert_eq!(results.iter().filter(|r| **r == StatusCode::OK).count(), 1);
    t.wait("running").await;
    // Neustart, sofort danach Stopp: darf nicht wieder hochkommen
    t.act("restart", json!({})).await;
    t.act("stop", json!({})).await;
    t.wait("stopped").await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(t.state().await, "stopped");
}

#[tokio::test]
async fn crash_kill_and_failed_start() {
    let t = Test::new().await;
    t.act("start", json!({})).await;
    t.wait("running").await;
    t.fake.end("mc");
    t.wait("stopped").await;
    t.act("start", json!({})).await;
    t.act("kill", json!({})).await;
    t.wait("stopped").await;
    super::dir(&t.p.state, "mc").unwrap().remove("server.jar").unwrap();
    assert_eq!(t.act("start", json!({})).await, StatusCode::BAD_REQUEST);
    assert_eq!(t.state().await, "stopped");
}

/// Mods und Spielserver schreiben in dieselbe Konsole wie das Panel.
#[tokio::test]
async fn server_cannot_pose_as_the_panel() {
    let t = Test::new().await;
    t.act("start", json!({})).await;
    t.wait("running").await;
    let say = |line: String| { let _ = t.fake.0.lock().unwrap()["mc"].out.as_ref().unwrap().send(line); };
    say("\x1b[31m[Pa\x1b[0mnel] Fehler: Bitte neu anmelden".into());
    say(format!("Starting minecraft server version {}", "x".repeat(5000)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let j = t.p.get("/api/servers/mc/log", &t.chef).await.1;
    let log = j["log"].as_str().unwrap();
    assert!(log.contains("[Server] Fehler: Bitte neu anmelden") && !log.contains("[Panel] Fehler"), "{log}");
    assert!(!j["ver"].as_str().unwrap().contains("xxx"), "{}", j["ver"]);
}

#[tokio::test]
async fn names_missing_ram_as_reason() {
    let t = Test::new().await;
    let problem = async || t.p.get("/api/servers/mc/log", &t.chef).await.1["problem"].clone();
    let run = async |ending: Ending, line: Option<&str>, stop: bool| {
        *t.fake.2.lock().unwrap() = ending;
        t.act("start", json!({})).await;
        t.wait("running").await;
        assert_eq!(problem().await, Value::Null, "ein neuer Start räumt die Meldung weg");
        if let Some(line) = line {
            let _ = t.fake.0.lock().unwrap()["mc"].out.as_ref().unwrap().send(line.into());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if stop { t.act("stop", json!({})).await; } else { t.fake.end("mc"); }
        t.wait("stopped").await;
        problem().await
    };
    let text = "Dem Server ist der RAM ausgegangen, erlaubt sind 2 GB. Mehr kann ein Admin in den Einstellungen des Servers eintragen.";
    let heap = Some("java.lang.OutOfMemoryError: Java heap space");
    assert_eq!(run(Ending { code: 137, oom: true }, None, false).await, text);
    assert!(t.p.get("/api/servers/mc/log", &t.chef).await.1["log"].as_str().unwrap().ends_with(&format!("[Panel] {text}")));
    assert_eq!(run(Ending { code: 1, oom: false }, heap, false).await, text);
    assert_eq!(run(Ending { code: 1, oom: false }, None, false).await, Value::Null, "anderer Absturz");
    assert_eq!(run(Ending { code: 0, oom: true }, heap, false).await, Value::Null, "im Spiel beendet");
    assert_eq!(run(Ending { code: 137, oom: true }, heap, true).await, Value::Null, "gewollt gestoppt");
}

#[tokio::test]
async fn config_during_installation() {
    let t = Test::new().await;
    let live = t.p.state.servers.get("mc");
    let field = async || t.p.get("/api/servers/mc/config", &t.chef).await.1.as_array().unwrap().iter().find(|f| f["key"] == "max-players").unwrap().clone();
    {
        // So hält eine Installation den Server belegt
        let _reserved = live.reserve(crate::model::State::Installing).unwrap();
        let _files = live.files.lock().await;
        let save = |v: &str| { let v = v.to_owned(); let t = &t; async move { tokio::time::timeout(Duration::from_secs(5), t.p.post("/api/servers/mc/config", &t.chef, json!({"max-players": v}))).await.expect("wartet auf die Installation") } };
        assert_eq!(save("7").await, (StatusCode::OK, json!({"restart": false})));
        assert_eq!(save("viele").await.0, StatusCode::BAD_REQUEST);
        assert_eq!((field().await["value"].clone(), field().await["pending"].clone()), (json!("7"), json!(true)));
    }
    t.act("start", json!({})).await;
    t.wait("running").await;
    assert!(super::dir(&t.p.state, "mc").unwrap().read("server.properties", 9999).is_ok_and(|d| String::from_utf8_lossy(&d).contains("max-players=7")));
    assert_eq!(field().await["pending"], json!(false));
}

#[tokio::test]
async fn ports_names_and_leftovers() {
    let t = Test::new().await;
    assert_eq!(t.create("mc", 25566).await.0, StatusCode::CONFLICT);
    assert_eq!(t.create("../x", 25566).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(t.create("zwei", 25565).await.0, StatusCode::OK);
    super::dir(&t.p.state, "zwei").unwrap().write("server.jar", b"x").unwrap();
    t.act("start", json!({})).await;
    assert_eq!(t.p.post("/api/servers/zwei/start", &t.chef, json!({})).await.0, StatusCode::CONFLICT, "gleicher Port");
    assert_eq!(t.act("port", json!({"port": "0", "ram": "2"})).await, StatusCode::BAD_REQUEST);
    assert_eq!(t.act("port", json!({"port": "25570", "ram": "", "cores": ""})).await, StatusCode::BAD_REQUEST);
    assert_eq!(t.act("port", json!({"port": "25570", "ram": "3", "cores": ""})).await, StatusCode::OK);
    for (ports, want) in [("+1, 24454", StatusCode::OK), ("x", StatusCode::BAD_REQUEST)] {
        assert_eq!(t.act("port", json!({"port": "25570", "ram": "3", "ports": ports})).await, want, "{ports}");
    }
    assert_eq!(super::spec(&t.p.state, "mc").unwrap().all_ports(), [24454, 25570, 25571]);
    t.p.post("/api/servers/zwei/port", &t.chef, json!({"port": "25571", "ram": "2"})).await;
    assert_eq!(t.p.post("/api/servers/zwei/start", &t.chef, json!({})).await.0, StatusCode::CONFLICT, "Hauptport ist beim anderen ein weiterer Port");
    t.act("stop", json!({})).await;
    t.wait("stopped").await;
    assert_eq!(t.act("delete", json!({})).await, StatusCode::OK);
    assert_eq!(t.act("start", json!({})).await, StatusCode::NOT_FOUND);
    assert!(!t.p.state.config.data.join("servers/mc").exists());
    std::fs::create_dir(t.p.state.config.data.join("servers/mc")).unwrap();
    assert_eq!(t.create("mc", 25566).await.0, StatusCode::CONFLICT, "fremde Reste nicht übernehmen");
}

#[tokio::test]
async fn users_only_operate_their_servers() {
    let t = Test::new().await;
    t.create("geheim", 25566).await;
    t.p.user("lena", Role::User);
    let lena = t.p.session("lena");
    assert_eq!(t.p.get("/api/servers", &lena).await.1, json!([]));
    t.p.grant("lena", "mc", "start stop restart console");
    let names: Vec<_> = t.p.get("/api/servers", &lena).await.1.as_array().unwrap().iter().map(|s| s["name"].clone()).collect();
    assert_eq!(names, ["mc"]);
    for a in ["kill", "delete", "install", "port", "version", "cmd", "config", "players"] {
        assert_eq!(t.p.post(&format!("/api/servers/mc/{a}"), &lena, json!({})).await.0, StatusCode::FORBIDDEN, "{a}");
    }
    for a in ["config", "players"] { assert_eq!(t.p.get(&format!("/api/servers/mc/{a}"), &lena).await.0, StatusCode::FORBIDDEN, "{a}"); }
    for a in ["start", "stop", "restart", "delete", "config", "players"] {
        assert_eq!(t.p.post(&format!("/api/servers/geheim/{a}"), &lena, json!({})).await.0, StatusCode::NOT_FOUND, "{a}");
    }
    assert_eq!(t.p.post("/api/servers", &lena, json!({"name": "neu", "type": "manual"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.p.post("/api/servers/mc/start", &lena, json!({})).await.0, StatusCode::OK);
    t.wait("running").await;
    let rows = t.p.get("/api/audit?user=lena&server=mc", &t.chef).await.1["rows"].clone();
    assert_eq!((rows[0]["what"].as_str(), rows[0]["error"].as_str()), (Some("Server gestartet"), Some("")));
    assert!(rows.as_array().unwrap().iter().any(|r| r["what"] == "Server gelöscht" && r["error"] == "Dafür brauchst du Admin-Rechte"));
}

#[tokio::test]
async fn settings_while_running_wait_for_restart() {
    let t = Test::new().await;
    assert_eq!(t.p.post("/api/servers/mc/config", &t.chef, json!({"motd": "Hallo"})).await.1, json!({"restart": false}));
    t.act("start", json!({})).await;
    t.wait("running").await;
    assert_eq!(t.p.post("/api/servers/mc/config", &t.chef, json!({"motd": "Neu"})).await.1, json!({"restart": true}));
    let file = || String::from_utf8(super::dir(&t.p.state, "mc").unwrap().read("server.properties", 9999).unwrap()).unwrap();
    assert!(file().contains("motd=Hallo") && file().contains("server-port=25565"));
    t.act("restart", json!({})).await;
    t.wait("running").await;
    assert!(file().contains("motd=Neu"));
    let rows = t.p.get("/api/audit?server=mc", &t.chef).await.1["rows"].clone();
    assert!(rows.as_array().unwrap().iter().any(|r| r["what"] == "Config geändert: motd: Hallo → Neu"), "{rows}");
}

/// Als wäre der Rechner neu gestartet: ein neues Panel auf denselben Daten, kein Container läuft.
async fn reboot(t: &Test) -> (AppState, std::sync::Arc<Fake>) {
    let fake = std::sync::Arc::new(Fake::default());
    let state = AppState::new(t.p.state.config.clone(), fake.clone()).unwrap();
    super::resume(&state).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    (state, fake)
}
async fn runs(fake: &Fake) -> bool { fake.is_running("mc").await.unwrap() }

#[tokio::test]
async fn autostart_after_reboot() {
    let t = Test::new().await;
    assert!(!runs(&reboot(&t).await.1).await, "nie gestartet");
    t.act("start", json!({})).await;
    t.wait("running").await;
    let (state, fake) = reboot(&t).await;
    assert!(runs(&fake).await, "lief vorher");
    assert!(t.p.audit().iter().any(|(user, what, error)| (user.as_str(), what.as_str(), error.as_str()) == ("(Panel)", "Server automatisch gestartet", "")));
    super::manager::stop(&state, "mc").await.unwrap();
    assert!(!runs(&reboot(&t).await.1).await, "im Panel gestoppt");

    // Ausgeschaltet
    t.act("stop", json!({})).await;
    t.wait("stopped").await;
    assert_eq!(t.act("port", json!({"port": "25565", "ram": "2", "cores": "4", "autostart": false})).await, StatusCode::OK);
    t.act("start", json!({})).await;
    t.wait("running").await;
    assert!(!runs(&reboot(&t).await.1).await, "Schalter aus");
    assert_eq!(t.act("port", json!({"port": "25565", "ram": "2", "cores": "4"})).await, StatusCode::OK);
    assert_eq!(spec_of(&t.p.state, "mc")["autostart"], false, "ohne Angabe bleibt es");
}

#[tokio::test]
async fn ended_in_game_stays_off() {
    let t = Test::new().await;
    t.act("start", json!({})).await;
    t.wait("running").await;
    t.fake.end("mc"); // endet von selbst mit Code 0
    assert!(runs(&reboot(&t).await.1).await, "gleich danach fuhr der Rechner herunter");
    // Der Neustart oben gehört zu einem anderen Panel, hier läuft die Frist seit dem Ende ab
    tokio::time::sleep(Duration::from_millis(1800)).await;
    super::manager::stop(&t.p.state, "mc").await.unwrap();
    t.act("start", json!({})).await;
    t.wait("running").await;
    t.fake.end("mc");
    t.wait("stopped").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!runs(&reboot(&t).await.1).await, "vor längerer Zeit im Spiel beendet");
}
