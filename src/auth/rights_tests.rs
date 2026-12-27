//! Jedes Recht gegen jeden Endpunkt, Vergabe, Entzug und Umgehungen.
use super::{Rights, testing::{Panel, post}};
use crate::{model::Role, servers::tests::Test};
use axum::{body::{Body, Bytes}, http::{Request, StatusCode, header::COOKIE}};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::Duration;

const OK: StatusCode = StatusCode::OK;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const MISSING: StatusCode = StatusCode::NOT_FOUND;
const NO_RIGHT: &str = "Dafür fehlt dir auf diesem Server die Berechtigung";
const NO_ADMIN: &str = "Dafür brauchst du Admin-Rechte";

/// Aufruf unter /api/servers/mc und die Rechte, von denen eines genügt. Leer: nur Admins. `SEE`: alle mit Zugriff.
const SEE: &str = "sehen";
fn endpoints() -> Vec<(&'static str, &'static str, Value, &'static [&'static str])> {
    vec![
        ("GET", "log", json!({}), &[SEE]),
        ("GET", "game", json!({}), &[SEE]),
        ("GET", "lists", json!({}), &["players"]),
        ("POST", "lists", json!({"list": "x", "value": "y"}), &["players"]),
        ("POST", "start", json!({}), &["start"]),
        ("POST", "stop", json!({}), &["stop"]),
        ("POST", "restart", json!({}), &["restart"]),
        ("POST", "kill", json!({}), &["kill"]),
        ("POST", "cmd", json!({"cmd": "list"}), &["command"]),
        ("GET", "config", json!({}), &["config"]),
        ("POST", "config", json!({"motd": "x"}), &["config"]),
        ("POST", "config", json!({"white-list": "true"}), &["config", "players"]),
        ("POST", "config", json!({"white-list": "true", "motd": "x"}), &["config"]),
        ("POST", "config", json!({}), &["config"]),
        ("GET", "players", json!({}), &["players"]),
        ("POST", "players", json!({"list": "banned", "name": "kim", "remove": true}), &["players"]),
        ("GET", "mods", json!({}), &["mods"]),
        ("GET", "addons", json!({}), &["mods"]),
        ("GET", "addons/search", json!({}), &["mods"]),
        ("POST", "addons", json!({"do": "update"}), &["mods"]),
        ("POST", "mods", json!({"id": "x"}), &["mods"]),
        ("GET", "backups", json!({}), &["backup"]),
        ("GET", "backups/mc_2020-01-01_00-00-00.tar.gz", json!({}), &["backup"]),
        ("POST", "backups", json!({"do": "run"}), &["backup"]),
        ("POST", "backups", json!({"do": "restore", "file": "x"}), &["restore"]),
        ("POST", "backups", json!({"do": "delete", "file": "x"}), &["restore"]),
        ("POST", "backups", json!({"do": "settings"}), &[]),
        ("POST", "backups", json!({"do": "neu"}), &[]),
        ("POST", "backups", json!({}), &[]),
        ("GET", "files", json!({}), &["files"]),
        ("POST", "save", json!({"path": "a", "text": ""}), &["files"]),
        ("POST", "upload", json!({}), &["files"]),
        ("POST", "import", json!({}), &["files"]),
        ("POST", "port", json!({"port": "25565", "ram": "2"}), &[]),
        ("POST", "command", json!({"cmd": "x"}), &[]),
        ("POST", "version", json!({"version": "1.21"}), &[]),
        ("POST", "install", json!({}), &[]),
        ("POST", "steam", json!({"use": true}), &[]),
        ("POST", "delete", json!({}), &[]),
        ("POST", "modpack", json!({"id": "x"}), &[]),
        ("GET", "users", json!({}), &[]),
        ("POST", "users", json!({"name": "kim", "rights": ["files"]}), &[]),
    ]
}

async fn call(p: &Panel, cookie: &str, method: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    let path = format!("/api/servers/mc/{path}");
    if method == "GET" { p.get(&path, cookie).await } else { p.post(&path, cookie, body.clone()).await }
}

async fn panel() -> (Test, String) {
    let t = Test::new().await;
    t.p.user("kim", Role::User);
    let kim = t.p.session("kim");
    (t, kim)
}

