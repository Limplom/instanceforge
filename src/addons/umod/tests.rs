use super::*;
use crate::{archive::tests::zip, fetch::testing::internet, servers::tests::Test};
use axum::{Json, Router, extract::{Path as At, RawQuery}, routing::get};
use sha2::Sha256;
use std::sync::Arc;

/// Nachbau von uMod und GitHub: Plugins mit Version und Quelltext, ein Oxide mit Version und Build.
#[derive(Clone, Default)]
struct Net { plugins: Arc<Mutex<BTreeMap<String, (String, String)>>>, oxide: Arc<Mutex<(String, u8)>>, asked: Arc<Mutex<Vec<String>>> }

/// Etwas, das für `build` wie eine DLL aussieht.
fn dll(build: u8, text: &str) -> Vec<u8> { [b"MZ....BSJB", 36u32.to_le_bytes().as_slice(), &16u32.to_le_bytes(), b"#GUID\0\0\0", &[0; 16], &[build; 16], text.as_bytes()].concat() }
fn oxide(version: &str, build: u8) -> Vec<u8> {
    let (game, core) = (dll(build, &format!("Oxide.Core\0{version}")), format!("core {version}"));
    let at = |n: &str| format!("{MANAGED}{n}");
    zip(&[(&at("Assembly-CSharp.dll"), &game), (&at("Oxide.Core.dll"), core.as_bytes()), (&at("Facepunch.Console.dll"), b"umgebaut"), (&at("x64/lib.so"), b"so"), ("../fremd".trim_start_matches("../"), b"x")])
}

impl Net {
    fn add(&self, name: &str, version: &str, head: &str) {
        self.plugins.lock().unwrap().insert(name.into(), (version.into(), format!("{head}\nnamespace Oxide.Plugins {{ class {name} : RustPlugin {{}} }} // {version}\n// Requires: Spaeter")));
    }
    fn json(&self, name: &str) -> Option<Value> {
        let (version, source) = self.plugins.lock().unwrap().get(name)?.clone();
        Some(json!({"name": name, "title": format!("Titel {name}"), "author": "A", "icon_url": "https://bild/x.png", "url": format!("https://umod.org/plugins/{name}"), "description": "Text", "downloads": 7,
            "distribution": "download", "games_detail": [{"slug": if name == "Hurtworld" { "hurtworld" } else { "rust" }}], "latest_release_version": version, "latest_release_version_checksum": sha1(source.as_bytes())}))
    }
}

struct World { t: Test, net: Net, root: PathBuf }
async fn world() -> World {
    let net = Net::default();
    *net.oxide.lock().unwrap() = ("2.0.1".into(), 1);
    net.add("Lib", "1.0.0", "");
    net.add("Mod", "1.0.0", "\u{feff}// Requires: Lib\n//Requires: Fehlt.cs\n// Reference: Foo");
    net.add("Hurtworld", "1.0.0", "");
    let (file, search, api, down) = (net.clone(), net.clone(), net.clone(), net.clone());
    internet(Router::new()
        .route("/umod.org/plugins/search.json", get(async move |RawQuery(q): RawQuery| { search.asked.lock().unwrap().push(q.unwrap()); Json(json!({"data": [search.json("Lib"), search.json("Hurtworld")], "last_page": 3, "total": 25})) }))
        .route("/umod.org/plugins/{file}", get(async move |At(f): At<String>| match f.rsplit_once('.').unwrap() {
            (n, "json") => file.json(n).map(|j| j.to_string()).ok_or(StatusCode::NOT_FOUND),
            (n, _) => file.plugins.lock().unwrap().get(n).map(|p| p.1.clone()).ok_or(StatusCode::NOT_FOUND),
        }))
        .route("/api.github.com/repos/OxideMod/Oxide.Rust/releases/latest", get(async move || {
            let (v, build) = api.oxide.lock().unwrap().clone();
            if v.is_empty() { return Err(StatusCode::INTERNAL_SERVER_ERROR); }
            Ok(Json(json!({"tag_name": v, "assets": [{"name": "Oxide.Rust.zip", "digest": "sha256:00"}, {"name": OXIDE_ZIP, "digest": format!("sha256:{}", hex(&Sha256::digest(oxide(&v, build))))}]})))
        }))
        .route("/github.com/OxideMod/Oxide.Rust/releases/download/{v}/Oxide.Rust-linux.zip", get(async move |At(v): At<String>| oxide(&v, down.oxide.lock().unwrap().1)))).await;
    let t = Test::new().await;
    let spec = json!({"name": "mc", "type": "steam", "game": "rust", "appid": 5, "cmd": "./x", "port": 25565, "ram": null, "cores": null, "autoupdate": false}).to_string();
    t.p.state.db.lock().execute("UPDATE servers SET spec = ?1 WHERE name = 'mc'", [spec]).unwrap();
    let root = t.p.state.config.data.join("servers/mc");
    let w = World { t, net, root };
    w.game(1);
    w
}

