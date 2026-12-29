use super::*;
use crate::{addons::workshop::tests::{Test, steam}, model::State as Phase, steam::install::start_command};
use axum::http::StatusCode;
use serde_json::json;
use std::{fs, path::PathBuf};

/// Was Steam als Dateinamen nennt. 24 kennt es nicht.
pub fn filename(id: &str) -> &'static str {
    match id { "22" | "23" => "[SP%2fCOOP]%20Mein%20Einsatz%20v3%2e05.Altis.pbo", "27" => "../../../../../../account/x.Altis.pbo", "28" => "/account/x.Altis.pbo", _ => "" }
}

/// Einträge wie im echten Workshop: 20 und 21 sind Mods mit gemeinsamem Schlüssel, 22 bis 24 Szenarien, 25 ist nichts davon.
pub fn download(at: &Path, id: &str) {
    let put = |path: &str, text: &str| { let p = at.join(path); fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, text).unwrap(); };
    match id {
        "20" => {
            put("Addons/CBA_Main.pbo", "cba"); put("addons/cba_main.pbo.Team.bisign", "s"); put("meta.cpp", "publishedid = 20;");
            put("Keys/Team.bikey", "team"); put("keys/a3.bikey", "falsch"); put("Optionals/@X/Addons/Y.pbo", "y");
            let _ = std::os::unix::fs::symlink("/etc/passwd", at.join("Addons/Geheim.pbo"));
        }
        "21" => { put("addons/b.pbo", "b"); put("keys/team.bikey", "team"); put("Key/Zwei.BIKEY", "zwei"); put("keys/hand.bikey", "neu"); }
        "22" | "23" | "24" => put("910167825029159163_legacy.bin", id),
        "25" => put("liesmich.txt", "?"),
        "1" | "26" | "27" | "28" => put("addons/ohne.pbo", "o"),
        _ => {}
    }
}

async fn server(cmd: &str) -> Test {
    let t = Test::new("arma3", APP).await;
    let spec = json!({"name": "s", "type": "steam", "game": "arma3", "appid": 5, "cmd": cmd, "port": 25565, "ram": null, "cores": null, "account": "chef"}).to_string();
    t.p.state.db.lock().execute("UPDATE servers SET spec = ?1", [spec]).unwrap();
    let profile = t.p.state.config.data.join("accounts/profil-chef");
    fs::create_dir_all(profile.join("steam")).unwrap();
    fs::write(profile.join("steam.json"), r#"{"user":"kim"}"#).unwrap();
    fs::create_dir_all(t.root().join("keys")).unwrap();
    fs::write(t.root().join("keys/a3.bikey"), "spiel").unwrap();
    fs::write(t.root().join("keys/hand.bikey"), "hand").unwrap();
    t
}
fn command(t: &Test) -> String { servers::spec(&t.p.state, "s").unwrap().cmd.unwrap() }
fn names(at: PathBuf) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(at).map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()).unwrap_or_default();
    all.sort();
    all
}

/// Alle Argumente, so wie sie beim Programm ankommen: Der erzeugte Startbefehl läuft in echter Shell.
fn start(t: &Test) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let program = t.root().join("arma3server_x64");
    fs::write(&program, "#!/bin/bash\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let words = start_command(&servers::spec(&t.p.state, "s").unwrap()).unwrap();
    let out = std::process::Command::new(&words[0]).args(&words[1..]).current_dir(t.root()).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().map(Into::into).collect()
}

/// DepotDownloader legt die Datei unter dem Namen ab, den Steam nennt, und bestimmt hat ihn der Autor.
#[tokio::test]
async fn names_leading_outside_are_not_loaded() {
    let t = server("./arma3server_x64").await;
    t.ok(json!({"do": "add", "id": "27 28 26"})).await;
    let there = ["26", "27", "28"].map(|id| t.root().join(folder(APP, id)).exists());
    let text = t.p.state.servers.get("s").text();
    assert_eq!(there, [true, false, false], "{text}");
    assert!(text.contains("Titel 27: Der Dateiname") && text.contains("2 Mods ließen sich nicht laden"), "{text}");
}

