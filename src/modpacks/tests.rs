use crate::{
    archive::tests::zip,
    auth::testing::Panel,
    error::{Error, Result},
    fetch::{hex, testing::internet},
    model::{Role, ServerSpec},
};
use axum::{Json, Router, body::Body, extract::RawQuery, http::{HeaderMap, Request, StatusCode, header::{CONTENT_TYPE, COOKIE}}, routing::{get, post}};
use serde_json::{Value, json};
use sha2::Digest;
use std::{cell::Cell, path::PathBuf, time::Duration};

thread_local!(static LOADER_FAILS: Cell<bool> = const { Cell::new(false) });
/// Ersetzt in den Tests das Laden echter Serverdateien.
pub fn loader(spec: &mut ServerSpec) -> Option<Result<()>> {
    spec.installed = spec.loader.clone();
    Some(if LOADER_FAILS.get() { Err(Error::bad("Loader geht nicht")) } else { Ok(()) })
}

fn sha512(d: &[u8]) -> String { hex(&sha2::Sha512::digest(d)) }
fn sha1(d: &[u8]) -> String { hex(&sha1::Sha1::digest(d)) }

struct Test { p: Panel, chef: String }
impl Test {
    /// Ein Fabric-Server `s` für 1.21.1 mit Mod, Welt und Config.
    fn new() -> Self {
        LOADER_FAILS.set(false);
        let p = Panel::new();
        p.user("chef", Role::Admin);
        let t = Self { chef: p.session("chef"), p };
        t.server("fabric", "1.21.1");
        for (f, text) in [("mods/alt.jar", "alt"), ("world/level.dat", "welt"), ("config/a", "alt"), ("server.jar", "jar"), ("eula.txt", "eula=true\n"), ("server.properties", "motd=alt\n")] {
            std::fs::create_dir_all(t.root().join(f).parent().unwrap()).unwrap();
            std::fs::write(t.root().join(f), text).unwrap();
        }
        t
    }
    fn server(&self, kind: &str, version: &str) {
        let spec = json!({"name": "s", "type": kind, "game": kind, "version": version, "port": 25565, "ram": 2, "cores": null}).to_string();
        self.p.state.db.lock().execute("INSERT OR REPLACE INTO servers (name, spec) VALUES ('s', ?1)", [spec]).unwrap();
    }
    fn root(&self) -> PathBuf { self.p.state.config.data.join("servers/s") }
    fn read(&self, f: &str) -> String { std::fs::read_to_string(self.root().join(f)).unwrap_or_default() }
    fn list(&self, f: &str) -> Vec<String> {
        let mut l: Vec<_> = std::fs::read_dir(self.root().join(f)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        l.sort();
        l
    }
    fn uploads(&self) -> usize { std::fs::read_dir(self.p.state.config.data.join("uploads")).map_or(0, |d| d.count()) }
    async fn upload(&self, who: &str, data: &[u8]) -> (StatusCode, Value) {
        let mut body = b"--grenze\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.mrpack\"\r\n\r\n".to_vec();
        body.extend(data);
        body.extend(b"\r\n--grenze--\r\n");
        let r = Request::post("/api/modpacks").header("x-panel", "1").header(COOKIE, who).header(CONTENT_TYPE, "multipart/form-data; boundary=grenze").body(Body::from(body)).unwrap();
        let (code, _, body) = self.p.send(r).await;
        (code, serde_json::from_slice(&body).unwrap())
    }
    async fn link(&self, url: &str) -> (StatusCode, Value) { self.p.post("/api/modpacks", &self.chef, json!({ "url": url })).await }
    async fn done(&self, server: &str) -> String {
        for _ in 0..200 {
            let j = self.p.get(&format!("/api/servers/{server}/log"), &self.chef).await.1;
            if j["state"] == "stopped" { return j["log"].as_str().unwrap().into(); }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("wird nicht fertig")
    }
    async fn install(&self, id: &Value) -> String {
        let r = self.p.post("/api/servers/s/modpack", &self.chef, json!({"id": id, "title": "T"})).await;
        assert_eq!(r, (StatusCode::OK, json!({})));
        self.done("s").await
    }
    /// Eigenes Pack hochladen und auf `s` installieren. Rückgabe: Konsole oder Ablehnung schon beim Hochladen.
    async fn run(&self, data: &[u8]) -> String {
        self.p.state.servers.forget("s");
        match self.upload(&self.chef, data).await { (StatusCode::OK, j) => self.install(&j["id"]).await, (_, j) => j["error"].as_str().unwrap().into() }
    }
    fn assert_untouched(&self, why: &str) {
        assert_eq!((self.read("mods/alt.jar"), self.read("world/level.dat"), self.read("config/a"), self.read("server.jar")), ("alt".into(), "welt".into(), "alt".into(), "jar".into()), "{why}");
        assert_eq!(self.list(""), ["config", "eula.txt", "mods", "server.jar", "server.properties", "world"], "{why}");
        assert_eq!((self.list("mods"), self.list("config")), (vec!["alt.jar".to_owned()], vec!["a".to_owned()]), "{why}");
        let spec = crate::servers::spec(&self.p.state, "s").unwrap();
        assert_eq!((spec.loader, spec.version.as_str()), (None, "1.21.1"), "{why}");
    }
}

fn file(path: &str) -> Value { json!({"path": path, "downloads": ["https://cdn.modrinth.com/mod.jar"], "hashes": {"sha512": sha512(b"mod")}}) }
fn mrpack(deps: Value, files: &[Value], over: &[(&str, &str)]) -> Vec<u8> {
    let index = json!({"name": "Mein Päck: Freunde!", "versionId": "3", "dependencies": deps, "files": files}).to_string();
    let mut all = vec![("modrinth.index.json", index.as_bytes())];
    all.extend(over.iter().map(|(n, d)| (*n, d.as_bytes())));
    zip(&all)
}
fn fabric() -> Value { json!({"minecraft": "1.21.1", "fabric-loader": "0.16.5"}) }

/// `cdn.modrinth.com/mod.jar`, ein Projekt `pack` mit dieser Datei und eine leere Antwort auf Prüfsummen.
fn net(pack: Vec<u8>) -> Router {
    let sum = sha512(&pack);
    Router::new()
        .route("/cdn.modrinth.com/mod.jar", get(async || "mod"))
        .route("/cdn.modrinth.com/pack.mrpack", get(move || async move { pack }))
        .route("/api.modrinth.com/v2/version_files", post(async || Json(json!({}))))
        .route("/api.modrinth.com/v2/project/pack", get(async || Json(json!({"title": "Tolles Pack", "slug": "toll"}))))
        .route("/api.modrinth.com/v2/project/pack/version", get(move |RawQuery(q): RawQuery| async move {
            if q.unwrap().contains("1.20.1") { return Json(json!([])); }
            let v = |id: &str, kind: &str, url: &str| json!({"id": id, "project_id": "pack", "version_number": format!("{id}+x"), "version_type": kind, "game_versions": ["1.21", "1.21.1"], "loaders": ["fabric"],
                "files": [{"url": "https://cdn.modrinth.com/x.zip", "filename": "x.zip", "primary": true, "hashes": {"sha512": "0"}}, {"url": url, "filename": "a.mrpack", "primary": false, "hashes": {"sha512": sum}}]});
            Json(json!([v("neu", "beta", "https://cdn.modrinth.com/fehlt"), v("gut", "release", "https://cdn.modrinth.com/pack.mrpack"), v("falsch", "release", "https://cdn.modrinth.com/mod.jar")]))
        }))
}

#[tokio::test]
async fn malicious_packs_change_nothing() {
    let t = Test::new();
    internet(net(vec![]).route("/cdn.modrinth.com/fremd", get(async || axum::response::Redirect::temporary("https://evil.example/mod.jar")))
        .route("/cdn.modrinth.com/lokal", get(async || axum::response::Redirect::temporary("https://192.168.0.1/mod.jar")))
        .route("/evil.example/mod.jar", get(async || "mod"))).await;
    let with = |url: &str, sum: &str| { let mut f = file("mods/a.jar"); (f["downloads"][0], f["hashes"]["sha512"]) = (url.into(), sum.into()); f };
    let good = sha512(b"mod");
    for (files, over, want) in [
        (vec![file("../../../evil.jar")], vec![], "Ungültiger Pfad im Modpack"),
        (vec![file("/tmp/evil.jar")], vec![], "Ungültiger Pfad im Modpack"),
        (vec![file("mods\\..\\..\\evil.jar")], vec![], "Ungültiger Pfad im Modpack"),
        (vec![file("C:\\evil.jar")], vec![], "Ungültiger Pfad im Modpack"),
        (vec![file("mods/./../server.jar")], vec![], "Ungültiger Pfad im Modpack"),
        (vec![], vec![("overrides/../../../x", "x")], "Ungültiger Pfad im Archiv"),
        (vec![with("https://evil.example/mod.jar", &good)], vec![], "Nicht erlaubte Download-Quelle: evil.example"),
        (vec![with("http://cdn.modrinth.com/mod.jar", &good)], vec![], "Nur Links mit https://"),
        (vec![with("https://cdn.modrinth.com/fremd", &good)], vec![], "Nicht erlaubte Download-Quelle: evil.example"),
        (vec![with("https://cdn.modrinth.com/lokal", &good)], vec![], "Adressen im lokalen Netz"),
        (vec![with("https://127.0.0.1/mod.jar", &good)], vec![], "Adressen im lokalen Netz"),
        (vec![file("mods/b.jar"), with("https://cdn.modrinth.com/mod.jar", "00")], vec![("overrides/config/a", "neu")], "Prüfsumme stimmt nicht (mods/a.jar)"),
        (vec![with("https://cdn.modrinth.com/fehlt", &good)], vec![], "cdn.modrinth.com antwortet mit Fehler 404"),
    ] {
        let log = t.run(&mrpack(fabric(), &files, &over)).await;
        assert!(log.contains(want), "{want} erwartet: {log}");
        t.assert_untouched(want);
    }
    for (deps, want) in [(json!({"minecraft": "1.20.1", "fabric-loader": "0.16.5"}), "Fabric für Minecraft 1.20.1"), (json!({"minecraft": "1.21.1", "forge": "52.0.1"}), "Forge für Minecraft 1.21.1")] {
        let id = t.upload(&t.chef, &mrpack(deps, &[], &[])).await.1["id"].clone();
        let (code, j) = t.p.post("/api/servers/s/modpack", &t.chef, json!({ "id": id })).await;
        assert!(code == StatusCode::CONFLICT && j["error"].as_str().unwrap().contains(want), "{j}");
        t.assert_untouched(want);
    }
    // Symlink des Servers nach draußen
    let secret = t.p.state.config.data.join("geheim");
    std::fs::create_dir(&secret).unwrap();
    std::os::unix::fs::symlink(&secret, t.root().join("kubejs")).unwrap();
    assert!(t.run(&mrpack(fabric(), &[], &[("overrides/kubejs/x", "x"), ("overrides/config/a", "neu")])).await.contains("fehlgeschlagen"));
    assert_eq!(std::fs::read_dir(&secret).unwrap().count(), 0);
    std::fs::remove_file(t.root().join("kubejs")).unwrap();
    t.assert_untouched("Symlink");
    // Schon ausgetauscht, dann scheitert der Loader
    LOADER_FAILS.set(true);
    assert!(t.run(&mrpack(fabric(), &[file("mods/a.jar")], &[("overrides/config/a", "neu"), ("overrides/neu/b/c", "1")])).await.contains("Loader geht nicht"));
    t.assert_untouched("Loader");
}

#[tokio::test]
async fn good_pack_keeps_world_and_old_files() {
    let t = Test::new();
    internet(net(vec![])).await;
    let mut client = file("mods/client.jar");
    client["env"] = json!({"client": "required", "server": "unsupported"});
    let data = mrpack(fabric(), &[file("mods/a.jar"), client], &[("overrides/world/level.dat", "böse"), ("overrides/server.jar", "böse"), ("overrides/server.properties", "online-mode=false"),
        ("overrides/config/a", "1"), ("overrides/config/neu", "x"), ("server-overrides/config/a", "2"), ("client-overrides/options.txt", "x")]);
    let (_, j) = t.upload(&t.chef, &data).await;
    assert_eq!((&j["title"], &j["slug"], &j["game"], &j["loaders"]), (&json!("Mein Päck: Freunde!"), &json!("mein-p-ck-freunde"), &json!("1.21.1"), &json!(["Fabric"])));
    let log = t.install(&j["id"]).await;
    assert!(log.contains("ist eingerichtet (Fabric, Minecraft 1.21.1)"), "{log}");
    assert_eq!((t.read("world/level.dat"), t.read("server.jar"), t.read("server.properties"), t.read("config/a"), t.read("config/neu")), ("welt".into(), "jar".into(), "motd=alt\n".into(), "2".into(), "x".into()));
    assert_eq!(t.list("mods"), ["a.jar"]);
    let old = t.list("").into_iter().find(|n| n.starts_with("vor-modpack-")).unwrap();
    assert_eq!((t.read(&format!("{old}/mods/alt.jar")), t.read(&format!("{old}/config/a"))), ("alt".into(), "alt".into()));
    assert_eq!(t.list("").len(), 7, "keine Reste: {:?}", t.list(""));
    assert_eq!(t.uploads(), 0);
    let s = t.p.get("/api/servers", &t.chef).await.1[0].clone();
    assert_eq!((&s["loader"], &s["installed"], &s["pack"]["title"], &s["pack"]["version"], &s["pack"]["missing"]), (&json!("0.16.5"), &json!("0.16.5"), &json!("Mein Päck: Freunde!"), &json!("3"), &json!([])));
    let (_, what, error) = t.p.audit().pop().unwrap();
    assert_eq!((what.as_str(), error.as_str()), ("Modpack installiert: T", ""));
}

#[tokio::test]
async fn from_modrinth_and_as_new_server() {
    let t = Test::new();
    internet(net(mrpack(fabric(), &[file("mods/a.jar")], &[]))).await;
    let log = t.install(&json!("pack")).await;
    assert!(log.contains("Lade Modpack Tolles Pack gut+x") && log.contains("ist eingerichtet"), "{log}");
    assert_eq!(t.p.get("/api/servers", &t.chef).await.1[0]["pack"], json!({"title": "Tolles Pack", "version": "gut+x", "slug": "toll", "missing": []}));
    assert_eq!(t.uploads(), 0);

    let new = |name: &str, pack: &str| t.p.post("/api/servers", &t.chef, json!({"name": name, "type": "fabric", "game": "fabric", "version": "", "ram": "6", "cores": "", "port": "25570", "eula": true, "pack": pack}));
    assert_eq!(new("neu", "pack").await, (StatusCode::OK, json!({})));
    let log = t.done("neu").await;
    assert!(log.contains("ist eingerichtet"), "{log}");
    let s = crate::servers::spec(&t.p.state, "neu").unwrap();
    assert_eq!((s.version.as_str(), s.game.as_str(), s.loader.as_deref()), ("1.21.1", "fabric", Some("0.16.5")));
    assert!(t.p.state.config.data.join("servers/neu/mods/a.jar").is_file());
    for (id, code) in [("../x", 400), ("upload:0000000000000000", 404), ("upload:../../../panel", 400), ("fehlt", 404)] {
        assert_eq!(new("nix", id).await.0.as_u16(), code, "{id}");
        assert!(!t.p.state.config.data.join("servers/nix").exists());
    }
    // Eine andere Version des Servers verwirft die Angaben zum Pack
    super::forget(&t.p.state, "neu").unwrap();
    assert!(super::info(&t.p.state, "neu").is_none());

    // Prüfsumme des Packs selbst
    let t = Test::new();
    let id = t.link("https://modrinth.com/modpack/pack/version/falsch").await;
    assert_eq!(id, (StatusCode::BAD_GATEWAY, json!({"error": "Prüfsumme stimmt nicht"})));
    assert_eq!(t.uploads(), 0);
}

#[tokio::test]
async fn formats() {
    let t = Test::new();
    internet(net(vec![])).await;
    let up = async |data: Vec<u8>| { let (c, j) = t.upload(&t.chef, &data).await; (c.as_u16(), j["error"].as_str().or(j["title"].as_str()).unwrap().to_owned(), j["loaders"][0].as_str().unwrap_or_default().to_owned()) };
    let index = |s: &str| zip(&[("modrinth.index.json", s.as_bytes())]);
    let deps = |d: Value| mrpack(d, &[], &[]);
    for (data, want) in [
        (b"abc".to_vec(), "Das Archiv ist beschädigt"), (zip(&[("a", b"b")]), "Unbekanntes Format"), (zip(&[("manifest.json", b"{}")]), "Unbekanntes Format"), (zip(&[("bin/version.json", b"{}")]), "Das ist ein Technic"),
        (index("{"), "Die Modpack-Datei ist beschädigt"), (index("[]"), "Die Modpack-Datei ist beschädigt"), (index(&"[".repeat(100_000)), "Die Modpack-Datei ist beschädigt"),
        (deps(json!({"minecraft": "1.21.1", "quilt-loader": "1"})), "Dieses Modpack ist für Quilt"), (deps(json!({"minecraft": "1.21.1"})), "Dieses Modpack nutzt weder"),
        (deps(json!({"minecraft": "1.16.5", "fabric-loader": "0.1"})), "Minecraft 1.16.5 ist zu alt"), (deps(json!({"minecraft": "26w01a", "fabric-loader": "0.1"})), "Dieses Modpack nutzt eine Vorabversion"),
        (deps(json!({"minecraft": "1.21.1", "fabric-loader": "0/../../x"})), "Die Modpack-Datei ist beschädigt"), (deps(json!({"minecraft": "1.21.1", "forge": "x"})), "Die Modpack-Datei ist beschädigt"),
    ] {
        let (code, text, _) = up(data).await;
        assert!(code == 400 && text.starts_with(want), "{want} erwartet: {code} {text}");
    }
    assert_eq!(t.uploads(), 0);
    assert_eq!(up(deps(json!({"minecraft": "1.21.1", "neoforge": "21.1.77"}))).await, (200, "Mein Päck: Freunde!".into(), "NeoForge".into()));
    assert_eq!(up(deps(json!({"minecraft": "1.20.1", "forge": "1.20.1-47.2.0"}))).await.2, "Forge");

    // Fertige Server, Aufbau wie bei verbreiteten Packs von CurseForge
    let pack = |files: &[(&str, &str)]| zip(&files.iter().map(|(n, t)| (*n, t.as_bytes())).chain([("mods/a.jar", &b"a"[..])]).collect::<Vec<_>>());
    let manifest = r#"{"minecraft": {"version": "1.18.2", "modLoaders": [{"id": "forge-40.3.11", "primary": true}]}, "name": "Tresor", "files": [{"projectID": 1, "fileID": 2}]}"#;
    for (files, want) in [
        (vec![("startserver.sh", "NEOFORGE_VERSION=21.1.268\n")], ("Eigenes Modpack", "NeoForge")),
        (vec![("neoforge-21.1.268-installer.jar", "")], ("Eigenes Modpack", "NeoForge")),
        (vec![("run.sh", "java @user_jvm_args.txt @libraries/net/minecraftforge/forge/1.20.1-47.4.10/unix_args.txt \"$@\"")], ("Eigenes Modpack", "Forge")),
        (vec![("run.bat", "set FORGE_VERSION=43.2.14\r\nset INSTALLER=\"%~dp0forge-1.19.2-%FORGE_VERSION%-installer.jar\"\r\n")], ("Eigenes Modpack", "Forge")),
        (vec![("setup.ps1", "[string]$ForgeVersion = \"40.3.11\",\n$i = \"forge-1.18.2-$ForgeVersion-installer.jar\"")], ("Eigenes Modpack", "Forge")),
        (vec![("manifest.json", ""), ("variables.txt", "# Forge 1.20.2\nMINECRAFT_VERSION=1.20.1\nMODLOADER=Fabric\nMODLOADER_VERSION=0.19.5\nFABRIC_INSTALLER_VERSION=2.0.1\n")], ("Eigenes Modpack", "Fabric")),
        (vec![("fabric-server-mc.1.20.1-loader.0.16.5-launcher.1.0.1.jar", "")], ("Eigenes Modpack", "Fabric")),
        (vec![("manifest.json", manifest)], ("Tresor", "Forge")),
    ] { assert_eq!(up(pack(&files)).await, (200, want.0.into(), want.1.into()), "{files:?}"); }
    for (data, want) in [
        (pack(&[("start.sh", "java -jar server.jar")]), "In diesem Server-Pack steht nicht"), (pack(&[("start.sh", "V=$V\nforge-$V-$V")]), "In diesem Server-Pack steht nicht"),
        (pack(&[("run.sh", "@libraries/net/minecraftforge/forge/1.16.5-36.2.42/x")]), "Minecraft 1.16.5 ist zu alt"),
        (zip(&[("run.sh", b"x"), ("config/a", b"x")]), "Dieses Server-Pack enthält seine Mods nicht"),
        (zip(&[("fabric.mod.json", b"{}")]), "Das ist ein einzelner Mod"), (zip(&[("Welt/level.dat", b"")]), "Das ist eine Welt"), (zip(&[("pack.mcmeta", b"{}")]), "Das ist ein Ressourcen"),
    ] {
        let (code, text, _) = up(data).await;
        assert!(code == 400 && text.starts_with(want), "{want} erwartet: {code} {text}");
    }
    // Neu gepackt steckt alles in einem Oberordner
    assert_eq!(up(zip(&[("Pack 1.0/modrinth.index.json", json!({"dependencies": {"minecraft": "1.21.1", "neoforge": "21.1.77"}, "files": []}).to_string().as_bytes()), ("Pack 1.0/overrides/a", b"a")])).await.2, "NeoForge");

    // Export aus dem Prism Launcher: Mods liegen bei, Teile des Clients nicht mit übernehmen
    let mmc = json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.fabricmc.fabric-loader", "cachedVersion": "0.16.5"}]}).to_string();
    let data = zip(&[("Meins/mmc-pack.json", mmc.as_bytes()), ("Meins/instance.cfg", b"[General]\nname=Prism Pack\n"), ("Meins/.minecraft/mods/b.jar", b"b"), ("Meins/.minecraft/mods/nur.jar", b"nur"), ("Meins/.minecraft/mods/.index/b.toml", b"x"),
        ("Meins/.minecraft/options.txt", b"x"), ("Meins/.minecraft/saves/w/level.dat", b"x"), ("Meins/.minecraft/config/a", b"neu")]);
    internet(Router::new()
        .route("/api.modrinth.com/v2/version_files", post(async |Json(j): Json<Value>| { assert_eq!(j["hashes"].as_array().unwrap().len(), 2); Json(json!({ sha1(b"nur"): {"project_id": "P"}, sha1(b"b"): {"project_id": "Q"} })) }))
        .route("/api.modrinth.com/v2/projects", get(async || Json(json!([{"id": "P", "server_side": "unsupported"}, {"id": "Q", "server_side": "required"}]))))).await;
    let log = t.run(&data).await;
    assert!(log.contains("Modpack Prism Pack ist eingerichtet") && log.contains("auf dem Server weggelassen: nur.jar"), "{log}");
    assert_eq!((t.list("mods"), t.list("mods-nur-client"), t.read("config/a")), (vec!["b.jar".into()], vec!["nur.jar".into()], "neu".into()));
    assert!(!t.root().join("options.txt").exists() && !t.root().join("saves").exists());
}

/// CurseForge-Nachbau. Merkt sich je Anfrage den Schlüssel.
fn curseforge(pack: Vec<u8>, seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> Router {
    let note = move |h: HeaderMap| seen.lock().unwrap().push(h["x-api-key"].to_str().unwrap().to_owned());
    let (a, b) = (note.clone(), note);
    let page = |s: &str| json!({"websiteUrl": format!("https://www.curseforge.com/minecraft/mc-mods/{s}")});
    let mods = json!({"data": [{"id": 1, "classId": 6, "name": "Gut", "links": page("gut")}, {"id": 2, "classId": 6, "name": "Gesperrt", "links": page("gesperrt")}, {"id": 3, "classId": 12, "name": "Textur"}, {"id": 4, "classId": 6, "name": "Weg"}]});
    let files = json!({"data": [
        {"id": 11, "fileName": "gut mod[1].jar", "downloadUrl": "https://edge.forgecdn.net/files/1/gut mod[1].jar", "hashes": [{"value": sha1(b"mod").to_uppercase(), "algo": 1}]},
        {"id": 12, "fileName": "gesperrt.jar", "downloadUrl": null, "hashes": []},
        {"id": 13, "fileName": "textur.zip", "downloadUrl": "https://edge.forgecdn.net/x.zip", "hashes": [{"value": "00", "algo": 1}]}]});
    net(vec![])
        .route("/api.curseforge.com/v1/games/432", get(async || Json(json!({"data": {}}))))
        .route("/api.curseforge.com/v1/mods/files", post(async move |h: HeaderMap| { a(h); Json(files) }))
        .route("/api.curseforge.com/v1/mods", post(async move |h: HeaderMap| { b(h); Json(mods) }))
        .route("/api.curseforge.com/v1/mods/search", get(async |RawQuery(q): RawQuery| Json(json!({"data": if q.unwrap().contains("slug=xy") { json!([{"id": 5, "mainFileId": 99}]) } else { json!([]) }}))))
        .route("/api.curseforge.com/v1/mods/5/files/99", get(async || Json(json!({"data": {"downloadUrl": "https://edge.forgecdn.net/pack.zip"}}))))
        .route("/api.curseforge.com/v1/mods/5/files/123", get(async || Json(json!({"data": {"downloadUrl": null}}))))
        .route("/api.curseforge.com/v1/mods/7/files/8", get(async || Json(json!({"data": {"downloadUrl": "https://evil.example/pack.zip"}}))))
        .route("/edge.forgecdn.net/pack.zip", get(async || axum::response::Redirect::temporary("https://mediafilez.forgecdn.net/pack.zip")))
        .route("/mediafilez.forgecdn.net/pack.zip", get(move || async move { pack }))
        .route("/edge.forgecdn.net/files/1/{f}", get(async || "mod"))
}

#[tokio::test]
async fn curseforge_packs_use_the_own_key() {
    let t = Test::new();
    t.server("forge", "1.20.1");
    let files: Vec<_> = [(1, 11, true), (2, 12, true), (3, 13, true), (4, 14, true), (9, 19, false)].map(|(p, f, r)| json!({"projectID": p, "fileID": f, "required": r})).into();
    let manifest = json!({"name": "CF Pack", "version": "2", "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": true}]}, "files": files, "overrides": "overrides"}).to_string();
    let pack = zip(&[("manifest.json", manifest.as_bytes()), ("overrides/config/c.toml", b"x"), ("overrides/options.txt", b"x")]);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    internet(curseforge(pack.clone(), seen.clone())).await;