#[tokio::test]
async fn every_right_opens_exactly_its_endpoints() {
    let (t, kim) = panel().await;
    let keys = Rights::all().keys();
    assert_eq!(keys.len(), 12);
    let everything = keys.join(" ");
    for given in keys.iter().copied().chain(["", &everything]) {
        t.p.grant("kim", "mc", given);
        for (method, path, body, needs) in endpoints() {
            let (code, answer) = call(&t.p, &kim, method, path, &body).await;
            let allowed = needs.iter().any(|n| *n == SEE || given.split(' ').any(|g| g == *n));
            let case = format!("{method} {path} {body} mit „{given}“: {code} {answer}");
            if allowed { assert_ne!(code, DENIED, "{case}"); assert_ne!(code, StatusCode::METHOD_NOT_ALLOWED, "{case}"); }
            else { assert_eq!((code, answer["error"].as_str().unwrap()), (DENIED, if needs.is_empty() { NO_ADMIN } else { NO_RIGHT }), "{case}"); }
        }
        // Rest wieder einsammeln, damit jede Runde mit einem gestoppten Server beginnt
        t.act("kill", json!({})).await;
        t.wait("stopped").await;
    }
    for path in ["/api/modpacks", "/api/versions/paper", "/api/curseforge", "/api/steam", "/api/users", "/api/audit"] {
        assert_eq!(t.p.get(path, &kim).await.0, DENIED, "{path}");
    }
    for path in ["/api/servers", "/api/modpacks", "/api/curseforge", "/api/steam", "/api/users"] {
        assert_eq!(t.p.post(path, &kim, json!({"name": "neu"})).await.0, DENIED, "{path}");
    }
    // Ohne Zuweisung gibt es den Server nicht
    t.p.state.db.lock().execute("DELETE FROM access", []).unwrap();
    for (method, path, body, _) in endpoints() {
        assert_eq!(call(&t.p, &kim, method, path, &body).await, (MISSING, json!({"error": "Server nicht gefunden"})), "{method} {path}");
    }
}

/// Neue Endpunkte und Aktionen müssen in der Tabelle oben stehen.
#[test]
fn table_is_complete() {
    let known: Vec<_> = endpoints().into_iter().map(|e| e.1.split('/').next().unwrap()).collect();
    let source = [include_str!("mod.rs"), include_str!("../servers/mod.rs"), include_str!("../servers/files_api.rs"), include_str!("../servers/backups.rs"),
        include_str!("../mods.rs"), include_str!("../modpacks.rs"), include_str!("../steam/mod.rs"), include_str!("../curseforge.rs"), include_str!("../minecraft.rs"), include_str!("../main.rs"), include_str!("../games/api.rs")].concat();
    let mut found = 0;
    for part in source.split("\"/api/servers/{n}/").skip(1) {
        let path = part.split(['/', '"']).next().unwrap();
        if path == "{action}" { continue; }
        assert!(known.contains(&path), "{path} fehlt in der Tabelle");
        found += 1;
    }
    assert!(found >= 10, "{found}");
    let actions = include_str!("../servers/mod.rs").split("async fn run_action").nth(1).unwrap().split("async fn config").next().unwrap();
    for line in actions.lines() {
        let Some((name, _)) = line.trim().strip_prefix('"').and_then(|l| l.split_once("\" =>")) else { continue };
        assert!(known.contains(&name), "{name} fehlt in der Tabelle");
        found += 1;
    }
    assert!(found >= 20, "{found}");
}

#[tokio::test]
async fn answers_show_only_what_is_allowed() {
    let (t, kim) = panel().await;
    let entry = async |cookie: &str| t.p.get("/api/servers", cookie).await.1[0].clone();
    let log = async |cookie: &str| t.p.get("/api/servers/mc/log", cookie).await.1;
    let all = json!(Rights::all().keys());
    assert_eq!((entry(&t.chef).await["rights"].clone(), log(&t.chef).await["rights"].clone()), (all.clone(), all));
    t.p.state.servers.get("mc").log("streng geheim");
    t.p.grant("kim", "mc", "");
    let e = entry(&kim).await;
    assert_eq!((&e["name"], &e["rights"], &e["state"], e.get("cmd")), (&json!("mc"), &json!([]), &json!("stopped"), None));
    let l = log(&kim).await;
    assert_eq!((&l["log"], &l["rights"], &l["state"]), (&json!(""), &json!([]), &json!("stopped")));
    // Unbekanntes in der Datenbank gibt kein Recht, die Reihenfolge ist fest
    t.p.grant("kim", "mc", "console admin backup start");
    let l = log(&kim).await;
    assert_eq!((&l["log"], &l["rights"]), (&json!("streng geheim"), &json!(["start", "console", "backup"])));
    assert_eq!(entry(&kim).await["rights"], l["rights"]);
    let path = |j: &Value| (j["path"].clone(), j["src"].clone());
    t.p.post("/api/servers/mc/backups", &t.chef, json!({"do": "settings", "src": "welt"})).await;
    assert_eq!(path(&t.p.get("/api/servers/mc/backups", &kim).await.1), (json!(""), json!("")));
    let admin = t.p.get("/api/servers/mc/backups", &t.chef).await.1;
    assert_eq!(path(&admin), (json!(t.p.state.config.data.join("backups")), json!("welt")));
}