impl World {
    /// Spieldateien wie frisch von Steam.
    fn game(&self, build: u8) {
        self.write("Assembly-CSharp.dll", &dll(build, "original"));
        self.write("Facepunch.Console.dll", b"original");
    }
    fn write(&self, name: &str, data: &[u8]) { let p = self.root.join(MANAGED); std::fs::create_dir_all(&p).unwrap(); std::fs::write(p.join(name), data).unwrap(); }
    fn read(&self, name: &str) -> String { std::fs::read(self.root.join(MANAGED).join(name)).map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default() }
    fn has_oxide(&self) -> bool { self.read("Assembly-CSharp.dll").contains("Oxide.Core") && self.read("Oxide.Core.dll").starts_with("core") && self.read("Facepunch.Console.dll") == "umgebaut" }
    fn vanilla(&self) -> bool { self.read("Assembly-CSharp.dll").ends_with("original") && self.read("Facepunch.Console.dll") == "original" && !self.root.join(MANAGED).join("Oxide.Core.dll").exists() && !self.root.join(MANAGED).join("x64").exists() }
    fn plugins(&self) -> Vec<String> { let mut l: Vec<_> = std::fs::read_dir(self.root.join(PLUGINS)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); l.sort(); l }
    async fn send(&self, body: Value) -> (u16, Value) { let (c, j) = self.t.p.post("/api/servers/mc/addons", &self.t.chef, body).await; (c.as_u16(), j) }
    async fn add(&self, id: &str) -> (u16, Value) { self.send(json!({"do": "add", "id": id})).await }
    async fn remove(&self, id: &str) -> (u16, Value) { self.send(json!({"do": "remove", "id": id})).await }
    async fn list(&self) -> Vec<Value> { self.t.p.get("/api/servers/mc/addons", &self.t.chef).await.1["items"].as_array().unwrap().clone() }
    async fn start(&self) { assert_eq!(self.t.act("start", json!({})).await, StatusCode::OK); self.t.wait("running").await; }
    async fn stop(&self) { assert_eq!(self.t.act("stop", json!({})).await, StatusCode::OK); self.t.wait("stopped").await; }
    /// Als wäre Zeit vergangen.
    fn forget(&self) { ANSWERS.lock().unwrap().retain(|k, _| k.0 != self.t.p.state.config.data); }
}

#[test]
fn sources() {
    assert_eq!(requires("\u{feff}// Requires: B\r\n//requires:A.cs\r\n// Requires: ../x\n// Requires: A B\n// Requires\nusing X;\nnamespace Y\n// Requires: C".as_bytes()), ["A", "B"]);
    assert_eq!(build(&dll(7, "")), Some([7; 16].as_slice()));
    for bad in [b"".as_slice(), b"BSJB", b"BSJB#GUID\0\0\0", b"BSJB\xff\xff\xff\xff....#GUID\0\0\0"] { assert_eq!(build(bad), None); }
    for (n, ok) in [("Kits", true), ("A_1", true), ("1A", false), ("a/b", false), ("a.b", false), ("", false), ("ä", false)] { assert_eq!(valid(n), ok, "{n}"); }
}