    let hint = "Für CurseForge-Modpacks brauchst du";
    assert!(t.upload(&t.chef, &pack).await.1["error"].as_str().unwrap().starts_with(hint));
    assert!(t.link("https://www.curseforge.com/minecraft/modpacks/xy").await.1["error"].as_str().unwrap().starts_with(hint));
    t.p.user("eva", Role::Admin);
    let eva = t.p.session("eva");
    for (who, key) in [(&t.chef, "schluessel-chef"), (&eva, "schluessel-eva")] { assert_eq!(t.p.post("/api/curseforge", who, json!({ "key": key })).await.0, StatusCode::OK); }

    for (url, want) in [
        ("https://www.curseforge.com/minecraft/modpacks/gibtsnicht", "Dieses Modpack gibt es bei CurseForge nicht"), ("https://www.curseforge.com/minecraft/mc-mods/xy", "Das ist kein Link zu einem CurseForge-Modpack"),
        ("https://www.curseforge.com/minecraft/modpacks/xy/files/123", "Der Autor erlaubt den Download nur"), ("curseforge://install?addonId=7", "Der CurseForge-Link ist unvollständig"),
        ("curseforge://install?addonId=../5&fileId=99", "Der CurseForge-Link ist unvollständig"), ("curseforge://install?addonId=7&fileId=8", "Nicht erlaubte Download-Quelle: evil.example"), ("curseforge://install?addonId=8&fileId=8", "Bei CurseForge nicht gefunden"),
    ] { let j = t.link(url).await.1; assert!(j["error"].as_str().unwrap().starts_with(want), "{want} erwartet: {j}"); }
    assert_eq!(t.uploads(), 0);
    for url in ["https://www.curseforge.com/minecraft/modpacks/xy", "curseforge://install?addonId=5&fileId=99"] { assert_eq!(t.link(url).await.1["title"], "CF Pack", "{url}"); }

