use super::*;
use crate::{archive::tests::zip, auth::testing::Panel, fetch::testing::internet, model::Role};
use axum::{Router, routing::get};
use std::{io::Write, path::PathBuf, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::{Duration, SystemTime}};

type Files = Vec<(&'static str, &'static str)>;

struct World { p: Panel, chef: String, root: PathBuf, net: Net }

/// Nachbau von Thunderstore. Was `packages` enthält, steht im Verzeichnis, `zips` sind die Dateien dazu.
#[derive(Clone, Default)]
struct Net { packages: Arc<Mutex<Vec<Value>>>, zips: Arc<Mutex<HashMap<String, Vec<u8>>>>, lists: Arc<AtomicUsize>, down: Arc<Mutex<bool>> }

impl Net {
    fn raw(&self, id: &str, version: &str, needs: &[&str], data: Vec<u8>) {
        let mut all = self.packages.lock().unwrap();
        let old = all.iter().position(|p| p["full_name"] == id).map(|i| all.remove(i));
        let mut versions = vec![json!({"version_number": version, "description": "Text", "icon": format!("https://ccdn.thunderstore.io/{id}.png"), "dependencies": needs, "downloads": 5, "file_size": data.len()})];
        versions.extend(old.and_then(|o| o["versions"].as_array().cloned()).unwrap_or_default());
        all.push(json!({"full_name": id, "is_deprecated": false, "has_nsfw_content": false, "categories": ["Mods"], "versions": versions, "neu": {"x": [1]}}));
        self.zips.lock().unwrap().insert(format!("{id}-{version}"), data);
    }
    fn add(&self, id: &str, version: &str, needs: &[&str], files: Files) {
        self.raw(id, version, needs, zip(&files.iter().map(|(n, d)| (*n, d.as_bytes())).collect::<Vec<_>>()));
    }
    fn set(&self, id: &str, key: &str, value: Value) { self.packages.lock().unwrap().iter_mut().find(|p| p["full_name"] == id).unwrap()[key] = value; }
}

async fn world() -> World {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.state.db.lock().execute("INSERT INTO servers (name, spec) VALUES ('s', ?1)", [json!({"name": "s", "type": "steam", "game": "valheim", "port": 2456, "ram": 2, "cores": null, "cmd": "./x"}).to_string()]).unwrap();
    let root = p.state.config.data.join("servers/s");
    std::fs::create_dir_all(&root).unwrap();
    let net = Net::default();
    net.add(PACK, "5.4.1", &[], vec![("README.md", "r"), ("BepInExPack_Valheim/doorstop_libs/libdoorstop_x64.so", "so"), ("BepInExPack_Valheim/BepInEx/core/BepInEx.Preloader.dll", "core"), ("BepInExPack_Valheim/BepInEx/config/BepInEx.cfg", "standard")]);
    net.add("A-Lib", "1.0.0", &["denikson-BepInExPack_Valheim-5.0.0"], vec![("plugins/Lib.dll", "lib1"), ("manifest.json", "{}")]);
    net.add("B-Mod", "1.0.0", &["A-Lib-0.9.0"], vec![("Mod.dll", "mod1"), ("BepInEx/config/mod.cfg", "standard"), ("Texte/de.json", "de")]);
    let (list, files) = (net.clone(), net.clone());
    internet(Router::new()
        .route("/thunderstore.io/c/valheim/api/v1/package/", get(move || async move {
            list.lists.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(20)).await;
            if *list.down.lock().unwrap() { return Err(StatusCode::NOT_FOUND); }
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(&serde_json::to_vec(&*list.packages.lock().unwrap()).unwrap()).unwrap();
            Ok(gz.finish().unwrap())
        }))
        .route("/thunderstore.io/package/download/{author}/{name}/{version}/", get(async move |axum::extract::Path((a, n, v)): axum::extract::Path<(String, String, String)>| {
            files.zips.lock().unwrap().get(&format!("{a}-{n}-{v}")).cloned().ok_or(StatusCode::NOT_FOUND)
        }))).await;
    World { chef: p.session("chef"), p, root, net }
}

