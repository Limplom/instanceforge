use crate::{auth::testing::Panel, fetch::{hex, testing::internet}, model::Role};
use axum::{Json, Router, extract::RawQuery, http::StatusCode, routing::get};
use serde_json::{Value, json};
use sha2::Digest;
use std::sync::{Arc, Mutex};

fn spec(name: &str, kind: &str) -> String { json!({"name": name, "type": kind, "game": kind, "version": "1.21.1", "port": 25565, "ram": 2, "cores": null}).to_string() }

fn panel(kind: &str) -> (Panel, String) {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.state.db.lock().execute("INSERT INTO servers (name, spec) VALUES ('s', ?1)", [spec("s", kind)]).unwrap();
    std::fs::create_dir_all(p.state.config.data.join("servers/s")).unwrap();
    let chef = p.session("chef");
    (p, chef)
}

fn version(id: &str, file: &str, content: &str, deps: Value) -> Value {
    json!([{"id": "v", "project_id": id, "version_number": "1", "dependencies": deps, "files": [
        {"url": "https://cdn.modrinth.com/quelle.jar", "filename": "quelle.jar", "primary": false, "hashes": {"sha512": "00"}},
        {"url": format!("https://cdn.modrinth.com/{id}.jar"), "filename": file, "primary": true, "hashes": {"sha512": hex(&sha2::Sha512::digest(content))}},
    ]}])
}

/// Modrinth-Nachbau. Projekte gibt es nur für Paper und Fabric. Rückgabe: alle Anfragen.
async fn modrinth() -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let need = |ids: &[&str]| Value::from(ids.iter().map(|i| json!({"project_id": i, "dependency_type": "required"})).collect::<Vec<_>>());
    let project = move |id: &'static str, reply: Value| {
        let log = log.clone();
        (format!("/api.modrinth.com/v2/project/{id}/version"), get(move |RawQuery(q): RawQuery| async move {
            let q = q.unwrap();
            let fits = !q.contains("forge");
            log.lock().unwrap().push(format!("{id}?{q}"));
            Json(if fits { reply } else { json!([]) })
        }))
    };
    let mut r = Router::new();
    for (path, m) in [
        project("haupt", version("haupt", "haupt.jar", "haupt", json!([{"project_id": "lib", "dependency_type": "required"}, {"project_id": "weg", "dependency_type": "required"},
            {"project_id": "nur-optional", "dependency_type": "optional"}, {"project_id": null, "file_name": "extern.jar", "dependency_type": "required"}]))),
        project("lib", version("lib", "lib.jar", "lib", need(&["haupt"]))),
        project("weg", json!([])),
        project("kaputt", version("kaputt", "kaputt.jar", "anderer Inhalt", json!([]))),
        project("halb", version("halb", "halb.jar", "halb", need(&["kaputt"]))),
        project("boese", version("boese", "../../server.jar", "boese", json!([]))),
    ] { r = r.route(&path, m); }
    r = r.route("/api.modrinth.com/v2/project/weg", get(async || Json(json!({"title": "Fehlende Bibliothek"}))));
    for id in ["haupt", "lib", "kaputt", "halb", "boese"] { r = r.route(&format!("/cdn.modrinth.com/{id}.jar"), get(move || async move { id })); }
    let log = asked.clone();
    r = r.route("/api.modrinth.com/v2/search", get(move |RawQuery(q): RawQuery| async move {
        log.lock().unwrap().push(q.unwrap());
        Json(json!({"total_hits": 30, "hits": [
            {"project_id": "a", "slug": "aa", "title": "A", "description": "d", "categories": ["fabric", "forge", "magic"], "server_side": "required", "downloads": 5, "author": "x"},
            {"project_id": "b", "title": "B", "description": "d", "categories": [], "server_side": "unsupported"},
            {"project_id": "c", "title": "C", "description": "d", "categories": [], "server_side": "required", "client_side": "required"},
        ]}))
    }));
    internet(r).await;
    asked
}

#[tokio::test]
async fn installs_with_dependencies() {
    for (kind, folder, other) in [("paper", "plugins", "mods"), ("fabric", "mods", "plugins")] {
        let (p, chef) = panel(kind);
        let asked = modrinth().await;
        let (code, j) = p.post("/api/servers/s/mods", &chef, json!({"id": "haupt", "title": "Haupt"})).await;
        assert_eq!((code, j), (StatusCode::OK, json!({"missing": ["extern.jar", "Fehlende Bibliothek"]})));
        let root = p.state.config.data.join("servers/s");
        assert_eq!(std::fs::read_to_string(root.join(folder).join("haupt.jar")).unwrap(), "haupt");
        assert_eq!(std::fs::read_dir(root.join(folder)).unwrap().count(), 2);
        assert!(!root.join(other).exists());
        for a in asked.lock().unwrap().iter() { assert!(a.contains(&format!("loaders=%5B%22{kind}%22%5D&game_versions=%5B%221.21.1%22%5D")), "{a}"); }
        assert_eq!(p.audit().last().unwrap(), &("chef".into(), "Mod oder Plugin installiert: Haupt".into(), "".into()));
    }
}