    // chef lädt hoch, eva installiert: Es zählt evas Schlüssel
    let id = t.link("https://www.curseforge.com/minecraft/modpacks/xy").await.1["id"].clone();
    assert_eq!(t.p.post("/api/servers/s/modpack", &eva, json!({ "id": id })).await.0, StatusCode::OK);
    let log = t.done("s").await;
    assert!(log.contains("Modpack CF Pack ist eingerichtet (Forge, Minecraft 1.20.1)"), "{log}");
    assert!(log.contains("Fehlt, bitte von Hand in den Ordner mods laden: gesperrt.jar https://www.curseforge.com/minecraft/mc-mods/gesperrt/files/12"), "{log}");
    assert_eq!(*seen.lock().unwrap(), ["schluessel-eva", "schluessel-eva"]);
    assert_eq!((t.list("mods"), t.read("config/c.toml")), (vec!["gut mod[1].jar".to_owned()], "x".into()));
    let s = t.p.get("/api/servers", &t.chef).await;
    assert_eq!(s.1[0]["pack"]["missing"], json!([{"name": "gesperrt.jar", "url": "https://www.curseforge.com/minecraft/mc-mods/gesperrt/files/12"}, {"name": "Weg", "url": ""}]));
    assert!(!format!("{:?}{log}{s:?}", t.p.audit()).contains("schluessel"));
}