impl World {
    async fn run(&self, body: Value) -> (u16, Value) {
        let (c, j) = self.p.post("/api/servers/s/addons", &self.chef, body).await;
        (c.as_u16(), j)
    }
    async fn add(&self, id: &str) -> (u16, Value) { self.run(json!({"do": "add", "id": id})).await }
    async fn remove(&self, id: &str) -> (u16, Value) { self.run(json!({"do": "remove", "id": id})).await }
    async fn list(&self) -> Vec<Value> { self.p.get("/api/servers/s/addons", &self.chef).await.1["items"].as_array().unwrap().clone() }
    async fn ids(&self) -> Vec<String> { self.list().await.iter().map(|i| i["id"].as_str().unwrap().to_owned()).collect() }
    async fn search(&self, q: &str) -> Value { self.p.get(&format!("/api/servers/s/addons/search?{q}"), &self.chef).await.1 }
    fn read(&self, path: &str) -> Option<String> { std::fs::read_to_string(self.root.join(path)).ok() }
    fn write(&self, path: &str, data: &str) {
        std::fs::create_dir_all(self.root.join(path).parent().unwrap()).unwrap();
        std::fs::write(self.root.join(path), data).unwrap();
    }
    /// Das Verzeichnis neu abrufen lassen, als wäre das Panel neu gestartet und die Zeit vergangen.
    fn expire(&self) {
        index::forget(&self.p.state);
        let f = self.p.state.config.data.join("thunderstore/valheim.json.gz");
        std::fs::File::options().write(true).open(f).unwrap().set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap();
    }
    /// Alle Dateien im Serverordner.
    fn files(&self) -> Vec<String> {
        let mut all = Vec::new();
        ServerDir::open(&self.root).unwrap().walk(".", &mut |p, n| { if !matches!(n, Node::Dir) { all.push(p.strip_prefix(".").unwrap().to_string_lossy().into_owned()); } Ok(()) }).unwrap();
        all.sort();
        all
    }
}

#[tokio::test]
async fn installs_and_removes() {
    let w = world().await;
    assert!(w.list().await.is_empty());
    assert_eq!(w.net.lists.load(Ordering::Relaxed), 0);
    w.write("BepInEx/config/mod.cfg", "meins");
    assert_eq!(w.add("B-Mod").await, (200, json!({"restart": false, "missing": []})));
    assert_eq!(w.files(), [
        "BepInEx/config/BepInEx.cfg", "BepInEx/config/mod.cfg", "BepInEx/core/BepInEx.Preloader.dll", "BepInEx/plugins/A-Lib/Lib.dll", "BepInEx/plugins/A-Lib/manifest.json",
        "BepInEx/plugins/B-Mod/Mod.dll", "BepInEx/plugins/B-Mod/de.json", "doorstop_libs/libdoorstop_x64.so",
    ]);
    assert_eq!(w.read("BepInEx/config/mod.cfg").unwrap(), "meins");
    let items = w.list().await;
    assert_eq!(items[2], json!({"id": "B-Mod", "title": "Mod", "icon": "https://ccdn.thunderstore.io/B-Mod.png", "author": "B", "url": "https://thunderstore.io/c/valheim/p/B/Mod/",
        "version": "1.0.0", "update": false, "missing": false, "needs": [], "note": "", "parts": []}));
    assert_eq!(w.p.audit().last().unwrap(), &("chef".into(), "Mod installiert: B-Mod".into(), "".into()));

    assert_eq!(w.remove("A-Lib").await, (409, json!({"error": "Lib wird noch gebraucht von: Mod"})));
    assert_eq!(w.remove(PACK).await, (409, json!({"error": "BepInExPack Valheim wird noch gebraucht von: Lib, Mod"})));
    assert_eq!(w.remove("C-Fehlt").await.0, 404);
    std::fs::remove_file(w.root.join("BepInEx/plugins/B-Mod/Mod.dll")).unwrap();
    assert_eq!(w.list().await[2]["missing"], true);
    w.write("BepInEx/plugins/B-Mod/eigenes.txt", "x");
    assert_eq!(w.remove("B-Mod").await, (200, json!({"restart": false, "missing": []})));
    // Die Abhängigkeit und BepInEx gehen mit, Configs und Eigenes bleiben
    assert_eq!(w.files(), ["BepInEx/config/BepInEx.cfg", "BepInEx/config/mod.cfg", "BepInEx/plugins/B-Mod/eigenes.txt"]);
    assert!(!w.root.join("doorstop_libs").exists() && !w.root.join("BepInEx/plugins/A-Lib").exists());
    assert!(w.list().await.is_empty());
}

