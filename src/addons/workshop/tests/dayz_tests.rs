//! DayZ mit nachgebautem Steam: Ordner und Schreibweisen wie bei echten Mods, PBO-Dateien nach dem echten Aufbau.
use super::*;
use std::{fs, os::unix::fs::MetadataExt, process::Command};

const CF: &str = "1559212036";

/// PBO mit Kopf, Angaben zur Datei und Einträgen.
fn pbo(files: &[(&str, &[u8])]) -> Vec<u8> {
    let entry = |name: &str, kind: &[u8; 4], size: usize| [name.as_bytes(), b"\0", kind, &[0; 12], &(size as u32).to_le_bytes()].concat();
    let mut out = [entry("", b"sreV", 0), b"prefix\0Mod\\Scripts\0\0".to_vec()].concat();
    for (name, data) in files { out.extend(entry(name, &[0; 4], data.len())); }
    out.extend(entry("", &[0; 4], 0));
    for (_, data) in files { out.extend(*data); }
    out.extend([0; 21]); // Prüfsumme
    out
}

/// Übersetzte Config mit `CfgMods` und `CfgPatches`, darin ein Baustein, der `needs` voraussetzt.
fn config(patch: &str, needs: &[&str]) -> Vec<u8> {
    let text = |t: &str| [t.as_bytes(), b"\0"].concat();
    // Erst der Baustein, dann alles davor: Die Verweise zählen ab Anfang der Datei
    let mut inner = [text(""), vec![4], vec![1, 1], text("requiredVersion"), vec![0; 4], vec![1, 0], text("author"), text("Kim"), vec![2], text("units"), vec![0], vec![2], text("requiredAddons"), vec![needs.len() as u8]].concat();
    for n in needs { inner.extend([vec![0], text(n)].concat()); }
    let class = |name: &str, at: usize| [vec![0], text(name), (at as u32).to_le_bytes().to_vec()].concat();
    let (top, middle) = (|a, b| [text(""), vec![2], class("CfgMods", a), class("CfgPatches", b)].concat(), |a| [text(""), vec![1], class(patch, a)].concat());
    let patches = 16 + top(0, 0).len();
    let block = patches + middle(0).len();
    let empty = block + inner.len();
    [b"\0raP\0\0\0\0\x08\0\0\0\0\0\0\0".to_vec(), top(empty, patches), middle(block), inner, text(""), vec![0]].concat()
}

/// Was Steam in den Workshop-Ordner legt. SteamCMD ersetzt nur geänderte Dateien, der Rest muss noch da sein.
pub fn fill(id: &str, at: &Path) {
    if at.join("meta.cpp").exists() && id == "1" { assert!(at.join("Addons/Trader.PBO").exists(), "SteamCMD fände seine Dateien nicht wieder"); }
    let put = |path: &str, data: &[u8]| {
        let p = at.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&p);
        fs::write(p, data).unwrap();
    };
    put("meta.cpp", format!("publishedid = {id};").as_bytes());
    match id {
        CF => {
            put("addons/scripts.pbo", &pbo(&[("$PBOPREFIX$", b"JM\\CF"), ("scripts\\config.bin", &config("JM_CF_Scripts", &["DZ_Data"]))]));
            put("keys/Jacob_Mango_V3.bikey", b"cf");
        }
        "1" => {
            let text = "// class Falsch {\nclass CfgPatches\n{\n\tclass Trader_Scripts: Basis\n\t{\n\t\tunits[]={\"Haus\"};\n\t\trequiredAddons[]=\n\t\t{\n\t\t\t\"DZ_Data\", /* \"nie\" */\n\t\t\t\"JM_CF_Scripts\"\n\t\t};\n\t};\n};\nclass CfgMods { class Trader { name = \"T\"; }; };";
            put("Addons/Trader.PBO", &pbo(&[("readme.txt", b"hallo"), ("config.cpp", text.as_bytes())]));
            put("Addons/Trader.PBO.Kim.bisign", b"sig");
            put("Keys/Kim.bikey", b"kim");
        }
        "2" => { put("Addons/Extra.pbo", &pbo(&[("config.bin", &config("Extra", &["trader_scripts"]))])); put("key/kim.bikey", b"kim"); }
        "3" => { put("addons/insel.pbo", &pbo(&[("insel.wrp", b"OPRW")])); put("keys/kim.bikey", b"andere"); put("types.xml", b"<types/>"); }
        "4" => { put("addons/waffen.pbo", b"kaputt"); put("Extras/Types.xml", b"<types/>"); put("keys/DayZ.bikey", b"falsch"); let _ = std::os::unix::fs::symlink("/etc/passwd", at.join("addons/fremd.pbo")); }
        "5" => put("liesmich.txt", b"nur Text"),
        _ => put("addons/admin.pbo", &pbo(&[("config.bin", b"\0raP\0\0\0\0\x08\0\0\0\0\0\0\0\0\xff\xff\xff\x01\x00")])),
    }
}

