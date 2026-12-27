use super::*;
use crate::{auth::testing::Panel, fetch::testing::internet, model::Role};
use axum::http::HeaderMap;

const GOOD: &str = "$2a$10$geheimer-schluessel";

/// Nimmt nur Schlüssel an, die mit `GOOD` beginnen.
async fn service() {
    internet(Router::new().route("/api.curseforge.com/v1/games/432", get(async |h: HeaderMap| {
        let ok = h.get("x-api-key").is_some_and(|k| k.to_str().unwrap().starts_with(GOOD));
        if ok { Ok(Json(json!({"data": {"id": 432}}))) } else { Err(StatusCode::FORBIDDEN) }
    }))).await;
}
async fn has(p: &Panel, who: &str) -> bool { p.get("/api/curseforge", &p.session(who)).await.1["set"].as_bool().unwrap() }
async fn put(p: &Panel, who: &str, key: &str) -> (StatusCode, Value) { p.post("/api/curseforge", &p.session(who), json!({ "key": key })).await }

#[tokio::test]
async fn each_profile_has_its_own() {
    service().await;
    let p = Panel::new();
    for u in ["eins", "zwei"] { p.user(u, Role::Admin); }
    p.user("lena", Role::User);
    assert_eq!(put(&p, "eins", &format!("  {GOOD} ")).await, (StatusCode::OK, json!({})));
    assert!(has(&p, "eins").await && !has(&p, "zwei").await);
    assert!(Key::of(&p.state, "eins").is_ok());
    assert_eq!(Key::of(&p.state, "zwei").err().unwrap().to_string(), HINT);
    assert_eq!(put(&p, "zwei", "falscher-schluessel").await, (StatusCode::BAD_REQUEST, json!({"error": "CurseForge lehnt den API-Schlüssel ab"})));
    for bad in ["kurz", "mit leerzeichen drin", "mit\nzeilenumbruch", "ümläute-gehen-nicht"] { assert_eq!(put(&p, "zwei", bad).await.0, StatusCode::BAD_REQUEST); }
    assert!(!has(&p, "zwei").await);
    assert_eq!(put(&p, "lena", GOOD).await.0, StatusCode::FORBIDDEN);
    assert_eq!(p.get("/api/curseforge", &p.session("lena")).await.0, StatusCode::FORBIDDEN);
    // Ein falscher Ersatz lässt den alten stehen, leer entfernt ihn
    put(&p, "eins", "falscher-schluessel").await;
    assert!(has(&p, "eins").await);
    put(&p, "eins", "").await;
    assert!(!has(&p, "eins").await);

    let log = p.audit();
    assert!(log.contains(&("eins".into(), "Eigenen CurseForge-Schlüssel hinterlegt".into(), "".into())));
    assert!(log.contains(&("eins".into(), "Eigenen CurseForge-Schlüssel entfernt".into(), "".into())));
    assert!(log.contains(&("lena".into(), "Eigenen CurseForge-Schlüssel hinterlegt".into(), "Dafür brauchst du Admin-Rechte".into())));
    assert!(!format!("{log:?}").contains("schluessel"));
    assert!(!format!("{:?}", Key::new(GOOD).unwrap().0).contains("geheim"));
}

#[tokio::test]
async fn dropped_when_someone_else_could_get_it() {
    service().await;
    let p = Panel::new();
    for u in ["chef", "eva"] { p.user(u, Role::Admin); }
    let chef = p.session("chef");
    let change = async |body: Value| {
        assert_eq!(put(&p, "eva", GOOD).await.0, StatusCode::OK);
        assert_eq!(p.post("/api/users", &chef, body).await.0, StatusCode::OK);
        Key::of(&p.state, "eva").is_ok()
    };
    assert!(change(json!({"name": "eva", "role": "admin"})).await, "nichts geändert");
    assert!(!change(json!({"name": "eva", "role": "admin", "password": "neues-passwort"})).await, "neues Passwort");
    assert!(!change(json!({"name": "eva", "role": "user"})).await, "herabgestuft");
    assert_eq!(p.post("/api/users", &chef, json!({"name": "eva", "role": "admin"})).await.0, StatusCode::OK);
    assert!(!has(&p, "eva").await, "wieder Admin");
    assert!(!change(json!({"name": "eva", "delete": true})).await, "gelöscht");
    // Das eigene Passwort ändern behält ihn
    assert_eq!(put(&p, "chef", GOOD).await.0, StatusCode::OK);
    let body = json!({"old": crate::auth::testing::PASSWORD, "new": "mein-neues-passwort"});
    assert_eq!(p.post("/api/password", &chef, body).await.0, StatusCode::OK);
    assert!(Key::of(&p.state, "chef").is_ok());
}