#[tokio::test]
async fn keeps_what_is_used() {
    let w = world().await;
    for id in ["A-Lib", "B-Mod"] { assert_eq!(w.add(id).await.0, 200); }
    assert_eq!(w.remove("B-Mod").await.0, 200);
    assert_eq!(w.ids().await, [PACK, "A-Lib"]); // ausdrücklich gewählt
    // Von Hand hochgeladene Mods brauchen BepInEx weiter
    w.write("BepInEx/plugins/Eigene.dll", "x");
    assert_eq!(w.remove("A-Lib").await.0, 200);
    assert_eq!(w.ids().await, [PACK]);
    assert_eq!(w.remove(PACK).await.0, 409);
    std::fs::remove_file(w.root.join("BepInEx/plugins/Eigene.dll")).unwrap();
    assert_eq!(w.remove(PACK).await.0, 200);
    assert!(w.list().await.is_empty() && !w.root.join("BepInEx/core").exists());
    // Ausdrücklich gewählt bleibt BepInEx auch ohne Mods
    for id in [PACK, "A-Lib"] { assert_eq!(w.add(id).await.0, 200); }
    assert_eq!(w.remove("A-Lib").await.0, 200);
    assert_eq!(w.ids().await, [PACK]);
}

#[tokio::test]
async fn updates() {
    let w = world().await;
    assert_eq!(w.run(json!({"do": "update"})).await, (200, json!({"restart": false, "missing": []})));
    assert!(w.files().is_empty());
    assert_eq!(w.add("B-Mod").await.0, 200);
    for f in ["BepInEx/config/mod.cfg", "BepInEx/config/BepInEx.cfg", "BepInEx/plugins/B-Mod/eigenes.dll"] { w.write(f, "meins"); }
    w.net.add("B-Mod", "1.10.0", &["C-Neu-1.0.0"], vec![("New.dll", "mod2"), ("config/mod.cfg", "neu"), ("config/zwei.cfg", "zwei")]);
    w.net.add("C-Neu", "1.0.0", &[], vec![("Neu.dll", "neu")]);
    w.net.add(PACK, "5.4.2", &[], vec![("BepInExPack_Valheim/BepInEx/core/BepInEx.Preloader.dll", "core2"), ("BepInExPack_Valheim/BepInEx/config/BepInEx.cfg", "neu")]);
    w.expire();
    w.search("").await; // alte Fassung aus dem Ordner, die neue folgt
    let updates = async || w.list().await.iter().map(|i| i["update"].as_bool().unwrap()).collect::<Vec<_>>();
    for _ in 0..100 { if updates().await[0] { break; } tokio::time::sleep(Duration::from_millis(10)).await; }
    assert_eq!(updates().await, [true, false, true]);
    assert_eq!(w.run(json!({"do": "update"})).await, (200, json!({"restart": false, "missing": []})));
    assert_eq!(w.files(), [
        "BepInEx/config/BepInEx.cfg", "BepInEx/config/mod.cfg", "BepInEx/config/zwei.cfg", "BepInEx/core/BepInEx.Preloader.dll",
        "BepInEx/plugins/B-Mod/New.dll", "BepInEx/plugins/B-Mod/eigenes.dll", "BepInEx/plugins/C-Neu/Neu.dll",
    ]); // A-Lib braucht niemand mehr
    for f in ["BepInEx/config/mod.cfg", "BepInEx/config/BepInEx.cfg", "BepInEx/plugins/B-Mod/eigenes.dll"] { assert_eq!(w.read(f).unwrap(), "meins"); }
    assert_eq!(w.read("BepInEx/core/BepInEx.Preloader.dll").unwrap(), "core2");
    assert_eq!(updates().await, [false; 3]);
}

