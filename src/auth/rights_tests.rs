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
        ("GET", "backups/mc_2020-01-01_00-00-00.tar.gz/link", json!({}), &["backup"]),
        ("POST", "backups", json!({"do": "run"}), &["backup"]),
        ("POST", "backups", json!({"do": "restore", "file": "x"}), &["restore"]),
        ("POST", "backups", json!({"do": "delete", "file": "x"}), &["restore"]),
        ("POST", "backups", json!({"do": "plan"}), &["restore"]),
        ("POST", "backups", json!({"do": "settings"}), &[]),
        ("POST", "backups", json!({"do": "neu"}), &[]),
        ("POST", "backups", json!({}), &[]),
        ("GET", "files", json!({}), &["files"]),
        ("GET", "download", json!({}), &["files"]),
        ("GET", "download/fehlt", json!({}), &["files"]),
        ("POST", "save", json!({"path": "a", "text": ""}), &["files"]),
        ("POST", "remove", json!({"path": "fehlt"}), &["files"]),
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

#[derive(Clone, Copy, PartialEq)]
enum Who { Anyone, Everyone, Admins }
use Who::*;
/// Alles außerhalb von /api/servers/{n}. Platzhalter stehen für irgendetwas, das es nicht gibt.
fn others() -> Vec<(&'static str, &'static str, Value, Who)> {
    vec![
        ("POST", "/api/login", json!({}), Anyone),
        ("POST", "/api/logout", json!({}), Everyone),
        ("GET", "/api/me", json!({}), Everyone),
        ("POST", "/api/me", json!({}), Everyone),
        ("POST", "/api/password", json!({}), Everyone),
        ("GET", "/api/twofactor", json!({}), Everyone),
        ("POST", "/api/twofactor", json!({}), Everyone),
        ("POST", "/api/users/twofactor", json!({}), Admins),
        ("POST", "/api/access", json!({}), Everyone),
        ("GET", "/img/{key}", json!({}), Everyone),
        ("GET", "/api/servers", json!({}), Everyone),
        ("POST", "/api/servers", json!({"name": "neu"}), Admins),
        ("GET", "/api/users", json!({}), Admins),
        ("POST", "/api/users", json!({"name": "neu"}), Admins),
        ("GET", "/api/audit", json!({}), Admins),
        ("GET", "/api/stats", json!({}), Admins),
        ("GET", "/api/versions/{kind}", json!({}), Admins),
        ("GET", "/api/modpacks", json!({}), Admins),
        ("GET", "/api/modpacks/loader", json!({}), Admins),
        ("POST", "/api/modpacks", json!({}), Admins),
        ("GET", "/api/update", json!({}), Admins),
        ("GET", "/api/curseforge", json!({}), Admins),
        ("POST", "/api/curseforge", json!({}), Admins),
        ("GET", "/api/https", json!({}), Admins),
        ("POST", "/api/https", json!({}), Admins),
        ("GET", "/api/netguard", json!({}), Admins),
        ("GET", "/api/steam", json!({}), Admins),
        ("POST", "/api/steam", json!({}), Admins),
        ("POST", "/api/steam/code", json!({}), Admins),
        ("POST", "/api/steam/cancel", json!({}), Admins),
        ("POST", "/api/steam/logout", json!({}), Admins),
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
    // Ohne Zuweisung gibt es den Server nicht
    t.p.state.db.lock().execute("DELETE FROM access", []).unwrap();
    for (method, path, body, _) in endpoints() {
        assert_eq!(call(&t.p, &kim, method, path, &body).await, (MISSING, json!({"error": "Server nicht gefunden"})), "{method} {path}");
    }
}

async fn at(p: &Panel, cookie: &str, method: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    let path = path.replace("{key}", "nix").replace("{kind}", "nix");
    if method == "GET" { p.get(&path, cookie).await } else { p.post(&path, cookie, body.clone()).await }
}

/// Alle Routen als: nicht angemeldet, ohne Freigabe, mit allen Rechten auf einem anderen Server, zweiter Admin.
#[tokio::test]
async fn every_route_against_every_role() {
    crate::fetch::testing::internet(axum::Router::new()).await;
    let (t, kim) = panel().await;
    t.p.server("gmod");
    t.p.user("lena", Role::User);
    t.p.user("vize", Role::Admin);
    t.p.grant("lena", "gmod", &Rights::all().keys().join(" "));
    let (lena, vize) = (t.p.session("lena"), t.p.session("vize"));
    let signed_out = (StatusCode::UNAUTHORIZED, json!({"error": "Bitte anmelden"}));
    for (method, path, body, who) in others() {
        // Abmelden beendet die Sitzung, deshalb jedes Mal eine neue
        for cookie in ["", "instanceforge_session=", "instanceforge_session=falsch"] {
            let got = at(&t.p, cookie, method, path, &body).await;
            if who == Anyone { assert_ne!(got, signed_out, "{method} {path}"); } else { assert_eq!(got, signed_out, "{method} {path}"); }
        }
        for name in ["kim", "lena"] {
            let (code, answer) = at(&t.p, &t.p.session(name), method, path, &body).await;
            if who == Admins { assert_eq!((code, &answer), (DENIED, &json!({"error": NO_ADMIN})), "{method} {path} als {name}"); }
            else { assert_ne!(code, DENIED, "{method} {path} als {name}"); }
        }
        let (code, answer) = at(&t.p, &t.p.session("vize"), method, path, &body).await;
        assert!(code != DENIED && (code != StatusCode::UNAUTHORIZED || who == Anyone), "{method} {path} als Admin: {code} {answer}");
    }
    for (method, path, body, _) in endpoints() {
        let case = format!("{method} {path}");
        assert_eq!(call(&t.p, "", method, path, &body).await, signed_out, "{case}");
        for cookie in [&kim, &lena] {
            let missing = format!("/api/servers/fehlt/{path}");
            let missing = if method == "GET" { t.p.get(&missing, cookie).await } else { t.p.post(&missing, cookie, body.clone()).await };
            // Ein fremder Server antwortet genau wie einer, den es nicht gibt
            assert_eq!(missing, (MISSING, json!({"error": "Server nicht gefunden"})), "{case}");
            assert_eq!(call(&t.p, cookie, method, path, &body).await, missing, "{case}");
        }
        if path == "delete" { continue; } // unten, danach gäbe es den Server nicht mehr
        let (code, answer) = call(&t.p, &vize, method, path, &body).await;
        assert!(![DENIED, StatusCode::UNAUTHORIZED, StatusCode::METHOD_NOT_ALLOWED].contains(&code), "{case} als Admin: {code} {answer}");
    }
    t.act("kill", json!({})).await;
    t.wait("stopped").await;
    assert_eq!(call(&t.p, &vize, "POST", "delete", &json!({})).await.0, OK);
}

/// Alle Routen aus dem Quelltext: Methode und Pfad.
fn routes() -> std::collections::BTreeSet<(String, String)> {
    fn read(dir: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            // In Tests stehen nachgebaute Gegenstellen aus dem Internet
            let name = path.file_stem().unwrap().to_str().unwrap();
            if name.ends_with("tests") || name == "testing" { continue; }
            if path.is_dir() { read(&path, out); } else if path.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(path).unwrap();
                out.push(text.split("mod tests {").next().unwrap().to_owned());
            }
        }
    }
    let (mut files, mut found) = (Vec::new(), std::collections::BTreeSet::new());
    read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut files);
    for file in &files {
        // Damit käme eine Route an dieser Suche vorbei
        for way in [".nest(", ".nest_service(", ".route_service(", ".fallback(", ".fallback_service("] { assert!(!file.contains(way), "{way} kennt dieser Test nicht"); }
        for part in file.split(".route(").skip(1) {
            let mut depth = 1;
            let call = part.split_inclusive(['(', ')']).take_while(|p| { let open = depth > 0; depth += if p.ends_with('(') { 1 } else { -1 }; open }).collect::<String>();
            let Some((path, methods)) = call.trim_start().strip_prefix('"').and_then(|c| c.split_once('"')) else {
                assert!(call.starts_with("path, get("), "Pfad steht nicht als Text da: {call}"); // die Dateien der Oberfläche
                continue;
            };
            if path == "/" { continue; }
            let methods: Vec<_> = ["get", "post", "put", "patch", "delete", "any", "on"].into_iter().filter(|m| methods.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '(').any(|w| w.split('(').next() == Some(m) && w.contains('('))).collect();
            assert!(!methods.is_empty(), "keine Methode erkannt: {call}");
            for m in methods { found.insert((m.to_uppercase(), path.to_owned())); }
        }
    }
    found
}