#[tokio::test]
async fn installs_updates_and_removes() {
    let w = world().await;
    assert!(w.list().await.is_empty());
    for (id, code) in [("../x", 400), ("Nichts", 404), ("Hurtworld", 404), ("lib", 404)] { assert_eq!(w.add(id).await.0, code, "{id}"); }
    assert!(w.vanilla());
    assert_eq!(w.add("Mod").await, (200, json!({"restart": false, "missing": ["Fehlt"]})));
    assert!(w.has_oxide() && !w.root.join("fremd").exists());
    assert_eq!(w.plugins(), ["Lib.cs", "Mod.cs"]);
    let l = w.list().await;
    assert_eq!((&l[0]["id"], &l[0]["version"], &l[0]["missing"], &l[0]["update"]), (&json!(OXIDE), &json!("2.0.1"), &json!(false), &json!(false)));
    assert_eq!(l[2], json!({"id": "Mod", "title": "Titel Mod", "icon": "https://bild/x.png", "author": "A", "url": "https://umod.org/plugins/Mod", "version": "1.0.0", "update": false, "missing": false, "needs": ["Fehlt"], "note": "", "parts": []}));
    assert_eq!(w.remove(OXIDE).await, (409, json!({"error": "Oxide wird noch gebraucht von: Lib, Mod"})));
    assert_eq!(w.remove("Lib").await, (409, json!({"error": "Lib wird noch gebraucht von: Mod"})));

    let logs = w.root.join(LOGS);
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("oxide_2026-01-01.txt"), "17:00 [Error] Error while compiling Lib: alt").unwrap();
    std::fs::write(logs.join("oxide_2026-01-02.txt"), "17:00 [Error] Error while compiling Lib: x\n17:01 [Error] Error while compiling Mod: a: b\n17:02 [Info] Lib, A and B were compiled successfully in 5ms").unwrap();
    let l = w.list().await;
    assert_eq!((&l[1]["note"], &l[2]["note"]), (&json!(""), &json!("Oxide kann dieses Plugin nicht laden, es passt wohl nicht zu dieser Fassung von Rust: a: b")));

    w.net.add("Mod", "1.1.0", "// Requires: Lib");
    *w.net.oxide.lock().unwrap() = ("2.0.2".into(), 1);
    assert_eq!(w.list().await[2]["update"], false); // uMod wird nicht jedes Mal gefragt
    w.forget();
    let l = w.list().await;
    assert_eq!((&l[0]["update"], &l[1]["update"], &l[2]["update"]), (&json!(true), &json!(false), &json!(true)));
    assert_eq!(w.send(json!({"do": "update"})).await, (200, json!({"restart": false, "missing": []})));
    let l = w.list().await;
    assert_eq!((&l[0]["version"], &l[2]["version"], &l[2]["update"]), (&json!("2.0.2"), &json!("1.1.0"), &json!(false)));
    assert!(w.has_oxide() && w.read("Oxide.Core.dll") == "core 2.0.2");

    assert_eq!(w.remove("Mod").await, (200, json!({"restart": false, "missing": []})));
    assert!(w.vanilla() && w.plugins().is_empty() && w.list().await.is_empty(), "alles wie vorher");
    assert!(!w.t.p.state.config.data.join("state/mc/oxide").exists());
}