#[tokio::test]
async fn failures_change_nothing() {
    let (p, chef) = panel("fabric");
    modrinth().await;
    let mods = p.state.config.data.join("servers/s/mods");
    std::fs::create_dir(&mods).unwrap();
    std::fs::write(mods.join("halb.jar"), "alt").unwrap();
    for (id, code, text) in [("halb", 502, "Prüfsumme stimmt nicht"), ("boese", 502, "Modrinth liefert dazu keine passende Datei"), ("weg", 404, "Keine passende Version gefunden"), ("fehlt", 404, "Keine passende Version gefunden"), ("../x", 400, "Unbekanntes Projekt"), ("", 400, "Unbekanntes Projekt")] {
        let (c, j) = p.post("/api/servers/s/mods", &chef, json!({"id": id})).await;
        assert_eq!((c.as_u16(), j["error"].as_str().unwrap()), (code, text), "{id}");
    }
    assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 1);
    assert_eq!(std::fs::read_to_string(mods.join("halb.jar")).unwrap(), "alt");
    assert!(!p.state.config.data.join("servers/s/server.jar").exists());
}

#[tokio::test]
async fn searching() {
    let (p, chef) = panel("fabric");
    let asked = modrinth().await;
    let (_, j) = p.get("/api/servers/s/mods?q=a%26b", &chef).await;
    assert_eq!(j, json!({"total": 30, "next": 24, "hits": [{"id": "a", "slug": "aa", "title": "A", "desc": "d", "icon": null, "author": "x", "downloads": 5, "loaders": ["Fabric", "Forge"], "both": false}, {"id": "c", "slug": "c", "title": "C", "desc": "d", "icon": null, "author": "", "downloads": 0, "loaders": [], "both": true}]}));
    let q = asked.lock().unwrap()[0].clone();
    for part in ["query=a%26b", "project_type%3Amod", "categories%3Afabric", "versions%3A1.21.1", "server_side%3Aoptional", "client_side%3Aoptional%22%2C%22client_side%3Aunsupported%22%5D"] { assert!(q.contains(part), "{part} fehlt: {q}"); }
    p.get("/api/servers/s/mods?all=1", &chef).await;
    assert!(asked.lock().unwrap()[1].contains("client_side%3Aunsupported%22%2C%22server_side%3Arequired%22%5D"));
    assert_eq!(p.get("/api/servers/s/mods?q=&offset=24", &chef).await.1["next"], Value::Null);
    assert_eq!(p.get("/api/servers/s/mods?offset=x", &chef).await.0, StatusCode::BAD_REQUEST);
    let (p, chef) = panel("paper");
    assert_eq!(p.get("/api/servers/s/mods", &chef).await.1["hits"].as_array().unwrap().len(), 3);
    let q = asked.lock().unwrap().last().unwrap().clone();
    assert!(q.contains("project_type%3Aplugin") && q.contains("categories%3Apaper") && !q.contains("project_type%3Amod") && !q.contains("client_side"), "{q}");
}

#[tokio::test]
async fn rights_and_kinds() {
    let (p, chef) = panel("vanilla");
    assert_eq!(p.get("/api/servers/s/mods", &chef).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(p.post("/api/servers/s/mods", &chef, json!({"id": "haupt"})).await.0, StatusCode::BAD_REQUEST);
    p.user("lena", Role::User);
    let lena = p.session("lena");
    assert_eq!(p.post("/api/servers/s/mods", &lena, json!({"id": "haupt"})).await.0, StatusCode::NOT_FOUND);
    p.grant("lena", "s", "start stop restart console");
    assert_eq!(p.get("/api/servers/s/mods", &lena).await.0, StatusCode::FORBIDDEN);
    assert_eq!(p.post("/api/servers/s/mods", &lena, json!({"id": "haupt", "title": "X"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(p.audit().last().unwrap(), &("lena".into(), "Mod oder Plugin installiert: X".into(), "Dafür fehlt dir auf diesem Server die Berechtigung".into()));
}