/// Neue Endpunkte und Aktionen müssen in den Tabellen oben stehen.
#[test]
fn table_is_complete() {
    let mut found = routes();
    assert!(found.remove(&("POST".into(), "/api/servers/{n}/{action}".into())));
    let actions = include_str!("../servers/mod.rs").split("async fn run_action").nth(1).unwrap().split("async fn config").next().unwrap();
    for line in actions.lines() {
        if let Some((name, _)) = line.trim().strip_prefix('"').and_then(|l| l.split_once("\" =>")) { found.insert(("POST".into(), format!("/api/servers/{{n}}/{name}"))); }
    }
    let known: std::collections::BTreeSet<_> = endpoints().into_iter()
        .map(|e| (e.0.to_owned(), format!("/api/servers/{{n}}/{}", if e.1.starts_with("download/") { "download/{*path}" } else if e.1.ends_with("/link") { "backups/{file}/link" } else if e.1.starts_with("backups/") { "backups/{file}" } else { e.1 })))
        .chain(others().into_iter().map(|e| (e.0.to_owned(), e.1.to_owned()))).collect();
    let show = |a: &std::collections::BTreeSet<(String, String)>, b| a.difference(b).map(|(m, p)| format!("{m} {p}")).collect::<Vec<_>>();
    assert_eq!((show(&found, &known), show(&known, &found)), (vec![], vec![]), "fehlt in den Tabellen, gibt es nicht mehr");
    assert!(found.len() >= 50, "{}", found.len());
}