async fn server() -> Test {
    let t = Test::new("dayz", 221_100).await;
    cmd(&t, "./DayZServer -ip=0.0.0.0 -port={PORT} -config=serverDZ.cfg -freezeCheck");
    let profile = t.p.state.config.data.join("accounts/profil-chef");
    fs::create_dir_all(profile.join("steam")).unwrap();
    fs::write(profile.join("steam.json"), r#"{"user":"kim"}"#).unwrap();
    fs::create_dir_all(t.root().join("keys")).unwrap();
    fs::write(t.root().join("keys/dayz.bikey"), "spiel").unwrap();
    t
}
fn cmd(t: &Test, cmd: &str) {
    let spec = json!({"name": "s", "type": "steam", "game": "dayz", "appid": 5, "cmd": cmd, "port": 2302, "ram": null, "cores": null, "account": "chef"}).to_string();
    t.p.state.db.lock().execute("UPDATE servers SET spec = ?1", [spec]).unwrap();
}
async fn mods(t: &Test) -> [String; 2] {
    let all = t.p.get("/api/servers/s/config", &t.chef).await.1;
    ["mod", "servermod"].map(|k| all.as_array().unwrap().iter().find(|s| s["key"] == k).unwrap()["value"].as_str().unwrap_or_default().to_owned())
}
fn names(t: &Test, path: &str) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(t.root().join(path)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    all.sort();
    all
}
async fn add(t: &Test, id: &str) { t.ok(json!({"do": "add", "id": id})).await; }

#[tokio::test]
async fn files_and_keys() {
    let t = server().await;
    add(&t, "1").await;
    assert_eq!(names(&t, "@1"), ["addons", "keys", "meta.cpp"], "{}", t.p.state.servers.get("s").text());
    assert_eq!(names(&t, "@1/addons"), ["trader.pbo", "trader.pbo.kim.bisign"]);
    let inode = |p: String| fs::metadata(t.root().join(p)).unwrap().ino();
    assert_eq!(inode("@1/addons/trader.pbo".into()), inode(format!("{}/Addons/Trader.PBO", folder(221_100, "1"))), "kein doppelter Platz");
    assert_eq!((names(&t, "keys"), t.read("keys/kim.bikey").as_str()), (vec!["dayz.bikey".into(), "kim.bikey".into()], "kim"));

    // Gleicher Schlüssel, anderer Schlüssel mit gleichem Namen, und einer, der wie der des Spiels heißt
    for id in ["2", "3", "4"] { add(&t, id).await; }
    assert_eq!(names(&t, "keys"), ["3_kim.bikey", "4_dayz.bikey", "dayz.bikey", "kim.bikey"]);
    assert_eq!((t.read("keys/dayz.bikey"), t.read("keys/3_kim.bikey")), ("spiel".into(), "andere".into()));
    assert_eq!(names(&t, "@4/addons"), ["waffen.pbo"], "Verweise bleiben weg");

    // Neue Fassung: SteamCMD findet seine Dateien wieder, was es ersetzt, kommt an
    let trader = t.root().join(folder(221_100, "1")).join("Addons/Trader.PBO");
    steam(6).await;
    fs::write(t.root().join("keys/eigener.bikey"), "ich").unwrap();
    t.ok(json!({"do": "update"})).await;
    assert_eq!(fs::metadata(trader).unwrap().ino(), inode("@1/addons/trader.pbo".into()));
    assert_eq!(names(&t, "keys"), ["3_kim.bikey", "4_dayz.bikey", "dayz.bikey", "eigener.bikey", "kim.bikey"]);

    t.ok(json!({"do": "remove", "id": "1"})).await;
    assert!(!t.root().join("@1").exists() && t.read("keys/kim.bikey") == "kim", "Eintrag 2 braucht den Schlüssel noch");
    for id in ["2", "3", "4"] { t.ok(json!({"do": "remove", "id": id})).await; }
    assert_eq!(names(&t, "keys"), ["dayz.bikey", "eigener.bikey"]);
    assert!(!names(&t, "").iter().any(|n| n.starts_with('@')));
}

#[tokio::test]
async fn order_and_command() {
    let t = server().await;
    cmd(&t, "./DayZServer -port={PORT} '-mod=@Meine Mod;mods/@alt;@77' -servermod=@Eigen -freezeCheck");
    fs::create_dir_all(t.root().join("@77")).unwrap();
    // 2 braucht 1, 1 braucht CF
    add(&t, "2").await;
    add(&t, "1").await;
    assert_eq!(mods(&t).await, ["@Meine Mod;mods/@alt;@77;@1;@2", "@Eigen"]);
    assert_eq!(t.items().await[1]["needs"], json!([]), "Meine Mod könnte CF sein");
    add(&t, CF).await;
    assert_eq!(mods(&t).await[0], "@1559212036;@Meine Mod;mods/@alt;@77;@1;@2");

    // Schalter
    let label = "Nur auf dem Server laden, Spieler brauchen sie nicht";
    assert_eq!(t.items().await[0]["parts"], json!([{"id": "server", "name": label, "on": false}]));
    let (code, j) = t.send(json!({"do": "parts", "id": "2", "on": ["server"]})).await;
    assert_eq!((code, &j["restart"], &t.items().await[0]["parts"][0]["on"]), (StatusCode::OK, &json!(false), &json!(true)));
    t.ok(json!({"do": "update"})).await;
    assert_eq!(mods(&t).await, ["@1559212036;@Meine Mod;mods/@alt;@77;@1", "@Eigen;@2"]);

    // Bei laufendem Server gilt es ab dem nächsten Start
    let busy = t.p.state.servers.get("s").reserve(Phase::Running).unwrap();
    assert_eq!(t.send(json!({"do": "parts", "id": "1", "on": ["server"]})).await.1["restart"], true);
    assert_eq!(t.send(json!({"do": "parts", "id": "1", "on": []})).await.1["restart"], false);
    drop(busy);

    // So kommt es in echter Shell beim Server an
    let spec = servers::spec(&t.p.state, "s").unwrap();
    fs::create_dir_all(t.root().join("mpmissions/dayzOffline.chernarusplus")).unwrap();
    fs::write(t.root().join("mpmissions/dayzOffline.chernarusplus/init.c"), "").unwrap();
    fs::write(t.root().join("DayZServer"), "#!/bin/bash\nprintf '%s\\n' \"$@\"\nIFS=';'; for a; do case $a in -mod=*) for m in ${a#-mod=}; do [ -d \"$m/addons\" ] && echo \"da: $m\"; done;; esac; done\n").unwrap();
    fs::set_permissions(t.root().join("DayZServer"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let start = steam::install::start_command(&spec).unwrap();
    let out = Command::new(&start[0]).args(&start[1..]).current_dir(t.root()).output().unwrap();
    assert_eq!((String::from_utf8(out.stdout).unwrap().as_str(), out.stderr.len()), ("-port=2302\n-mod=@1559212036;@Meine Mod;mods/@alt;@77;@1\n-servermod=@Eigen;@2\n-freezeCheck\nda: @1559212036\nda: @1\n", 0));

    for id in ["1", "2", CF] { t.ok(json!({"do": "remove", "id": id})).await; }
    assert_eq!(mods(&t).await, ["@Meine Mod;mods/@alt;@77", "@Eigen"]);
}

#[tokio::test]
async fn hints() {
    let t = server().await;
    for id in ["1", "3", "4", "5", "7"] { add(&t, id).await; }
    let items = t.items().await;
    let note = |n: usize| items[n]["note"].as_str().unwrap().to_owned();
    assert_eq!((items[0]["needs"].clone(), note(0)), (json!(["CF"]), String::new()));
    assert!(note(1).starts_with("Karte:") && note(2).contains("im Ordner @4/extras."), "{items:?}");
    assert!(note(3).starts_with("Enthält keine Mod") && items[3]["parts"] == json!([]));
    assert!(note(4).starts_with("Der Autor hat keinen Schlüssel"));
    t.ok(json!({"do": "parts", "id": "7", "on": ["server"]})).await;
    assert_eq!((t.items().await[4]["note"].clone(), mods(&t).await), (json!(""), ["@1;@3;@4".into(), "@7".into()]));
    add(&t, CF).await;
    assert_eq!(t.items().await[0]["needs"], json!([]));

    // Eine Nummer, die schon anders im Startbefehl steht, lädt der Server nicht doppelt
    cmd(&t, "./DayZServer '-mod=steamapps/workshop/content/221100/1559212036;1;@Eigen'");
    // Fehlen Dateien, lädt das Panel den Eintrag neu
    fs::remove_dir_all(t.root().join(folder(221_100, "3"))).unwrap();
    t.ok(json!({"do": "update"})).await;
    assert_eq!((mods(&t).await[0].as_str(), t.items().await[1]["missing"].clone()), ("@1559212036;@Eigen;@1;@4", json!(true)));
    t.ok(json!({"do": "update"})).await;
    assert_eq!(mods(&t).await[0], "@1559212036;@Eigen;@1;@3;@4");
}

/// Eine große Sammlung passt in den Startbefehl.
#[tokio::test]
async fn many() {
    let t = server().await;
    let all: Vec<Entry> = (100..500).map(|n| serde_json::from_value(json!({"id": (3_000_000_000u64 + n).to_string(), "title": "", "icon": "", "loaded": 1, "dayz": {"ready": true}})).unwrap()).collect();
    super::super::dayz::enroll(&t.p.state, &servers::spec(&t.p.state, "s").unwrap(), &all, true).await.unwrap();
    assert_eq!(mods(&t).await[0].split(';').count(), 400);
}