#[tokio::test]
async fn admins_grant_and_revoke() {
    let p = Panel::new();
    for (name, role) in [("chef", Role::Admin), ("vize", Role::Admin), ("lena", Role::User), ("kim", Role::User)] { p.user(name, role); }
    p.server("mc");
    p.server("gmod");
    let chef = p.session("chef");
    let path = "/api/servers/mc/users";
    let set = async |body: Value| p.post(path, &chef, body).await;
    let none = json!({"users": [], "available": ["kim", "lena"]});
    assert_eq!(p.get(path, &chef).await, (OK, none.clone()));
    assert_eq!(set(json!({"name": "lena", "rights": []})).await, (OK, json!({"users": [{"name": "lena", "rights": []}], "available": ["kim"]})));
    // Voraussetzungen kommen von selbst dazu, doppelte zählen einmal
    let want = json!({"users": [{"name": "kim", "rights": ["console", "command", "backup", "restore"]}, {"name": "lena", "rights": []}], "available": []});
    assert_eq!(set(json!({"name": "kim", "rights": ["restore", "command", "command"]})).await, (OK, want.clone()));
    for (body, error) in [
        (json!({"name": "kim", "rights": ["start", "fliegen"]}), "Unbekanntes Recht: fliegen"),
        (json!({"name": "kim", "rights": ["start stop"]}), "Unbekanntes Recht: start stop"),
        (json!({"name": "kim", "rights": [1]}), "Unbekanntes Recht: ?"),
        (json!({"name": "kim", "rights": "start"}), "Ungültige Anfrage"),
        (json!({"name": "kim"}), "Ungültige Anfrage"),
        (json!({"name": "niemand", "rights": []}), "Unbekannter Benutzer"),
        (json!({"name": "niemand", "remove": true}), "Unbekannter Benutzer"),
        (json!({"rights": []}), "Unbekannter Benutzer"),
        (json!({"name": "vize", "rights": ["start"]}), "Admins dürfen ohnehin alles, Rechte gibt es nur für normale Benutzer"),
        (json!({"name": "vize", "remove": true}), "Admins dürfen ohnehin alles, Rechte gibt es nur für normale Benutzer"),
        (json!([]), "Ungültige Anfrage"),
    ] { assert_eq!(set(body.clone()).await, (BAD, json!({"error": error})), "{body}"); }
    assert_eq!(p.get(path, &chef).await.1, want, "Ungültiges ändert nichts");
    assert_eq!(p.get("/api/servers/gmod/users", &chef).await.1, none, "gilt nur für diesen Server");
    assert_eq!(p.get("/api/users", &chef).await.1[3]["servers"], json!(["mc"]));

    set(json!({"name": "kim", "rights": ["console", "start"]})).await;
    set(json!({"name": "kim", "rights": ["console", "start"]})).await;
    set(json!({"name": "kim", "remove": true})).await;
    assert_eq!(set(json!({"name": "lena", "remove": true})).await, (OK, none));
    assert_eq!(p.post("/api/servers/fehlt/users", &chef, json!({"name": "kim", "rights": []})).await.0, MISSING);
    let c = p.state.db.lock();
    let mut q = c.prepare("SELECT what FROM audit WHERE server = 'mc' AND user = 'chef' AND error = '' ORDER BY id").unwrap();
    let log: Vec<String> = q.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(log, [
        "Zugriff für lena eingerichtet: nur ansehen",
        "Zugriff für kim eingerichtet: Konsole ansehen, Konsolenbefehle, Backups erstellen, Backups zurückspielen",
        "Rechte von kim geändert: +Starten, −Konsolenbefehle, −Backups erstellen, −Backups zurückspielen",
        "Rechte von kim geändert: nichts geändert",
        "Zugriff von kim entfernt",
        "Zugriff von lena entfernt",
    ]);
    let failed: i64 = c.query_row("SELECT count(*) FROM audit WHERE server = 'mc' AND error <> ''", [], |r| r.get(0)).unwrap();
    assert_eq!(failed, 11, "auch Abgelehntes steht im Protokoll");
}

#[tokio::test]
async fn old_endpoint_is_gone() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    let (code, answer) = p.post("/api/access", &p.session("chef"), json!({"name": "kim", "servers": []})).await;
    assert_eq!(code, MISSING);
    assert!(answer["error"].is_string());
}