#[tokio::test]
async fn while_running() {
    let w = world().await;
    w.start().await;
    // Oxide kommt erst mit dem nächsten Start
    assert_eq!(w.add("Lib").await.1["restart"], true);
    assert!(w.vanilla());
    assert_eq!(w.list().await[0]["missing"], true);
    w.stop().await;
    w.start().await;
    assert!(w.has_oxide());
    assert_eq!(w.add("Mod").await.1["restart"], false);
    assert_eq!(w.remove("Mod").await.1["restart"], false);
    assert_eq!(w.plugins(), ["Lib.cs"], "ausdrücklich gewählt");
    *w.net.oxide.lock().unwrap() = ("2.0.2".into(), 1);
    w.forget();
    assert_eq!(w.send(json!({"do": "update"})).await.1["restart"], true);
    w.stop().await;
    w.start().await;
    assert_eq!(w.read("Oxide.Core.dll"), "core 2.0.2");
    assert_eq!(w.remove("Lib").await.1["restart"], true);
    assert!(w.has_oxide());
    w.stop().await;
    w.start().await;
    assert!(w.vanilla() && w.list().await.is_empty());
}

#[tokio::test]
async fn after_an_update_of_the_game() {
    let w = world().await;
    w.add("Lib").await;
    // Dateien neu geladen, gleicher Build
    w.game(1);
    w.write("Oxide.References.dll.config", b"x");
    assert_eq!(w.list().await[0]["missing"], true);
    w.start().await;
    assert!(w.has_oxide() && w.t.p.state.config.data.join("oxide/2.0.1.zip").is_file());
    w.stop().await;
    // Neuer Build, für den es noch kein Oxide gibt: keine Mischung aus alt und neu
    w.write("Assembly-CSharp.dll", &dll(2, "original"));
    w.start().await;
    assert!(w.vanilla() && w.read("Oxide.References.dll.config").is_empty());
    let l = w.list().await;
    assert!(l[0]["note"].as_str().unwrap().starts_with("Für diese Fassung von Rust gibt es noch kein passendes Oxide"));
    assert_eq!((l[0]["missing"].as_bool(), w.plugins()), (Some(true), vec!["Lib.cs".to_owned()]));
    w.stop().await;
    *w.net.oxide.lock().unwrap() = ("2.0.3".into(), 2);
    w.forget();
    w.start().await;
    assert!(w.has_oxide());
    assert_eq!((&w.list().await[0]["version"], &w.list().await[0]["note"]), (&json!("2.0.3"), &json!("")));
    w.stop().await;
    // GitHub gestört: Was da ist, läuft weiter
    w.net.oxide.lock().unwrap().0.clear();
    w.forget();
    w.start().await;
    assert!(w.has_oxide());
    w.stop().await;
    w.remove("Lib").await;
    assert!(w.vanilla() && w.read("Assembly-CSharp.dll").contains(&"\u{2}".repeat(16)), "Original des neuen Builds");
}

#[tokio::test]
async fn leaves_what_is_not_its_own() {
    let w = world().await;
    // Oxide und ein Plugin von Hand
    w.write("Assembly-CSharp.dll", &dll(1, "Oxide.Core\0alt"));
    std::fs::create_dir_all(w.root.join(PLUGINS)).unwrap();
    std::fs::write(w.root.join(file("Lib")), "meins").unwrap();
    w.start().await;
    assert!(w.list().await.is_empty() && w.read("Assembly-CSharp.dll").ends_with("alt"));
    w.stop().await;
    w.add("Mod").await;
    assert_eq!(std::fs::read_to_string(w.root.join(file("Lib"))).unwrap(), "meins");
    assert!(w.has_oxide());
    w.remove("Mod").await;
    std::fs::remove_file(w.root.join(file("Lib"))).unwrap();
    w.start().await;
    assert!(w.has_oxide(), "ohne Originale bleibt Oxide");
}

#[tokio::test]
async fn searches() {
    let w = world().await;
    let j = w.t.p.get("/api/servers/mc/addons/search?q=a%26b&offset=10", &w.t.chef).await.1;
    assert_eq!(j, json!({"hits": [{"id": "Lib", "title": "Titel Lib", "icon": "https://bild/x.png", "author": "A", "url": "https://umod.org/plugins/Lib", "desc": "Text", "downloads": 7}], "total": 25, "next": 20}));
    assert_eq!(w.net.asked.lock().unwrap()[0], "query=a%26b&page=2&sort=downloads&sortdir=desc&categories%5B%5D=rust");
}