/// Ein neues Feld in `ServerSpec` soll nicht unbemerkt bei allen landen.
#[tokio::test]
async fn users_see_only_known_fields() {
    let (t, kim) = panel().await;
    let steam = json!({"name": "st", "type": "steam", "game": "valheim", "appid": 5, "cmd": "geheim", "port": 2456, "ram": 2, "cores": 1, "account": "chef", "beta": "b", "mod": "m"}).to_string();
    t.p.state.db.lock().execute("INSERT INTO servers (name, spec) VALUES ('st', ?1)", [steam]).unwrap();
    std::fs::create_dir_all(t.p.state.config.data.join("servers/st")).unwrap();
    for s in ["mc", "st"] { t.p.grant("kim", s, &Rights::all().keys().join(" ")); }
    let known = ["appid", "autostart", "autoupdate", "backup", "beta", "cores", "cpu", "cpucores", "disk", "fixed_ports", "game", "installed", "java", "limit", "loader", "mem", "mod", "name", "no_room", "pack", "players", "port", "ports",
        "problem", "ram", "rights", "state", "stored", "stored_limit", "type", "used", "ver", "version", "warning"];
    let list = t.p.get("/api/servers", &kim).await.1;
    assert_eq!(list.as_array().unwrap().len(), 2);
    for s in list.as_array().unwrap() { for key in s.as_object().unwrap().keys() { assert!(known.contains(&key.as_str()), "{key}"); } }
    for path in ["st/log", "st/game", "st/config", "st/addons", "st/backups"] {
        let (code, answer) = t.p.get(&format!("/api/servers/{path}"), &kim).await;
        assert_eq!(code, OK, "{path} {answer}");
        for secret in ["chef", "geheim", t.p.state.config.data.to_str().unwrap()] { assert!(!answer.to_string().contains(secret), "{path}: {secret}"); }
    }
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

/// Aufträge, die auf einen anderen warten, gelten nicht mehr, wenn das Recht inzwischen weg ist.
#[tokio::test]
async fn waiting_requests_lose_their_rights() {
    let (t, _) = panel().await;
    t.p.user("vize", Role::Admin);
    let live = t.p.state.servers.get("mc");
    let before = crate::servers::tests::spec_of(&t.p.state, "mc");
    let revoked = ("DELETE FROM access; UPDATE users SET role = 'user' WHERE name = 'vize'", (MISSING, json!({"error": "Server nicht gefunden"})));
    // Neues Passwort durch einen Admin: Die Rechte bleiben, die Sitzung ist weg
    let ended = ("DELETE FROM sessions WHERE user IN ('kim', 'vize')", (StatusCode::UNAUTHORIZED, json!({"error": "Bitte anmelden"})));
    let mut wrong = Vec::new();
    for (sql, want) in [ended, revoked] {
        if !wrong.is_empty() { break; }
        for (who, path, body) in [("kim", "save", json!({"path": "a.txt", "text": "x"})), ("kim", "config", json!({"motd": "x"})), ("kim", "players", json!({"list": "banned", "name": "kim", "remove": true})),
            ("kim", "mods", json!({"id": "x"})), ("vize", "command", json!({"cmd": "id"})), ("vize", "port", json!({"port": "25599", "ram": "2"})), ("vize", "delete", json!({}))] {
            t.p.grant("kim", "mc", "files config players mods");
            t.p.state.db.lock().execute("UPDATE users SET role = 'admin' WHERE name = 'vize'", []).unwrap();
            let (cookie, busy) = (t.p.session(who), live.files.lock().await);
            let (got, ()) = tokio::join!(call(&t.p, &cookie, "POST", path, &body), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                t.p.state.db.lock().execute_batch(sql).unwrap();
                drop(busy);
            });
            if got != want { wrong.push(format!("{path}: {} {}", got.0, got.1)); if path == "delete" { break; } }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
    assert!(!t.p.state.config.data.join("servers/mc/a.txt").exists());
    assert_eq!(crate::servers::tests::spec_of(&t.p.state, "mc"), before);
}

/// Was Mods lädt oder auswählt, verlangt neben `config` auch `mods`: gestoppt, laufend, beim Laden und nach dem Warten.
#[tokio::test]
async fn config_fields_for_mods_need_mods() {
    let (t, kim) = panel().await;
    let ark = json!({"name": "ark", "type": "steam", "game": "ark", "appid": 5, "port": "25841", "cmd": "./srv TheIsland?listen -Port={PORT}"});
    assert_eq!(t.p.post("/api/servers", &t.chef, ark).await.0, OK);
    let state = async |want: &str| {
        for _ in 0..300 { if t.p.get("/api/servers/ark/log", &t.chef).await.1["state"] == want { return; } tokio::time::sleep(Duration::from_millis(20)).await; }
        panic!("{want} nicht erreicht");
    };
    state("stopped").await;
    let save = async |body: Value| t.p.post("/api/servers/ark/config", &kim, body).await;
    let value = async |key: &str| { let c = t.p.get("/api/servers/ark/config", &t.chef).await.1; c.as_array().unwrap().iter().find(|f| f["key"] == key).unwrap()["value"].clone() };
    let refused = |label: &str| (DENIED, json!({"error": format!("{label}: Dafür brauchst du das Recht „Mods und Plugins installieren“. Gespeichert wurde nichts")}));
    let saved = |restart: bool| (OK, json!({"restart": restart}));
    let live = t.p.state.servers.get("ark");

    for phase in ["stopped", "loading", "running"] {
        let busy = (phase == "loading").then(|| live.reserve(crate::model::State::Installing).unwrap());
        if phase == "running" { t.p.post("/api/servers/ark/start", &t.chef, json!({})).await; state("running").await; }
        let restart = phase == "running";
        t.p.grant("kim", "ark", "config mods");
        assert_eq!(save(json!({"ActiveMods": "7", "SessionName": phase})).await, saved(restart), "{phase}");
        t.p.grant("kim", "ark", "config");
        for body in [json!({"ActiveMods": "1"}), json!({"ActiveMods": 1}), json!({"ActiveMods": ""}), json!({"SessionName": "neu", "ActiveMods": "7,8"})] { assert_eq!(save(body.clone()).await, refused("Mods"), "{phase} {body}"); }
        for map in ["/Game/Mods/123/Karte", "Karte"] { assert_eq!(save(json!({"map": map, "SessionName": "neu"})).await, refused("Karte"), "{phase} {map}"); }
        assert_eq!((value("ActiveMods").await, value("SessionName").await, value("map").await), (json!("7"), json!(phase), json!("TheIsland")), "{phase}: nichts gespeichert");
        // Unverändert mitgeschickt stört nicht, Karten des Spiels sind frei
        assert_eq!(save(json!({"ActiveMods": "7", "SessionName": "frei", "map": "Ragnarok"})).await, saved(restart), "{phase}");
        assert_eq!(save(json!({"map": "TheIsland"})).await.0, OK);
        t.p.grant("kim", "ark", "mods");
        assert_eq!(save(json!({"ActiveMods": "1"})).await, (DENIED, json!({"error": NO_RIGHT})), "mods allein öffnet die Config nicht");
        drop(busy);
        if phase == "running" { t.p.post("/api/servers/ark/kill", &t.chef, json!({})).await; }
        state("stopped").await;
    }

    // Das Recht verschwindet, während die Anfrage auf eine der beiden Sperren wartet
    for loading in [false, true] {
        t.p.grant("kim", "ark", "config mods");
        let _busy = loading.then(|| live.reserve(crate::model::State::Installing).unwrap());
        let files = if loading { None } else { Some(live.files.lock().await) };
        let notes = if loading { Some(live.notes.lock().await) } else { None };
        let (got, ()) = tokio::join!(save(json!({"ActiveMods": "9"})), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            t.p.grant("kim", "ark", "config");
            drop((files, notes));
        });
        assert_eq!(got, refused("Mods"), "loading: {loading}");
    }
    assert_eq!(value("ActiveMods").await, json!("7"));
    assert!(t.p.audit().iter().any(|a| a.0 == "kim" && a.2 == refused("Mods").1["error"].as_str().unwrap()), "steht im Protokoll");
}