#[tokio::test]
async fn mods() {
    let t = server("./arma3server_x64 -port={PORT} \"-mod=gm;@meine Mod;@99\" -config=server.cfg").await;
    // Mehrere Links auf einmal, wie aus der Vorlage des Launchers
    t.ok(json!({"do": "add", "id": "https://steamcommunity.com/sharedfiles/filedetails/?id=20\nhttp://steamcommunity.com/sharedfiles/filedetails/?id=21 20"})).await;
    let text = t.p.state.servers.get("s").text();
    assert!(text.contains("Mods sind bereit"), "{text}");

    // Klein geschrieben, ohne dass sich an den Dateien von SteamCMD etwas ändert, und ohne den Verweis aus der Mod
    assert_eq!(names(t.root().join("@20")), ["addons", "keys", "meta.cpp", "optionals"]);
    assert_eq!(names(t.root().join("@20/addons")), ["cba_main.pbo", "cba_main.pbo.team.bisign"]);
    assert_eq!((t.read("@20/addons/cba_main.pbo"), t.read("@20/optionals/@x/addons/y.pbo")), ("cba".into(), "y".into()));
    assert_eq!(t.read("steamapps/workshop/content/107410/20/Addons/CBA_Main.pbo"), "cba");
    // Nur solche Verweise lässt der Schutz beim Laden mit Konto stehen: relativ, `..` am Anfang, höchstens bis zum Serverordner
    let dir = servers::dir(&t.p.state, "s").unwrap();
    let mut links = 0;
    dir.walk("@20", &mut |path, node| {
        let Node::Link(to) = node else { return Ok(()) };
        let up = to.iter().take_while(|p| *p == "..").count();
        assert!(up == path.iter().count() - 1 && to.iter().skip(up).all(|p| p != "..") && to.is_relative(), "{path:?} {to:?}");
        links += 1;
        Ok(())
    }).unwrap();
    assert_eq!(links, 6);

    // Schlüssel: gemeinsame einmal, die des Spiels und eigene bleiben
    assert_eq!(names(t.root().join("keys")), ["21_hand.bikey", "a3.bikey", "hand.bikey", "team.bikey", "zwei.bikey"]);
    assert_eq!((t.read("keys/a3.bikey"), t.read("keys/hand.bikey")), ("spiel".into(), "hand".into()));

    // `@99` war eine Mod, die es nicht mehr gibt
    assert_eq!(start(&t), ["-port=25565", "-mod=gm;@meine Mod;@20;@21", "-config=server.cfg"]);

    // Nur für den Server: ohne Schlüssel, auch bei laufendem Server umstellbar
    let part = |on: bool| json!([{"id": "server", "name": "Nur auf dem Server laden, Spieler brauchen sie nicht", "on": on}]);
    assert_eq!(t.items().await[1]["parts"], part(false));
    assert_eq!(t.ok(json!({"do": "parts", "id": "21", "on": ["server"]})).await["restart"], false);
    assert_eq!(t.items().await[1]["parts"], part(true));
    assert_eq!(start(&t), ["-port=25565", "-mod=gm;@meine Mod;@20", "-config=server.cfg", "-serverMod=@21"]);
    assert_eq!(names(t.root().join("keys")), ["a3.bikey", "hand.bikey", "team.bikey"]);
    let before = command(&t);
    let busy = t.p.state.servers.get("s").reserve(Phase::Running).unwrap();
    assert_eq!(t.send(json!({"do": "parts", "id": "21", "on": []})).await.1["restart"], true);
    assert_eq!((command(&t), t.items().await[1]["parts"].clone()), (before, part(false)));
    drop(busy);
    assert_eq!(t.p.state.servers.get("s").state(), Phase::Stopped);
    t.ok(json!({"do": "parts", "id": "21", "on": ["server"]})).await;

    // Eine neue Fassung bringt die Reihenfolge und die Wahl nicht durcheinander
    steam(6).await;
    t.ok(json!({"do": "update"})).await;
    assert_eq!(start(&t)[1..], ["-mod=gm;@meine Mod;@20", "-config=server.cfg", "-serverMod=@21"]);
    t.ok(json!({"do": "parts", "id": "21", "on": []})).await;

    t.ok(json!({"do": "remove", "id": "20"})).await;
    assert_eq!(names(t.root().join("keys")), ["21_hand.bikey", "a3.bikey", "hand.bikey", "team.bikey", "zwei.bikey"], "21 braucht team.bikey noch");
    assert!(!t.root().join("@20").exists() && !t.root().join(folder(APP, "20")).exists());
    t.ok(json!({"do": "remove", "id": "21"})).await;
    assert_eq!(names(t.root().join("keys")), ["a3.bikey", "hand.bikey"]);
    assert_eq!(start(&t), ["-port=25565", "-mod=gm;@meine Mod", "-config=server.cfg"]);

    // Ohne Schlüssel kommt niemand hinein, das sagt das Panel gleich
    t.ok(json!({"do": "add", "id": "26"})).await;
    assert_eq!(t.items().await[0]["note"], NO_KEY);
    t.ok(json!({"do": "parts", "id": "26", "on": ["server"]})).await;
    assert_eq!(t.items().await[0]["note"], "");
    // Einen verschachtelten Startbefehl ändert das Panel nicht, sagt es aber
    let mut spec = servers::spec(&t.p.state, "s").unwrap();
    spec.cmd = Some("./arma3server_x64 $(cat mods)".into());
    servers::save_spec(&t.p.state, &spec).unwrap();
    t.ok(json!({"do": "add", "id": "20"})).await;
    assert!(t.p.state.servers.get("s").text().contains("versteht den Startbefehl nicht"));
    for bad in ["", "20 +quit", "20;21"] { assert_eq!(t.send(json!({"do": "add", "id": bad})).await.0, StatusCode::BAD_REQUEST, "{bad}"); }
}