#[tokio::test]
async fn stopping_through_the_console_needs_stop() {
    let (t, kim) = panel().await;
    t.act("start", json!({})).await;
    t.wait("running").await;
    let cmd = async |text: &str| t.p.post("/api/servers/mc/cmd", &kim, json!({"cmd": text})).await.0;
    t.p.grant("kim", "mc", "console command");
    for text in ["stop", "/stop", " stop ", "/ stop", "//stop", "\tstop\n", "\nstop", "STOP", "/Stop jetzt", "minecraft:stop", "/minecraft:stop", "restart", "spigot:restart",
        "execute run stop", "/execute as @a run /minecraft:stop", "execute run execute run stop", "return run stop"] {
        assert_eq!(cmd(text).await, DENIED, "{text:?}");
    }
    for text in ["say stop", "say gleich; stop", "stopsound @a", "list", "whitelist add kim", "execute run say stop"] { assert_eq!(cmd(text).await, OK, "{text:?}"); }
    assert_eq!(t.state().await, "running");
    assert!(!t.fake.inputs("mc").iter().any(|i| i.contains("stop") && !i.contains("say") && !i.contains("stopsound")));
    t.p.grant("kim", "mc", "stop");
    assert_eq!(cmd("stop").await, DENIED, "stop allein erlaubt keine Konsole");
    t.p.grant("kim", "mc", "stop console command");
    assert_eq!(cmd("stop").await, OK);
    t.wait("stopped").await;
    assert!(t.p.audit().contains(&("kim".into(), "Konsolenbefehl: minecraft:stop".into(), NO_RIGHT.into())));
}

/// Anfrage, deren Inhalt erst ankommt, nachdem `between` gelaufen ist.
async fn slow(t: &Test, request: Request<Body>, between: impl FnOnce()) -> (StatusCode, Vec<u8>) {
    let (head, body) = request.into_parts();
    let data = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let cut = data.len().saturating_sub(8).max(1); // bei Formularen vor der letzten Grenze
    let (first, rest) = (data.slice(..cut), data.slice(cut..));
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let body = futures_util::stream::iter([Ok::<Bytes, std::io::Error>(first)]).chain(futures_util::stream::once(async move { let _ = wait.await; Ok(rest) }));
    let send = t.p.send(Request::from_parts(head, Body::from_stream(body)));
    let (answer, ()) = tokio::join!(send, async { tokio::time::sleep(Duration::from_millis(200)).await; between(); go.send(()).unwrap(); });
    (answer.0, answer.2)
}

#[tokio::test]
async fn revoking_works_at_once() {
    let (t, kim) = panel().await;
    let root = t.p.state.config.data.join("servers/mc");
    let form = |file: &str| Request::post(format!("/api/servers/mc/{}", if file == "server.jar" { "import" } else { "upload" })).header("x-panel", "1").header(COOKIE, &kim)
        .header("content-type", "multipart/form-data; boundary=G").body(Body::from(format!("--G\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file}\"\r\n\r\nneu\r\n--G--\r\n"))).unwrap();
    t.p.grant("kim", "mc", "files start");
    assert_eq!(slow(&t, form("a.txt"), || {}).await.0, OK, "ohne Entzug klappt es");
    assert!(root.join("a.txt").exists());
    // Angefangene Übertragung: Das Recht fehlt am Ende
    for file in ["b.txt", "server.jar"] {
        t.p.grant("kim", "mc", "files start");
        assert_eq!(slow(&t, form(file), || t.p.grant("kim", "mc", "start")).await.0, DENIED, "{file}");
    }
    assert!(!root.join("b.txt").exists());
    assert_eq!(std::fs::read(root.join("server.jar")).unwrap(), b"x");
    // Zurückgehaltene Anfrage: Der ganze Zugriff fehlt am Ende
    let revoke = || { t.p.state.db.lock().execute("DELETE FROM access", []).unwrap(); };
    let start = post("/api/servers/mc/start", &kim, "{}".into());
    assert_eq!(slow(&t, start, revoke).await.0, MISSING);
    assert_eq!(t.state().await, "stopped");
    // Dasselbe für einen Admin, der gerade keiner mehr ist
    t.p.user("vize", Role::Admin);
    let body = json!({"name": "kim", "rights": ["files"]}).to_string();
    let request = post("/api/servers/mc/users", &t.p.session("vize"), body);
    let demote = || { t.p.state.db.lock().execute("UPDATE users SET role = 'user' WHERE name = 'vize'", []).unwrap(); };
    assert_eq!(slow(&t, request, demote).await.0, MISSING);
    assert_eq!(t.p.get("/api/servers", &kim).await.1, json!([]));
}
