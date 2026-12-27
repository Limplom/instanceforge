use super::*;
use crate::{auth::testing::Panel, fetch::testing::internet, model::Role, runtime::ContainerSpec};
use axum::{Json, Router, routing::post};
use std::time::Duration;

mod dayz_tests;

/// Nachgebauter Workshop-Download. Eintrag 6 schlägt immer fehl.
pub fn download(spec: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64> {
    let words: Vec<&str> = spec.command.iter().map(String::as_str).collect();
    assert!(words.contains(&"anonymous") == spec.account.is_none() && spec.ports.is_empty());
    let mut out = String::new();
    for w in words.windows(3).filter(|w| w[0] == "+workshop_download_item") {
        let (app, id) = (w[1], w[2]);
        if id == "6" { out += "ERROR! Download item 6 failed (Failure)."; continue; }
        let at = spec.files.join(folder(app.parse().unwrap(), id));
        if app == "4000" { let to = spec.files.join(addon(id)); std::fs::create_dir_all(&to).unwrap(); std::fs::write(to.join("x"), id).unwrap(); }
        else if app == "346110" { ark::tests::pack(&at, id); }
        else if app == "107410" { super::arma3::tests::download(&at, id); }
        else if app == "221100" { dayz_tests::fill(id, &at); } else {
            let info = |path: &str, text: &str| { let p = at.join("mods").join(path); std::fs::create_dir_all(&p).unwrap(); std::fs::write(p.join("mod.info"), text).unwrap(); };
            match id {
                "1" => info("Eins/42", "name=Mod Eins\r\nid=eins\r\nrequire=\\zwei,fehlt\r\n"),
                "2" => { info("Zwei/42", "\u{feff}name=Mod Zwei\nid=zwei\n"); std::fs::create_dir_all(at.join("mods/Zwei/common/media/maps/Insel, KY")).unwrap(); }
                "4" => info("Alt", "id=alt"),
                _ => { info("A/42.1", "id=a\nname=Variante A"); info("B/42", "id=b"); info("C/42", "id=x;y"); }
            }
        }
        out += &format!("Success. Downloaded item {id} to \"/server/x\" (1 bytes) ");
    }
    line(out);
    Ok(0)
}

/// Steam: 1 bis 6 gibt es, 10 ist eine Sammlung aus 1, 2, 404 und der Sammlung 11 mit 3 und wieder 10. 9 gehört zu einem anderen Spiel.
pub async fn steam(time: u64) {
    let ids = |body: &str| -> Vec<String> { body.split('&').skip(1).map(|p| p.split_once('=').unwrap().1.to_owned()).collect() };
    let item = move |id: String| match id.as_str() {
        "404" => json!({"publishedfileid": id, "result": 9}),
        _ => json!({"publishedfileid": id, "result": 1, "consumer_app_id": if id == "9" { 1 } else { 0 }, "title": format!("Titel {id}"), "preview_url": "https://bild/", "time_updated": time, "filename": super::arma3::tests::filename(&id)}),
    };
    let item = move |app: u32, id: String| { let mut j = item(id); if j["consumer_app_id"] == 0 { j["consumer_app_id"] = app.into(); } j };
    let app = APP.get();
    internet(Router::new()
        .route("/api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/", post(async move |body: String| Json(json!({"response": {"publishedfiledetails": ids(&body).into_iter().map(|i| item(app, i)).collect::<Vec<_>>()}}))))
        .route("/api.steampowered.com/ISteamRemoteStorage/GetCollectionDetails/v1/", post(async move |body: String| Json(json!({"response": {"collectiondetails": ids(&body).into_iter().map(|i| {
            let child = |id: &str, kind: u32| json!({"publishedfileid": id, "filetype": kind});
            match i.as_str() {
                "10" => json!({"publishedfileid": i, "result": 1, "children": [child("1", 0), child("2", 0), child("404", 0), child("11", 2)]}),
                "11" => json!({"publishedfileid": i, "result": 1, "children": [child("3", 0), child("10", 2)]}),
                _ => json!({"publishedfileid": i, "result": 9}),
            }
        }).collect::<Vec<_>>()}}))))).await;
}
thread_local!(static APP: std::cell::Cell<u32> = const { std::cell::Cell::new(4000) });

pub struct Test { pub p: Panel, pub chef: String }
impl Test {
    pub async fn new(game: &str, app: u32) -> Self {
        APP.set(app);
        steam(5).await;
        let p = Panel::new();
        p.user("chef", Role::Admin);
        let chef = p.session("chef");
        let spec = json!({"name": "s", "type": "steam", "game": game, "appid": 5, "cmd": "./x", "port": 25565, "ram": null, "cores": null}).to_string();
        p.state.db.lock().execute("INSERT INTO servers (name, spec) VALUES ('s', ?1)", [spec]).unwrap();
        std::fs::create_dir_all(p.state.config.data.join("servers/s")).unwrap();
        Self { p, chef }
    }
    pub async fn send(&self, j: Value) -> (StatusCode, Value) { self.p.post("/api/servers/s/addons", &self.chef, j).await }
    pub async fn ok(&self, j: Value) -> Value {
        let (code, j) = self.send(j).await;
        assert_eq!(code, StatusCode::OK, "{j}");
        for _ in 0..400 {
            if self.p.state.servers.get("s").state() == Phase::Stopped { return j; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("lädt noch immer: {}", self.p.state.servers.get("s").text());
    }
    pub async fn items(&self) -> Vec<Value> { self.p.get("/api/servers/s/addons", &self.chef).await.1["items"].as_array().unwrap().clone() }
    pub fn root(&self) -> std::path::PathBuf { self.p.state.config.data.join("servers/s") }
    pub fn read(&self, path: &str) -> String { std::fs::read_to_string(self.root().join(path)).unwrap_or_default() }
    async fn config(&self) -> [String; 3] {
        let all = self.p.get("/api/servers/s/config", &self.chef).await.1;
        ["WorkshopItems", "Mods", "Map"].map(|k| all.as_array().unwrap().iter().find(|s| s["key"] == k).unwrap()["value"].as_str().unwrap_or_default().to_owned())
    }
}

#[test]
fn numbers() {
    for ok in ["123", " 123 ", "https://steamcommunity.com/sharedfiles/filedetails/?id=123", "https://steamcommunity.com/workshop/filedetails/?l=german&id=123&searchtext=x"] { assert_eq!(number(ok).unwrap(), "123", "{ok}"); }
    for bad in ["", "12a", "../1", "1 +quit", "https://evil.example/?id=123", "https://steamcommunity.com/id/kim", "https://steamcommunity.com/?id=1+%2Bquit", "123456789012345678901"] { assert!(number(bad).is_err(), "{bad}"); }
}

#[tokio::test]
async fn garrys_mod() {
    let t = Test::new("gmod", 4000).await;
    let j = t.ok(json!({"do": "add", "id": "https://steamcommunity.com/sharedfiles/filedetails/?id=10"})).await;
    assert_eq!((&j["missing"], &j["loading"]), (&json!(["404"]), &json!(true)));
    let items = t.items().await;
    assert_eq!(items.iter().map(|i| (i["id"].as_str().unwrap(), i["title"].as_str().unwrap(), i["missing"].as_bool().unwrap())).collect::<Vec<_>>(), [("1", "Titel 1", false), ("2", "Titel 2", false), ("3", "Titel 3", false)]);
    assert_eq!(t.read("garrysmod/addons/workshop_2/x"), "2");
    assert_eq!(t.read(LUA).matches("resource.AddWorkshop(\"").count(), 3);

    // Was fehlschlägt, bleibt als fehlend stehen
    std::fs::create_dir(t.root().join("garrysmod/addons/eigenes")).unwrap();
    t.ok(json!({"do": "add", "id": "6"})).await;
    assert_eq!(t.items().await[3]["missing"], true);
    assert!(t.p.state.servers.get("s").text().contains("1 Mods ließen sich nicht laden"));
    assert!(!t.read(LUA).contains("\"6\""));

    // Neue Fassung: nur bei Bedarf laden
    std::fs::write(t.root().join("garrysmod/addons/workshop_1/x"), "alt").unwrap();
    t.ok(json!({"do": "update"})).await;
    assert_eq!(t.read("garrysmod/addons/workshop_1/x"), "alt");
    steam(6).await;
    t.ok(json!({"do": "update"})).await;
    assert_eq!(t.read("garrysmod/addons/workshop_1/x"), "1");

    for id in ["1", "2", "3", "6"] { t.ok(json!({"do": "remove", "id": id, "title": "Weg"})).await; }
    assert!(t.items().await.is_empty() && !t.root().join(LUA).exists() && !t.root().join(folder(4000, "1")).exists());
    assert_eq!(std::fs::read_dir(t.root().join("garrysmod/addons")).unwrap().count(), 1, "Eigenes bleibt");
    assert!(t.p.audit().iter().any(|a| a.1 == "Mod entfernt: Weg"));

    for (bad, code) in [(json!({"do": "add", "id": "404"}), 404), (json!({"do": "add", "id": "9"}), 404), (json!({"do": "add", "id": "x"}), 400), (json!({"do": "remove", "id": "../.."}), 400), (json!({"do": "parts", "id": "1", "on": []}), 404)] {
        assert_eq!(t.send(bad.clone()).await.0.as_u16(), code, "{bad}");
        assert_eq!(t.p.state.servers.get("s").state(), Phase::Stopped);
    }
    let _busy = t.p.state.servers.get("s").reserve(Phase::Running).unwrap();
    assert_eq!(t.send(json!({"do": "add", "id": "1"})).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn project_zomboid() {
    let t = Test::new("pz", 108600).await;
    t.ok(json!({"do": "add", "id": "1"})).await;
    assert_eq!(t.items().await[0]["needs"], json!(["fehlt", "zwei"]));
    t.ok(json!({"do": "add", "id": "2"})).await;
    let [items, mods, maps] = t.config().await;
    assert_eq!((items.as_str(), mods.as_str(), maps.as_str()), ("1;2", "\\eins;\\zwei", "Insel, KY;Muldraugh, KY"));
    assert_eq!(t.items().await[0]["needs"], json!(["fehlt"]));

    // Mehrere Mods in einem Eintrag: Der Benutzer wählt
    t.ok(json!({"do": "add", "id": "3"})).await;
    assert_eq!(t.items().await[2]["parts"], json!([{"id": "a", "name": "Variante A", "on": false}, {"id": "b", "name": "b", "on": false}]));
    t.ok(json!({"do": "parts", "id": "3", "on": ["b"]})).await;
    t.ok(json!({"do": "update"})).await;
    assert_eq!(t.config().await[1], "\\eins;\\zwei;\\b");
    t.ok(json!({"do": "remove", "id": "2"})).await;
    let [items, mods, maps] = t.config().await;
    assert_eq!((items.as_str(), mods.as_str(), maps.as_str()), ("1;3", "\\eins;\\b", "Muldraugh, KY"));

    // Von Hand eingetragene Nummern erscheinen auch, `update` lädt sie
    t.p.post("/api/servers/s/config", &t.chef, json!({"WorkshopItems": "1;3;2"})).await;
    assert_eq!(t.items().await[2]["missing"], true);
    t.ok(json!({"do": "update"})).await;
    assert_eq!((t.items().await[2]["title"].clone(), t.config().await[1].as_str()), (json!("Titel 2"), "\\eins;\\b;\\zwei"));

    // Mods für Build 41 lädt der Server mit Build 42 nicht
    t.ok(json!({"do": "add", "id": "4"})).await;
    let item = t.items().await[3].clone();
    assert!(item["note"].as_str().unwrap().starts_with("Nur für Build 41") && item["parts"][0]["on"] == false);
    let mut spec = servers::spec(&t.p.state, "s").unwrap();
    spec.steam.beta = Some("legacy41".into());
    servers::save_spec(&t.p.state, &spec).unwrap();
    t.ok(json!({"do": "parts", "id": "4", "on": ["alt"]})).await;
    assert_eq!((t.items().await[3]["note"].clone(), t.config().await[1].as_str()), (json!(""), "\\eins;\\b;\\zwei;alt"));
}

/// Arma 3 und DayZ: Steam gibt die Mods nur dem Konto, das zum Server gehört.
#[tokio::test]
async fn items_that_need_an_account() {
    let t = Test::new("arma3", 107_410).await;
    let (code, j) = t.send(json!({"do": "add", "id": "1"})).await;
    assert_eq!((code, j["error"].as_str().unwrap().contains("auf dein Steam-Konto um")), (StatusCode::BAD_REQUEST, true), "{j}");
    let own = |who: &str| {
        let spec = json!({"name": "s", "type": "steam", "game": "arma3", "appid": 5, "cmd": "./x", "port": 25565, "ram": null, "cores": null, "account": who}).to_string();
        t.p.state.db.lock().execute("UPDATE servers SET spec = ?1", [spec]).unwrap();
    };
    own("zwei");
    assert_eq!(t.send(json!({"do": "add", "id": "1"})).await.0, StatusCode::FORBIDDEN, "fremdes Konto");
    own("chef");
    t.ok(json!({"do": "add", "id": "1"})).await;
    assert!(t.p.state.servers.get("s").text().contains("kein Steam-Konto angemeldet"));
    let profile = t.p.state.config.data.join("accounts/profil-chef");
    std::fs::create_dir_all(profile.join("steam")).unwrap();
    std::fs::write(profile.join("steam.json"), r#"{"user":"kim"}"#).unwrap();
    t.ok(json!({"do": "update"})).await;
    let log = t.p.state.servers.get("s").text();
    assert!(log.contains("Success. Downloaded item 1") && !log.contains("kim"), "{log}");
    assert_eq!(t.items().await[0]["missing"], false);
}

#[tokio::test]
async fn ark_mods() {
    let t = Test::new("ark", 346_110).await;
    let set = |j: Value| { let t = &t; async move { t.p.post("/api/servers/s/config", &t.chef, j).await } };
    let get = async |key: &str| t.p.get("/api/servers/s/config", &t.chef).await.1.as_array().unwrap().iter().find(|s| s["key"] == key).unwrap()["value"].as_str().unwrap_or_default().to_owned();
    let mods = t.root().join("ShooterGame/Content/Mods");
    let spec = json!({"name": "s", "type": "steam", "game": "ark", "appid": 5, "cmd": "./x TheIsland?A=B -Port=1", "port": 25565, "ram": null, "cores": null}).to_string();
    t.p.state.db.lock().execute("UPDATE servers SET spec = ?1", [spec]).unwrap();

    // Von Hand Eingetragenes behält seinen Platz und zählt erst als geladen, wenn die Dateien da sind
    assert_eq!(set(json!({"ActiveMods": "5"})).await.0, StatusCode::OK);
    assert_eq!((t.items().await[0]["id"].clone(), t.items().await[0]["missing"].clone()), (json!("5"), json!(true)));
    t.ok(json!({"do": "add", "id": "10"})).await;
    assert_eq!(get("ActiveMods").await, "5,1,2");
    t.ok(json!({"do": "update"})).await;
    assert!(t.items().await.iter().all(|i| i["missing"] == false), "{}", t.p.state.servers.get("s").text());
    assert_eq!(std::fs::read(mods.join("1/Ordner/Datei.uasset")).unwrap(), ark::tests::content());
    assert!(mods.join("1.mod").is_file() && !mods.join("1/Ordner/Datei.uasset.uncompressed_size").exists());
    assert!(!t.root().join("steamapps/workshop").exists() && !mods.join("1.neu").exists(), "nichts liegt doppelt");

    // Gelöschtes fällt auf und kommt mit dem nächsten Update zurück
    std::fs::remove_file(mods.join("1.mod")).unwrap();
    assert_eq!(t.items().await.iter().filter(|i| i["missing"] == true).count(), 1);
    t.ok(json!({"do": "update"})).await;
    assert!(mods.join("1.mod").is_file());

    // Eine Karte gehört in den Startbefehl, nicht in die Liste
    let item = t.items().await.into_iter().find(|i| i["id"] == "3").unwrap();
    assert!(item["note"].as_str().unwrap().ends_with(": /Game/Mods/3/Insel_P"), "{item}");
    assert_eq!(set(json!({"map": "/Game/Mods/3/Insel_P"})).await.0, StatusCode::OK);
    assert_eq!(t.items().await.into_iter().find(|i| i["id"] == "3").unwrap()["note"], "");
    t.ok(json!({"do": "remove", "id": "3"})).await;
    assert_eq!(get("map").await, "TheIsland");

    // Beschädigt: Die Meldung steht am Eintrag, und in die Liste kommt er nicht
    t.ok(json!({"do": "add", "id": "4"})).await;
    let item = t.items().await.into_iter().find(|i| i["id"] == "4").unwrap();
    assert_eq!((&item["missing"], &item["note"]), (&json!(true), &json!("Die geladenen Dateien sind beschädigt")));
    assert!(t.p.state.servers.get("s").text().contains("Titel 4: Die geladenen Dateien sind beschädigt") && !mods.join("4.neu").exists());
    for id in ["4", "1"] { t.ok(json!({"do": "remove", "id": id})).await; }
    assert_eq!(get("ActiveMods").await, "5,2");
    assert!(!mods.join("1").exists() && !mods.join("1.mod").exists() && mods.join("2.mod").exists());

    // Lange Listen passen auch
    let long = (0..100).map(|i| (1_000_000_000u64 + i).to_string()).collect::<Vec<_>>().join(",");
    assert_eq!(set(json!({"ActiveMods": long})).await.0, StatusCode::OK);
}