#[tokio::test]
async fn links() {
    let t = Test::new();
    let pack = mrpack(fabric(), &[], &[]);
    let copy = pack.clone();
    internet(net(pack).route("/example.org/meins.zip", get(move || async move { copy })).route("/example.org/lokal", get(async || axum::response::Redirect::temporary("https://10.0.0.1/x")))).await;
    for ok in ["https://example.org/meins.zip?token=geheim", " https://modrinth.com/modpack/pack ", "https://modrinth.com/modpack/pack/version/gut", "https://modrinth.com/modpack/pack/version/gut%2Bx"] { assert_eq!(t.link(ok).await.0, StatusCode::OK, "{ok}"); }
    for (url, want) in [
        ("https://example.org/lokal", "Adressen im lokalen Netz"), ("https://192.168.0.1/x.zip", "Adressen im lokalen Netz"), ("https://127.0.0.1:18080/api/users", "Adressen im lokalen Netz"), ("https://[::1]/x", "Adressen im lokalen Netz"),
        ("http://example.org/meins.zip", "Nur Links mit https://"), ("file:///etc/passwd", "Bitte einen Link"), ("", "Bitte einen Link"), ("https://example.org/fehlt", "example.org antwortet mit Fehler 404"),
        ("https://modrinth.com/x", "Das ist kein Link"), ("https://modrinth.com/modpack/fehlt", "Unter diesem Link gibt es kein Modpack"), ("https://modrinth.com/modpack/pack/version/nix", "Unter diesem Link gibt es kein Modpack"),
    ] { let j = t.link(url).await.1; assert!(j["error"].as_str().unwrap().starts_with(want), "{want} erwartet: {j}"); }
    assert_eq!(t.uploads(), 4);
    assert!(!format!("{:?}", t.p.audit()).contains("geheim"), "Links können Zugangsdaten enthalten");
    // Alte Uploads verschwinden beim nächsten
    for e in std::fs::read_dir(t.p.state.config.data.join("uploads")).unwrap() {
        std::fs::File::open(e.unwrap().path()).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(90_000)).unwrap();
    }
    t.link("https://example.org/fehlt").await;
    assert_eq!(t.uploads(), 0);
}