#[tokio::test]
async fn circles_and_gaps() {
    let w = world().await;
    w.net.add("K-Eins", "1.0.0", &["K-Zwei-1.0.0", "ebkr-r2modman-3.0.0"], vec![("Eins.dll", "1")]);
    w.net.add("K-Zwei", "1.0.0", &["K-Eins-1.0.0", "Weg-Alte_Mod-1.0.0"], vec![("Zwei.dll", "2")]);
    assert_eq!(w.add("K-Eins").await, (200, json!({"restart": false, "missing": ["Alte Mod"]})));
    let items = w.list().await;
    assert_eq!((&items[1]["needs"], &items[2]["needs"]), (&json!([]), &json!(["Alte Mod"])));
    assert_eq!(w.remove("K-Eins").await.0, 200);
    assert!(w.list().await.is_empty());
    for id in ["K-Eins", "K-Zwei"] { assert_eq!(w.add(id).await.0, 200); }
    assert_eq!(w.remove("K-Zwei").await.0, 409);
}

#[tokio::test]
async fn big_modpack() {
    let w = world().await;
    let ids: Vec<String> = (0..300).map(|i| format!("M-Teil{i}")).collect();
    for id in &ids { w.net.add(id, "1.0.0", &[], vec![("a.dll", "a"), ("plugins/x/b.dll", "b")]); }
    let needs: Vec<String> = ids.iter().map(|i| format!("{i}-1.0.0")).collect();
    w.net.add("M-Pack", "1.0.0", &needs.iter().map(String::as_str).collect::<Vec<_>>(), vec![("manifest.json", "{}")]);
    w.write(".instanceforge-mods/rest/x", "von einem Absturz");
    assert_eq!(w.add("M-Pack").await, (200, json!({"restart": false, "missing": []})));
    assert_eq!((w.list().await.len(), w.files().len()), (302, 604));
    assert!(!w.root.join(STAGE).exists());
    assert_eq!(w.remove("M-Pack").await.0, 200);
    assert_eq!(w.files(), ["BepInEx/config/BepInEx.cfg"]);
}

#[tokio::test]
async fn failures_change_nothing() {
    let w = world().await;
    assert_eq!(w.add("A-Lib").await.0, 200);
    let before = w.files();
    let broken = { let mut z = zip(&[("x.dll", &[7; 5000])]); let n = z.len(); z[40..60].fill(0xff); z.truncate(n); z };
    for (id, data) in [("X-Pfad", zip(&[("ok.dll", b"x"), ("../../boese.dll", b"x")])), ("X-Absolut", zip(&[("/etc/x", b"x")])), ("X-Fenster", zip(&[("plugins\\..\\..\\..\\x.dll", b"x")])), ("X-Muell", b"kein Zip".to_vec()), ("X-Kaputt", broken)] {
        w.net.raw(id, "1.0.0", &["B-Mod-1.0.0"], data);
    }
    w.net.add("X-Kurz", "1.0.0", &[], vec![("x.dll", "x")]);
    w.net.zips.lock().unwrap().get_mut("X-Kurz-1.0.0").unwrap().push(0);
    w.net.add("X-Weg", "1.0.0", &[], vec![]);
    w.net.zips.lock().unwrap().remove("X-Weg-1.0.0");
    w.expire();
    for (id, code, text) in [
        ("X-Pfad", 400, "Pfad: Ungültiger Pfad im Archiv: ../../boese.dll"), ("X-Absolut", 400, "Absolut: Ungültiger Pfad im Archiv: /etc/x"), ("X-Fenster", 400, "Fenster: Ungültiger Pfad im Archiv"),
        ("X-Muell", 400, "Muell: Das Archiv ist beschädigt"), ("X-Kaputt", 400, "Kaputt: Das Archiv ist beschädigt"), ("X-Kurz", 502, "Kurz: Die geladene Datei ist unvollständig"),
        ("X-Weg", 502, "Weg: thunderstore.io antwortet mit Fehler 404"), ("X-Fehlt", 404, "Diese Mod gibt es auf Thunderstore nicht"), ("ebkr-r2modman", 400, "Das ist ein Programm"),
        ("../x", 400, "Unbekannte Mod"), ("a-b/c", 400, "Unbekannte Mod"), ("-", 400, "Unbekannte Mod"), ("ab", 400, "Unbekannte Mod"), ("", 400, "Unbekannte Mod"), ("a-b?x", 400, "Unbekannte Mod"),
    ] {
        let (c, j) = w.add(id).await;
        assert!(c == code && j["error"].as_str().unwrap().starts_with(text), "{id}: {c} {j}");
        assert_eq!(w.files(), before, "{id}");
    }
    assert_eq!(w.ids().await, [PACK, "A-Lib"]);
    assert_eq!(std::fs::read_dir(w.p.state.config.data.join("state/s")).unwrap().count(), 1);
    assert_eq!(w.run(json!({"do": "parts", "id": "A-Lib", "on": []})).await.0, 400);
    // Ein Verweis nach draußen wird nicht verfolgt
    let out = w.p.state.config.data.join("draussen");
    std::fs::create_dir(&out).unwrap();
    std::os::unix::fs::symlink(&out, w.root.join("BepInEx/plugins/B-Mod")).unwrap();
    assert_eq!(w.add("B-Mod").await.0, 409);
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
}