#[tokio::test]
async fn scenarios() {
    let t = server("./arma3server_x64").await;
    t.ok(json!({"do": "add", "id": "22 23 24 25"})).await;
    assert_eq!(names(t.root().join("mpmissions")), ["SP_COOP_Mein_Einsatz_v3_05.Altis.pbo", "SP_COOP_Mein_Einsatz_v3_05_23.Altis.pbo"]);
    assert_eq!(t.read("mpmissions/SP_COOP_Mein_Einsatz_v3_05_23.Altis.pbo"), "23");
    let items = t.items().await;
    assert_eq!((&items[0]["version"], &items[0]["parts"], &items[0]["note"]), (&json!("SP_COOP_Mein_Einsatz_v3_05.Altis"), &json!([]), &json!("")));
    assert_eq!((&items[2]["note"], &items[3]["note"]), (&json!(NO_MAP), &json!(UNKNOWN)));
    assert_eq!(command(&t), "./arma3server_x64");

    // Nach einem Update heißt die Datei bei Steam anders, der alte Verweis zeigt ins Leere
    fs::remove_file(t.root().join(folder(APP, "22")).join("910167825029159163_legacy.bin")).unwrap();
    steam(6).await;
    t.ok(json!({"do": "update"})).await;
    assert_eq!(t.read("mpmissions/SP_COOP_Mein_Einsatz_v3_05.Altis.pbo"), "22");

    // Eine eigene Datei an derselben Stelle bleibt
    let own = t.root().join("mpmissions/SP_COOP_Mein_Einsatz_v3_05_23.Altis.pbo");
    fs::remove_file(&own).unwrap();
    fs::write(&own, "eigen").unwrap();
    for id in ["22", "23", "24", "25"] { t.ok(json!({"do": "remove", "id": id})).await; }
    assert_eq!(names(t.root().join("mpmissions")), ["SP_COOP_Mein_Einsatz_v3_05_23.Altis.pbo"]);
}

/// 300 Mods passen in den Startbefehl.
#[tokio::test]
async fn many_mods() {
    let t = server("./arma3server_x64 -mod=vn").await;
    let mut all: Vec<Entry> = (3_000_000_000u64..3_000_000_300).map(|id| Entry { id: id.to_string(), loaded: 1, ..Entry::default() }).collect();
    for e in &all { fs::create_dir_all(t.root().join(folder(APP, &e.id)).join("addons")).unwrap(); }
    let (dir, spec) = (servers::dir(&t.p.state, "s").unwrap(), servers::spec(&t.p.state, "s").unwrap());
    assert!(place(&dir, &mut all).unwrap().is_empty());
    enroll(&t.p.state, &spec, &all, true).await.unwrap();
    let args = start(&t);
    assert_eq!((args.len(), args[0].matches(";@30000").count(), args[0].len()), (1, 300, "-mod=vn".len() + 300 * 12));
}

#[test]
fn mission_names() {
    for (file, want) in [
        ("Dynamic%20Recon%20Ops%20-%20Altis.Altis.pbo", Some("Dynamic_Recon_Ops_-_Altis.Altis")), ("[%e5%8d%95%2f%e5%90%88]%20DUWS_T%20v2%2e0.Altis.pbo", Some("DUWS_T_v2_0.Altis")),
        ("After%20#2%20%7c%20SP.altis.PBO", Some("After_2_SP.altis")), ("co10.cup_Zargabad_a3.pbo", Some("co10.cup_Zargabad_a3")), ("1234_legacy.bin", None), ("ohne.pbo", None), ("%e5.Altis.pbo", None),
        ("a.b%2f..pbo", None), ("../../x.Al/tis.pbo", None), ("../../x.Altis.pbo", Some("x.Altis")), (".pbo", None), ("", None), ("ä%", None), ("a\";b.Altis.pbo", Some("a_b.Altis")),
    ] { assert_eq!(mission(file).map(|(n, m)| format!("{n}.{m}")).as_deref(), want, "{file}"); }
}