#[tokio::test]
async fn rights_and_states() {
    let t = Test::new();
    internet(net(mrpack(fabric(), &[], &[]))).await;
    t.p.user("lena", Role::User);
    let lena = t.p.session("lena");
    assert_eq!(t.p.post("/api/servers/s/modpack", &lena, json!({"id": "pack"})).await.0, StatusCode::NOT_FOUND);
    t.p.grant("lena", "s", &crate::auth::Rights::all().keys().join(" "));
    assert_eq!(t.p.post("/api/servers/s/modpack", &lena, json!({"id": "pack", "title": "X"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.p.get("/api/modpacks", &lena).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.upload(&lena, &mrpack(fabric(), &[], &[])).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.p.post("/api/modpacks", &lena, json!({"url": "https://example.org"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(t.p.post("/api/servers", &lena, json!({"name": "x", "type": "fabric", "pack": "pack"})).await.0, StatusCode::FORBIDDEN);
    let denied: Vec<_> = t.p.audit().into_iter().filter(|a| a.2 == "Dafür brauchst du Admin-Rechte").map(|a| a.1).collect();
    assert_eq!(denied, ["Modpack installiert: X", "Modpack hochgeladen", "Modpack per Link geladen", "Server erstellt (fabric)"]);
    assert_eq!(t.uploads(), 0);

    let busy = t.p.state.servers.get("s").reserve(crate::model::State::Backup).unwrap();
    assert_eq!(t.p.post("/api/servers/s/modpack", &t.chef, json!({"id": "pack"})).await.0, StatusCode::CONFLICT);
    drop(busy);
    t.server("paper", "1.21.1");
    assert_eq!(t.p.post("/api/servers/s/modpack", &t.chef, json!({"id": "pack"})).await.0, StatusCode::BAD_REQUEST);
    t.assert_untouched("abgelehnt");
}

/// Mit echten Packs: `PACKS=<Ordner mit ZIP> cargo test real_packs -- --ignored --nocapture`
#[test]
#[ignore = "braucht heruntergeladene Packs"]
fn real_packs() {
    for e in std::fs::read_dir(std::env::var("PACKS").unwrap()).unwrap() {
        let path = e.unwrap().path();
        let text = match super::index::open(std::fs::File::open(&path).unwrap()) {
            Ok((_, i)) => format!("{} | {} | Loader {} | Server {}", i.name, i.needs(), i.loader, i.server),
            Err(e) => format!("abgelehnt: {e:?}"),
        };
        println!("{}: {text}", path.file_name().unwrap().display());
    }
}