#[tokio::test]
async fn busy_and_rights() {
    let w = world().await;
    let live = w.p.state.servers.get("s");
    for phase in [Phase::Installing, Phase::Updating, Phase::Restoring] {
        let _busy = live.reserve(phase).unwrap();
        assert_eq!(w.add("B-Mod").await, (409, json!({"error": "Server arbeitet gerade"})));
    }
    let _on = live.reserve(Phase::Running).unwrap();
    assert_eq!(w.add("B-Mod").await, (200, json!({"restart": true, "missing": []})));
    w.p.user("lena", Role::User);
    w.p.grant("lena", "s", "start stop");
    let lena = w.p.session("lena");
    assert_eq!(w.p.post("/api/servers/s/addons", &lena, json!({"do": "add", "id": "B-Mod"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(w.p.get("/api/servers/s/addons/search", &lena).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn searching() {
    let w = world().await;
    for (id, downloads) in [("V-Epic_Loot", 10), ("V-Loot_Helfer", 900), ("V-Client", 800), ("V-Beides", 700), ("V-Alt", 600), ("V-Nackt", 500), ("ebkr-r2modman", 9999), ("LVH-IT-Schnell", 1)] {
        w.net.add(id, "1.0.0", &[], vec![("a.dll", "a")]);
        w.net.set(id, "versions", json!([{"version_number": "1.0.0", "description": if id == "V-Beides" { "Mehr Loot und epic Sachen" } else { "" }, "downloads": downloads}, {"version_number": "0.9.0", "downloads": 1}]));
    }
    w.net.set("V-Client", "categories", json!(["Client-side"]));
    w.net.set("V-Beides", "categories", json!(["Client-side", "Server-side"]));
    w.net.set("V-Alt", "is_deprecated", json!(true));
    w.net.set("V-Nackt", "has_nsfw_content", json!(true));
    let ids = |j: &Value| j["hits"].as_array().unwrap().iter().map(|h| h["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    // Gleichzeitige Anfragen holen das Verzeichnis nur einmal
    let (a, b) = tokio::join!(w.search(""), w.search("q=loot"));
    assert_eq!(w.net.lists.load(Ordering::Relaxed), 1);
    assert_eq!(ids(&a), ["V-Loot_Helfer", "V-Beides", "V-Epic_Loot", "A-Lib", "B-Mod", "LVH-IT-Schnell"]);
    assert_eq!((&a["total"], &a["next"]), (&json!(6), &Value::Null));
    assert_eq!(a["hits"][1], json!({"id": "V-Beides", "title": "Beides", "icon": "", "author": "V", "url": "https://thunderstore.io/c/valheim/p/V/Beides/", "desc": "Mehr Loot und epic Sachen", "downloads": 701, "players": true}));
    assert_eq!((&a["hits"][5]["author"], &a["hits"][5]["title"]), (&json!("LVH-IT"), &json!("Schnell")));
    assert_eq!(ids(&b), ["V-Loot_Helfer", "V-Epic_Loot", "V-Beides"]);
    for q in ["q=epic%20LOOT", "q=epicloot%20"] { assert_eq!(ids(&w.search(q).await)[0], "V-Epic_Loot", "{q}"); }
    assert_eq!(ids(&w.search("q=loot%20gibtsnicht").await).len(), 0);

    for i in 0..30 { w.net.add(&format!("Z-Mod{i}"), "1.0.0", &[], vec![]); }
    w.expire();
    w.net.lists.store(0, Ordering::Relaxed);
    let j = w.search("q=mod").await;
    assert_eq!((j["total"].as_u64(), j["next"].as_u64(), ids(&j).len()), (Some(31), Some(20), 20));
    let j = w.search("q=mod&offset=20").await;
    assert_eq!((&j["next"], ids(&j).len()), (&Value::Null, 11));
    assert_eq!(ids(&w.search("offset=18446744073709551615").await).len(), 0);
    assert_eq!(w.net.lists.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn without_internet() {
    let w = world().await;
    *w.net.down.lock().unwrap() = true;
    let j = w.search("").await;
    assert_eq!(j["error"], "thunderstore.io antwortet mit Fehler 404");
    *w.net.down.lock().unwrap() = false;
    assert_eq!(w.add("B-Mod").await.0, 200);
    *w.net.down.lock().unwrap() = true;
    w.expire();
    w.net.lists.store(0, Ordering::Relaxed);
    assert_eq!(w.search("").await["total"], 2); // die alte Fassung aus dem Datenordner
    assert_eq!(w.list().await.len(), 3);
    w.search("").await;
    assert_eq!(w.net.lists.load(Ordering::Relaxed), 1);
    // Beschädigt: neu holen
    index::forget(&w.p.state);
    std::fs::write(w.p.state.config.data.join("thunderstore/valheim.json.gz"), "kaputt").unwrap();
    assert_eq!(w.list().await.len(), 3);
    *w.net.down.lock().unwrap() = false;
    index::forget(&w.p.state);
    assert_eq!(w.search("").await["total"], 2);
}

#[test]
fn where_files_go() {
    let of = |names: &[&str]| { let p = places("A-B", names.iter().copied()); names.iter().map(|n| p[*n].clone()).collect::<Vec<_>>() };
    assert_eq!(of(&["B.dll", "icon.png", "Texte/de.json", "Plugins/x/B.dll", "BepInEx/plugins/C.dll", "Mod/plugins/SFX/a.wav", "BepInEx/patchers/P.dll", "monomod/M.dll", "core/C.dll", "Config/a/b.cfg", "BepInEx/Bilder/i.png", "plugins/config/c.cfg", "plugins"]), [
        "BepInEx/plugins/A-B/B.dll", "BepInEx/plugins/A-B/icon.png", "BepInEx/plugins/A-B/de.json", "BepInEx/plugins/A-B/x/B.dll", "BepInEx/plugins/A-B/C.dll", "BepInEx/plugins/A-B/SFX/a.wav",
        "BepInEx/patchers/A-B/P.dll", "BepInEx/monomod/A-B/M.dll", "BepInEx/core/A-B/C.dll", "BepInEx/config/a/b.cfg", "BepInEx/plugins/A-B/i.png", "BepInEx/plugins/A-B/config/c.cfg", "BepInEx/plugins/A-B/plugins",
    ]);
    assert_eq!(of(&["de/t.json", "en/t.json"]), ["BepInEx/plugins/A-B/t.json", "BepInEx/plugins/A-B/en/t.json"]);
    assert!(newer("1.10.0", "1.9.9") && !newer("1.0.0", "1.0.0") && newer("0.0.1", ""));
    assert!(valid_version("5.4.2333") && !valid_version("1.0/..") && !valid_version(""));
}

#[test]
fn start() {
    let spec = |game: &str| serde_json::from_value(json!({"name": "s", "type": "steam", "game": game, "port": 2456, "ram": 2, "cores": null, "cmd": "env printenv DOORSTOP_ENABLED LD_PRELOAD"})).unwrap();
    let t = crate::files::TestDir::new();
    let run = || {
        let c = crate::steam::install::start_command(&spec("valheim")).unwrap();
        let out = std::process::Command::new(&c[0]).args(&c[1..]).current_dir(t.root()).env_remove("LD_PRELOAD").output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run(), "");
    for f in ["BepInEx/core/BepInEx.Preloader.dll", "doorstop_libs/libdoorstop_x64.so"] {
        assert_eq!(run(), "");
        std::fs::create_dir_all(t.root().join(f).parent().unwrap()).unwrap();
        std::fs::write(t.root().join(f), "").unwrap();
    }
    assert_eq!(run(), format!("1\n{}\n", t.root().join("doorstop_libs/libdoorstop_x64.so").display()));
}
