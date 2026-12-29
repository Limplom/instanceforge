use super::{testing::{PASSWORD, Panel, post}, twofactor, users::create_first_admin};
use crate::{audit, model::Role};
use axum::{body::Body, http::{Request, StatusCode, header::COOKIE}};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const OK: StatusCode = StatusCode::OK;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const ANON: StatusCode = StatusCode::UNAUTHORIZED;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const MISSING: StatusCode = StatusCode::NOT_FOUND;

#[tokio::test]
async fn login_me_logout() {
    let p = Panel::new();
    p.user("lena", Role::User);
    assert_eq!(p.get("/api/me", "").await, (ANON, json!({ "error": "Bitte anmelden" })));
    assert_eq!(p.get("/api/me", "instanceforge_session=erfunden").await.0, ANON);

    let (code, set) = p.login("lena", PASSWORD).await;
    assert_eq!(code, OK);
    for part in ["; HttpOnly", "; SameSite=Strict", "; Path=/", "; Max-Age=2592000"] {
        assert!(set.contains(part), "{part} fehlt in {set}");
    }
    let cookie = set.split(';').next().unwrap();
    assert_eq!(p.get("/api/me", &format!("a=b; {cookie}")).await, (OK, json!({ "name": "lena", "role": "user", "mode": "", "color": "", "lang": "", "version": env!("CARGO_PKG_VERSION") })));

    // In der Datenbank steht nicht das Token selbst, und der Ablauf liegt 30 Tage voraus
    let (stored, expires): (String, i64) =
        p.state.db.lock().query_row("SELECT token_hash, expires FROM sessions", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(stored.len(), 64);
    assert!(!cookie.contains(&stored));
    assert!((expires - audit::now() - 30 * 86400).abs() < 5);
    assert_eq!(p.get("/api/me", &format!("instanceforge_session={stored}")).await.0, ANON);

    assert_eq!(p.post("/api/logout", cookie, json!({})).await.0, OK);
    assert_eq!(p.get("/api/me", cookie).await.0, ANON);
    assert_eq!(p.post("/api/logout", cookie, json!({})).await.0, ANON);
}

/// Das Cookie bekommt jede Webseite auf einem anderen Port derselben Adresse. Allein darf es nichts wert sein.
#[tokio::test]
async fn cookie_alone_is_worthless() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.server("mc");
    let (chef, other) = (p.session("chef"), p.session("chef"));
    let get = |path: &str, cookie: &str, key: Option<&str>| {
        let mut r = Request::get(path).header(COOKIE, cookie);
        if let Some(k) = key { r = r.header("x-key", k); }
        r.body(Body::empty()).unwrap()
    };
    for key in [None, Some(""), Some("falsch"), Some(chef.split('=').nth(1).unwrap())] {
        for path in ["/api/me", "/api/users", "/probe/mc", "/api/servers/mc/backups/x", "/api/servers/mc/backups/x/link"] { assert_eq!(p.send_plain(get(path, &chef, key)).await.0, ANON, "{path} {key:?}"); }
    }
    assert_eq!(p.send_plain(super::testing::post("/api/users", &chef, "{}".into())).await.0, ANON);
    assert_eq!(p.send_plain(super::testing::post("/api/logout", &chef, "{}".into())).await.0, ANON);
    assert_eq!(p.send_plain(get("/img/x", &chef, None)).await.0, MISSING, "Bilder ruft der Browser selbst ab");
    assert_eq!(p.send_plain(get("/img/x", "", None)).await.0, ANON);

    // Ein Link gilt nur für diesen Pfad und diese Sitzung
    let path = "/api/servers/mc/backups/mc_2020-01-01_00-00-00.tar.gz";
    let link = p.get(&format!("{path}/link"), &chef).await.1["link"].as_str().unwrap().to_owned();
    let with = |path: &str| format!("{path}?link={link}");
    assert_eq!(p.send_plain(get(&with(path), &chef, None)).await.0, MISSING, "angemeldet, nur die Datei fehlt");
    for (path, cookie) in [(with(path), other.as_str()), (with(path), ""), (with("/api/users"), &chef), (with("/api/servers/mc/backups"), &chef), (format!("{path}?link="), &chef), (path.to_owned(), &chef)] {
        assert_eq!(p.send_plain(get(&path, cookie, None)).await.0, ANON, "{path}");
    }
    assert_eq!(p.get("/api/me", &chef).await.0, OK);
}

#[tokio::test]
async fn sessions_per_user_are_limited() {
    let p = Panel::new();
    p.user("lena", Role::User);
    let first = p.session("lena");
    let hash: String = p.state.db.lock().query_row("SELECT hash FROM users WHERE name = 'lena'", [], |r| r.get(0)).unwrap();
    for _ in 0..60 { super::session::open(&p.state.db.lock(), "lena", &hash).unwrap().unwrap(); }
    let count: i64 = p.state.db.lock().query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 50);
    assert_eq!(p.get("/api/me", &first).await.0, ANON);
}

#[tokio::test]
async fn expired_session_is_rejected() {
    let p = Panel::new();
    p.user("anna", Role::Admin);
    let anna = p.session("anna");
    p.state.db.lock().execute("UPDATE sessions SET expires = ?1", [audit::now()]).unwrap();
    assert_eq!(p.get("/api/me", &anna).await.0, ANON);
}

#[tokio::test]
async fn wrong_logins_are_slow_and_look_alike() {
    let p = Panel::new();
    p.user("paul", Role::User);
    let mut bodies = vec![];
    for name in ["paul", "niemand"] {
        let start = Instant::now();
        let (code, _, body) = p.send(post("/api/login", "", json!({ "name": name, "password": "falsch-falsch" }).to_string())).await;
        assert_eq!(code, ANON);
        assert!(start.elapsed() >= Duration::from_millis(300));
        bodies.push(body);
    }
    assert_eq!(bodies[0], bodies[1]);
    for broken in ["", "[]", "{\"name\":5,\"password\":null}"] {
        assert_eq!(p.send(post("/api/login", "", broken.into())).await.0, ANON, "{broken}");
    }
}

#[tokio::test]
async fn aborted_login_still_counts() {
    let p = Panel::new();
    p.user("abbruch", Role::User);
    let wrong = post("/api/login", "", json!({ "name": "abbruch", "password": "falsch-falsch" }).to_string());
    assert!(tokio::time::timeout(Duration::from_millis(20), p.send(wrong)).await.is_err());
    for _ in 0..100 {
        if !p.audit().is_empty() { break }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(p.audit(), [("abbruch".into(), audit::LOGIN.into(), "Name oder Passwort falsch".into())]);
}

#[tokio::test]
async fn writes_need_the_panel_header() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    let chef = p.session("chef");
    for path in ["/api/login", "/api/logout", "/api/password", "/api/users", "/api/servers/mc/users"] {
        for value in [None, Some("0")] {
            for method in ["POST", "PUT", "DELETE"] {
                let mut r = Request::builder().method(method).uri(path).header(COOKIE, &chef);
                if let Some(v) = value { r = r.header("X-Panel", v) }
                assert_eq!(p.send(r.body(Body::from("{}")).unwrap()).await.0, DENIED, "{method} {path} {value:?}");
            }
        }
    }
    assert_eq!(p.get("/api/me", &chef).await.0, OK, "GET geht ohne, und die Sitzung lebt noch");
}

#[tokio::test]
async fn only_admins_manage_users() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.user("anna", Role::User);
    p.server("mc");
    let anna = p.session("anna");
    let denied = (DENIED, json!({ "error": "Dafür brauchst du Admin-Rechte" }));
    assert_eq!(p.get("/api/users", &anna).await, denied);
    assert_eq!(p.post("/api/users", &anna, json!({ "name": "anna2", "role": "admin", "password": "12345678" })).await, denied);
    p.grant("anna", "mc", "start");
    assert_eq!(p.get("/api/servers/mc/users", &anna).await, denied);
    assert_eq!(p.post("/api/servers/mc/users", &anna, json!({ "name": "anna", "rights": ["files"] })).await, denied);
    for path in ["/api/users", "/api/access", "/api/servers/mc/users"] {
        assert_eq!(p.post(path, "", json!({})).await.0, ANON);
    }
    let (_, users) = p.get("/api/users", &p.session("chef")).await;
    assert_eq!(users, json!([
        { "name": "chef", "role": "admin", "main": false, "twofactor": false, "password": null, "servers": [] },
        { "name": "anna", "role": "user", "main": false, "twofactor": false, "password": null, "servers": ["mc"] },
    ]));
    let log = p.audit();
    assert_eq!(log.len(), 2, "abgelehnte Versuche stehen im Protokoll");
    assert_eq!(log[1], ("anna".into(), "Rechte von anna geändert: Dateien".into(), "Dafür brauchst du Admin-Rechte".into()));
}

#[tokio::test]
async fn user_changes_end_sessions() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.user("anna", Role::User);
    p.server("mc");
    let chef = p.session("chef");
    let set = async |body: Value| assert_eq!(p.post("/api/users", &chef, body.clone()).await.0, OK, "{body}");

    let anna = p.session("anna");
    set(json!({ "name": "anna", "role": "user" })).await;
    set(json!({ "name": "anna", "role": "user", "password": "" })).await;
    assert_eq!(p.get("/api/me", &anna).await.0, OK, "nichts geändert, Sitzung bleibt");

    p.grant("anna", "mc", "start");
    set(json!({ "name": "anna", "role": "admin" })).await;
    assert_eq!(p.get("/api/me", &anna).await.0, ANON, "Rollenwechsel");
    let anna = p.session("anna");
    set(json!({ "name": "anna", "role": "user" })).await;
    assert_eq!(p.get("/api/me", &anna).await.0, ANON, "Herabstufung");
    assert_eq!(p.get("/probe/mc", &p.session("anna")).await.0, MISSING, "alte Zuweisung lebt nicht wieder auf");

    let anna = p.session("anna");
    set(json!({ "name": "anna", "role": "user", "password": "ganz-neues" })).await;
    assert_eq!(p.get("/api/me", &anna).await.0, ANON, "neues Passwort");
    assert_eq!(p.login("anna", PASSWORD).await.0, ANON);
    assert_eq!(p.login("anna", "ganz-neues").await.0, OK);

    let anna = p.session("anna");
    set(json!({ "name": "anna", "delete": true })).await;
    assert_eq!(p.get("/api/me", &anna).await.0, ANON, "gelöscht");
    assert_eq!(p.get("/api/me", &chef).await.0, OK);
}

#[tokio::test]
async fn own_password_keeps_only_current_session() {
    let p = Panel::new();
    p.user("mia", Role::Admin);
    let (here, there) = (p.session("mia"), p.session("mia"));
    let change = async |old: &str, new: &str| p.post("/api/password", &here, json!({ "old": old, "new": new })).await;
    assert_eq!(change("falsch-falsch", "neues-passwort").await, (BAD, json!({ "error": "Altes Passwort falsch" })));
    assert_eq!(change(PASSWORD, "kurz").await, (BAD, json!({ "error": "Passwort: mindestens 8 Zeichen" })));
    assert_eq!(p.get("/api/me", &there).await.0, OK);
    assert_eq!(change(PASSWORD, "neues-passwort").await, (OK, json!({})));
    assert_eq!(p.get("/api/me", &here).await.0, OK);
    assert_eq!(p.get("/api/me", &there).await.0, ANON);
    assert_eq!(p.login("mia", "neues-passwort").await.0, OK);
}

#[tokio::test]
async fn an_admin_always_remains() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.user("vize", Role::Admin);
    let (chef, vize) = (p.session("chef"), p.session("vize"));
    for body in [json!({ "name": "chef", "delete": true }), json!({ "name": "chef", "role": "user" })] {
        assert_eq!(p.post("/api/users", &chef, body).await, (BAD, json!({ "error": "Das eigene Konto kann hier nicht geändert werden" })));
    }
    // Beide stufen sich gleichzeitig herab: Nur eine Anfrage darf durchgehen, auch wenn beide schon angemeldet sind
    let (a, b) = tokio::join!(
        p.post("/api/users", &chef, json!({ "name": "vize", "role": "user", "password": "12345678" })),
        p.post("/api/users", &vize, json!({ "name": "chef", "role": "user", "password": "12345678" })),
    );
    assert_eq!([a.0, b.0].iter().filter(|c| **c == OK).count(), 1, "{a:?} {b:?}");
    let admins: i64 = p.state.db.lock().query_row("SELECT count(*) FROM users WHERE role = 'admin'", [], |r| r.get(0)).unwrap();
    assert_eq!(admins, 1);
}

#[tokio::test]
async fn nobody_else_changes_the_main_account() {
    let p = Panel::new();
    create_first_admin(&p.state, Some("erstes-passwort".into())).await.unwrap();
    p.user("eva", Role::Admin);
    let (admin, eva) = (p.session("admin"), p.session("eva"));
    for body in [json!({ "delete": true }), json!({ "role": "user" }), json!({ "role": "admin" }), json!({ "role": "admin", "password": "anderes-passwort" })] {
        let mut body = body;
        body["name"] = "admin".into();
        assert_eq!(p.post("/api/users", &eva, body).await, (StatusCode::FORBIDDEN, json!({ "error": "Das Hauptkonto kann nur sein Besitzer ändern" })));
    }
    assert_eq!(p.get("/api/users", &admin).await.1[0]["main"], true);
    assert_eq!(p.post("/api/password", &admin, json!({ "old": "erstes-passwort", "new": "zweites-passwort" })).await.0, OK);
    assert_eq!(p.post("/api/users", &admin, json!({ "name": "eva", "role": "user" })).await.0, OK, "umgekehrt geht es");
}

#[tokio::test]
async fn invalid_users_are_rejected() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    let chef = p.session("chef");
    for (body, error) in [
        (json!({ "name": "a", "role": "user", "password": "12345678" }), "Name: 2 bis 32 Zeichen, ohne Leerzeichen"),
        (json!({ "name": "../x", "role": "user", "password": "12345678" }), "Name: 2 bis 32 Zeichen, ohne Leerzeichen"),
        (json!({ "role": "user" }), "Name: 2 bis 32 Zeichen, ohne Leerzeichen"),
        (json!({ "name": "neu", "role": "root", "password": "12345678" }), "Unbekannte Rolle"),
        (json!({ "name": "neu", "role": "user" }), "Passwort: mindestens 8 Zeichen"),
        (json!({ "name": "neu", "role": "user", "password": "1234567" }), "Passwort: mindestens 8 Zeichen"),
        (json!({ "name": "neu", "role": "user", "password": 12345678 }), "Ungültige Anfrage"),
        (json!(["kein", "Objekt"]), "Ungültige Anfrage"),
    ] {
        assert_eq!(p.post("/api/users", &chef, body.clone()).await, (BAD, json!({ "error": error })), "{body}");
    }
    assert_eq!(p.get("/api/users", &chef).await.1.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn foreign_and_missing_servers_look_alike() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.user("anna", Role::User);
    p.server("mc");
    p.server("gmod");
    let (chef, anna) = (p.session("chef"), p.session("anna"));
    p.grant("anna", "mc", "");

    let ask = async |path: &str, cookie: &str| p.send(Request::get(path).header(COOKIE, cookie).body(Body::empty()).unwrap()).await;
    assert_eq!(ask("/probe/mc", &anna).await.2, b"mc");
    let foreign = ask("/probe/gmod", &anna).await;
    assert_eq!((foreign.0, foreign.2.as_slice()), (MISSING, "{\"error\":\"Server nicht gefunden\"}".as_bytes()));
    for path in ["/probe/fehlt", "/probe/MC", "/probe/%ff", "/probe/..%2Fmc"] {
        assert_eq!(ask(path, &anna).await, foreign, "{path}");
    }
    assert_eq!(ask("/probe/gmod", &chef).await.0, OK);
    assert_eq!(ask("/probe/fehlt", &chef).await, foreign);
    assert_eq!(ask("/probe/mc", "").await.0, ANON);
}

#[tokio::test]
async fn audit_has_no_secrets() {
    let p = Panel::new();
    p.user("eva", Role::Admin);
    let secrets = ["Geheim-im-Namen", "Geheim-falsch", "Geheim-neu-1", "Geheim-neu-2", PASSWORD];
    p.login(secrets[0], secrets[1]).await; // Passwort versehentlich ins Namensfeld getippt
    p.login("eva", secrets[1]).await;
    let (_, set) = p.login("eva", PASSWORD).await;
    let eva = set.split(';').next().unwrap();
    p.post("/api/password", eva, json!({ "old": secrets[1], "new": secrets[2] })).await;
    p.post("/api/password", eva, json!({ "old": PASSWORD, "new": secrets[2] })).await;
    p.post("/api/users", eva, json!({ "name": "neu", "role": "user", "password": secrets[3] })).await;
    p.post("/api/users", eva, json!({ "name": "neu", "role": "admin" })).await;
    p.post("/api/users", eva, json!({ "name": "neu", "delete": true })).await;
    p.send(post("/api/users", eva, format!("{{kaputt {}", secrets[3]))).await;
    p.post("/api/logout", eva, json!({})).await;

    let wrong = "Name oder Passwort falsch";
    let expected = [
        ("unbekannt", audit::LOGIN, wrong),
        ("eva", audit::LOGIN, wrong),
        ("eva", audit::LOGIN, ""),
        ("eva", "Eigenes Panel-Passwort geändert", "Altes Passwort falsch"),
        ("eva", "Eigenes Panel-Passwort geändert", ""),
        ("eva", "Benutzer neu angelegt (Benutzer, neues Passwort)", ""),
        ("eva", "Benutzer neu geändert (Admin)", ""),
        ("eva", "Benutzer neu gelöscht", ""),
        ("eva", "Unvollständige oder ungültige Anfrage", "Ungültige Anfrage"),
        ("eva", "Vom Panel abgemeldet", ""),
    ];
    let log = p.audit();
    assert_eq!(log, expected.map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned())));
    let token = eva.split('=').nth(1).unwrap();
    let text = format!("{log:?}");
    for s in secrets.iter().copied().chain([token, "argon2"]) {
        assert!(!text.contains(s), "{s} steht im Protokoll");
    }
}

#[tokio::test]
async fn first_admin_is_created_once() {
    let p = Panel::new();
    assert!(create_first_admin(&p.state, Some("kurz".into())).await.is_err());
    let password = create_first_admin(&p.state, None).await.unwrap().expect("erzeugtes Passwort");
    assert_eq!(password.len(), 20);
    assert_eq!(p.login("admin", &password).await.0, OK);
    assert!(create_first_admin(&p.state, Some("anderes-passwort".into())).await.unwrap().is_none());
    assert_eq!(p.login("admin", "anderes-passwort").await.0, ANON);

    let p = Panel::new();
    assert!(create_first_admin(&p.state, Some("vorgegeben".into())).await.unwrap().is_none(), "vorgegebenes Passwort nie ausgeben");
    assert_eq!(p.login("admin", "vorgegeben").await.0, OK);
}

/// Aussehen und Sprache wählt jedes Profil für sich, die Auslastung des Rechners sehen nur Admins.
#[tokio::test]
async fn own_look_and_password() {
    let p = Panel::new();
    p.user("chef", Role::Admin);
    p.user("anna", Role::User);
    let (chef, anna) = (p.session("chef"), p.session("anna"));
    assert_eq!(p.post("/api/me", &anna, json!({ "mode": "dunkel", "color": "ozean", "lang": "en" })).await.0, OK);
    let look = |v: Value| (v["mode"].clone(), v["color"].clone(), v["lang"].clone());
    assert_eq!(look(p.get("/api/me", &anna).await.1), (json!("dunkel"), json!("ozean"), json!("en")));
    assert_eq!(look(p.get("/api/me", &chef).await.1), (json!(""), json!(""), json!("")));
    for bad in ["<b>", "Ä", "sehr-lange-farbe-namens-x"] { assert_eq!(p.post("/api/me", &anna, json!({ "color": bad })).await.0, StatusCode::BAD_REQUEST); }
    assert_eq!(p.post("/api/me", "", json!({ "mode": "hell" })).await.0, ANON);
    assert_eq!(p.post("/api/password", &anna, json!({ "old": PASSWORD, "new": "ganz-neues-1" })).await.0, OK);
    assert_eq!((p.get("/api/stats", &anna).await.0, p.get("/api/stats", &chef).await.0), (StatusCode::FORBIDDEN, OK));
}

#[tokio::test]
async fn behind_https_proxy() {
    use axum::{body::Body, extract::ConnectInfo, http::{Request, header::SET_COOKIE}};
    let p = Panel::new();
    p.user("proxy", Role::Admin);
    let login = async |peer: &str, forwarded: &str, proto: &str, password: &str| {
        let body = json!({"name": "proxy", "password": password}).to_string();
        let mut r = Request::post("/api/login").header("x-panel", "1").header("x-forwarded-for", forwarded).header("x-forwarded-proto", proto).body(Body::from(body)).unwrap();
        r.extensions_mut().insert(ConnectInfo(format!("{peer}:1").parse::<std::net::SocketAddr>().unwrap()));
        let (code, headers, _) = p.send(r).await;
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert!(!headers["x-web"].is_empty(), "daran merkt ein offener Tab, dass das Panel neu ist");
        assert!(headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
        assert!(!headers["content-security-policy"].to_str().unwrap().split([' ', ';']).any(|w| w == "'unsafe-inline'" || w == "https:"), "nur bekannte Quellen");
        (code, headers.get(SET_COOKIE).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default())
    };
    assert!(login("127.0.0.1", "203.0.113.7", "https", PASSWORD).await.1.ends_with("; Secure"));
    assert!(!login("127.0.0.1", "203.0.113.7", "http", PASSWORD).await.1.contains("Secure"));
    for _ in 0..10 { assert_eq!(login("127.0.0.1", "192.0.2.9, 203.0.113.7", "https", "falsch-geraten").await.0, StatusCode::UNAUTHORIZED); }
    assert_eq!(login("127.0.0.1", "203.0.113.7", "https", PASSWORD).await.0, StatusCode::TOO_MANY_REQUESTS, "auch mit richtigem Passwort");
    assert_eq!(login("127.0.0.1", "192.0.2.9", "https", PASSWORD).await.0, StatusCode::OK, "nur der letzte Eintrag zählt");
    // Wer nicht vom selben Rechner kommt, kann sich keine Adresse aussuchen
    assert_eq!(login("203.0.113.7", "192.0.2.10", "https", PASSWORD).await.0, StatusCode::TOO_MANY_REQUESTS);
}

/// Eine vorher begonnene Anfrage darf nach dem Ende der Sitzung nichts mehr bewirken.
#[tokio::test]
async fn held_back_requests_end_with_the_session() {
    use futures_util::{StreamExt, stream};
    let p = Panel::new();
    p.user("chef", Role::Admin);
    let ends = ["UPDATE users SET role = role", "DELETE FROM sessions", "DELETE FROM users WHERE name = 'vize'"];
    for (i, end) in ends.into_iter().enumerate() {
        if i < 2 { p.state.db.lock().execute("DELETE FROM users WHERE name = 'vize'", []).unwrap(); p.user("vize", Role::Admin); }
        let vize = p.session("vize");
        for (path, body) in [
            ("/api/users", json!({ "name": format!("neu{i}"), "role": "admin", "password": "12345678" })),
            ("/api/servers", json!({ "name": format!("neu{i}"), "type": "manual", "ram": "1", "eula": true, "cmd": "id" })),
        ] {
            let mut r = post(path, &vize, String::new());
            let (state, text) = (p.state.clone(), body.to_string());
            let (first, rest) = (text[..5].to_owned(), text[5..].to_owned());
            *r.body_mut() = Body::from_stream(stream::iter([first]).chain(stream::once(async move {
                state.db.lock().execute(end, []).unwrap();
                rest
            })).map(Ok::<_, std::convert::Infallible>));
            assert_eq!(p.send(r).await.0 == OK, i == 0, "{path} {end}");
        }
        let c = p.state.db.lock();
        for table in ["users", "servers"] {
            let there: bool = c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE name = ?1)"), [format!("neu{i}")], |r| r.get(0)).unwrap();
            assert_eq!(there, i == 0, "{table} {end}");
        }
    }
}

#[tokio::test]
async fn wrong_old_passwords_lock_the_address() {
    let p = Panel::new();
    p.user("ute", Role::Admin);
    let ute = p.session("ute");
    let change = async |old: &str| {
        let mut r = post("/api/password", &ute, json!({ "old": old, "new": "ganz-neues-1" }).to_string());
        r.extensions_mut().insert(axum::extract::ConnectInfo("198.51.100.44:1".parse::<std::net::SocketAddr>().unwrap()));
        p.send(r).await.0
    };
    for _ in 0..10 { assert_eq!(change("falsch-geraten").await, BAD); }
    assert_eq!(change(PASSWORD).await, StatusCode::TOO_MANY_REQUESTS);
}

/// Caddy verbindet sich dann mit der Adresse des Panels als Absender. Sonst sperrte ein Fremder alle von außen aus.
#[tokio::test]
async fn proxy_reaches_a_panel_on_its_lan_address() {
    let p = Panel::listening(std::sync::Arc::new(crate::servers::tests::Fake::default()), "10.77.0.1:8080");
    p.user("lan", Role::Admin);
    let login = async |peer: &str, forwarded: &str, password: &str| {
        let mut r = post("/api/login", "", json!({ "name": "lan", "password": password }).to_string());
        r.headers_mut().insert("x-forwarded-for", forwarded.parse().unwrap());
        r.extensions_mut().insert(axum::extract::ConnectInfo(format!("{peer}:1").parse::<std::net::SocketAddr>().unwrap()));
        p.send(r).await.0
    };
    for _ in 0..10 { assert_eq!(login("10.77.0.1", "198.51.100.61", "falsch-geraten").await, ANON); }
    assert_eq!(login("10.77.0.1", "198.51.100.61", PASSWORD).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(login("10.77.0.1", "198.51.100.62", PASSWORD).await, OK, "andere Adresse hinter demselben Proxy");
    assert_eq!(login("10.77.0.2", "198.51.100.61", PASSWORD).await, OK, "anderen Rechnern glaubt das Panel nicht");
}

#[tokio::test]
async fn unfinished_logins_are_dropped() {
    let p = Panel::new();
    let mut r = post("/api/login", "", String::new());
    *r.body_mut() = Body::from_stream(futures_util::stream::pending::<Result<String, std::convert::Infallible>>());
    let answer = tokio::time::timeout(Duration::from_secs(10), p.send(r)).await.expect("wartet ewig");
    assert_eq!(answer.0, ANON);
}

/// Zeitschritt von jetzt. Der nächste gilt auch schon, so lassen sich kurz nacheinander mehrere benutzen.
fn step() -> i64 { audit::now() / 30 }

/// Schaltet die Zwei-Faktor-Anmeldung ein, mit dem Code des vorigen Zeitschritts. Rückgabe: Schlüssel und Notfallcodes.
async fn turn_on(p: &Panel, cookie: &str) -> ([u8; 20], Vec<String>) {
    let (code, j) = p.post("/api/twofactor", cookie, json!({ "do": "begin", "password": PASSWORD })).await;
    assert_eq!(code, OK, "{j}");
    let bits = j["secret"].as_str().unwrap().bytes().fold((vec![], 0u64, 0), |(mut out, mut n, mut have), c| {
        n = n << 5 | b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".iter().position(|x| *x == c).unwrap() as u64; have += 5;
        if have >= 8 { have -= 8; out.push((n >> have) as u8); }
        (out, n & 0xffff, have)
    }).0;
    let key: [u8; 20] = bits.try_into().unwrap();
    let (code, j) = p.post("/api/twofactor", cookie, json!({ "do": "confirm", "code": twofactor::code(&key, step() - 1) })).await;
    assert_eq!(code, OK, "{j}");
    (key, serde_json::from_value(j["codes"].clone()).unwrap())
}

async fn enter(p: &Panel, name: &str, password: &str, code: &str) -> (StatusCode, Value, bool) {
    let (status, headers, body) = p.send(post("/api/login", "", json!({ "name": name, "password": password, "code": code }).to_string())).await;
    (status, serde_json::from_slice(&body).unwrap(), headers.contains_key("set-cookie"))
}

#[tokio::test]
async fn two_factors_from_start_to_end() {
    let p = Panel::new();
    p.user("lena", Role::User);
    let (here, there) = (p.session("lena"), p.session("lena"));
    let act = async |body: Value| p.post("/api/twofactor", &here, body).await;
    assert_eq!(act(json!({ "do": "begin", "password": "falsch-falsch" })).await, (BAD, json!({ "error": "Passwort falsch" })));
    assert_eq!(act(json!({ "do": "confirm", "code": "123456" })).await.0, BAD, "ohne Beginn");
    let (_, begun) = act(json!({ "do": "begin", "password": PASSWORD })).await;
    assert_eq!((begun["secret"].as_str().unwrap().len(), begun["qr"].as_array().unwrap().len() > 20), (32, true));
    assert_eq!(p.post("/api/twofactor", &there, json!({ "do": "confirm", "code": "123456" })).await.0, BAD, "gehört zur Sitzung");
    assert_eq!(p.get("/api/twofactor", &here).await.1, json!({ "on": false, "left": 0 }));
    assert_eq!(enter(&p, "lena", PASSWORD, "").await.0, OK, "gilt erst nach dem ersten Code");

    let (key, codes) = turn_on(&p, &here).await;
    assert_eq!((p.get("/api/me", &here).await.0, p.get("/api/me", &there).await.0), (OK, ANON), "andere Sitzungen enden");
    assert_eq!(act(json!({ "do": "begin", "password": PASSWORD })).await.0, StatusCode::CONFLICT);
    assert_eq!(p.get("/api/twofactor", &here).await.1, json!({ "on": true, "left": 10 }));

    let wrong = json!({ "error": "Der Code ist falsch oder abgelaufen" });
    assert_eq!(enter(&p, "lena", PASSWORD, "").await, (OK, json!({ "code": true }), false), "noch keine Sitzung");
    assert_eq!(enter(&p, "lena", "falsch-falsch", &twofactor::code(&key, step())).await.1, json!({ "error": "Name oder Passwort falsch" }), "verrät nichts über den Code");
    assert_eq!(enter(&p, "lena", PASSWORD, "AAAA-AAAA-AAAA").await, (ANON, wrong.clone(), false));
    let now = twofactor::code(&key, step());
    let (a, b) = tokio::join!(enter(&p, "lena", PASSWORD, &now), enter(&p, "lena", PASSWORD, &now));
    assert_eq!([a.2, b.2].iter().filter(|x| **x).count(), 1, "gleichzeitig gilt ein Code nur einmal: {a:?} {b:?}");
    assert_eq!(enter(&p, "lena", PASSWORD, &now).await.0, ANON);
    let (a, b) = tokio::join!(enter(&p, "lena", PASSWORD, &codes[0]), enter(&p, "lena", PASSWORD, &codes[0]));
    assert_eq!([a.2, b.2].iter().filter(|x| **x).count(), 1, "Notfallcode: {a:?} {b:?}");

    // Neue Notfallcodes nur mit Code aus der App, Ausschalten auch mit Notfallcode, beides nur mit Passwort
    assert_eq!(act(json!({ "do": "codes", "password": PASSWORD, "code": codes[1] })).await, (BAD, json!({ "error": "Dafür brauchst du einen Code aus der App" })));
    let next = twofactor::code(&key, step() + 1);
    assert_eq!(act(json!({ "do": "codes", "password": "falsch-falsch", "code": next })).await.0, BAD);
    let (code, new) = act(json!({ "do": "codes", "password": PASSWORD, "code": next })).await;
    assert_eq!((code, new["codes"].as_array().unwrap().len()), (OK, 10));
    for body in [json!({ "password": PASSWORD }), json!({ "password": PASSWORD, "code": codes[1] }), json!({ "password": "falsch-falsch", "code": new["codes"][0] }), json!({ "code": new["codes"][0] })] {
        let mut body = body; body["do"] = "off".into();
        assert_eq!(act(body.clone()).await.0, BAD, "{body}");
    }
    assert_eq!(p.get("/api/twofactor", &here).await.1, json!({ "on": true, "left": 10 }));

    // Der Schlüssel und die Codes stehen in keiner Antwort und nicht im Protokoll
    let mut seen = format!("{:?}", p.audit());
    p.user("chef", Role::Admin);
    let chef = p.session("chef");
    for path in ["/api/me", "/api/twofactor"] { seen += &p.get(path, &here).await.1.to_string(); }
    for path in ["/api/users", "/api/audit"] { seen += &p.get(path, &chef).await.1.to_string(); }
    for secret in codes.iter().map(String::as_str).chain([now.as_str(), &next, begun["secret"].as_str().unwrap(), new["codes"][0].as_str().unwrap()]) { assert!(!seen.contains(secret), "{secret}"); }

    assert_eq!(act(json!({ "do": "off", "password": PASSWORD, "code": new["codes"][0] })).await, (OK, json!({})));
    assert!(enter(&p, "lena", PASSWORD, "").await.2);
    let log = p.audit();
    for (what, error) in [("Zwei-Faktor-Anmeldung eingeschaltet", ""), (audit::LOGIN, "Der Code ist falsch oder abgelaufen"), ("Notfallcode benutzt, noch 9 übrig", ""), ("Neue Notfallcodes erzeugt", ""), ("Zwei-Faktor-Anmeldung ausgeschaltet", "Der Code ist falsch oder abgelaufen"), ("Zwei-Faktor-Anmeldung ausgeschaltet", "")] {
        assert!(log.contains(&("lena".into(), what.into(), error.into())), "{what} {error}: {log:?}");
    }
}

/// Zusammen abgeschickt zählen falsche Codes wie nacheinander, je Konto und je Adresse.
#[tokio::test]
async fn wrong_codes_lock_account_and_address() {
    let p = Panel::new();
    p.user("rate", Role::Admin);
    let (key, codes) = turn_on(&p, &p.session("rate")).await;
    let wrong = ["000000", "111111", "222222", "333333", "444444"].into_iter().find(|w| (-2..=3).all(|d| twofactor::code(&key, step() + d) != *w)).unwrap();
    let from = async |ip: &str, code: &str| {
        let mut r = post("/api/login", "", json!({ "name": "rate", "password": PASSWORD, "code": code }).to_string());
        r.extensions_mut().insert(axum::extract::ConnectInfo(format!("{ip}:1").parse::<std::net::SocketAddr>().unwrap()));
        p.send(r).await.0
    };
    let mut answers = vec![];
    for round in 0..4 {
        let ips: Vec<_> = (0..5).map(|i| format!("198.51.{}.{i}", 100 + round)).collect();
        answers.extend(futures_util::future::join_all(ips.iter().map(|ip| from(ip, wrong))).await);
    }
    assert_eq!(answers.iter().filter(|a| **a == ANON).count(), 5, "von beliebig vielen Adressen: {answers:?}");
    assert_eq!(from("198.51.100.200", &twofactor::code(&key, step())).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(from("198.51.100.200", "").await, OK, "verrät nur, dass ein Code fehlt");
    assert_eq!(from("198.51.100.200", &codes[0]).await, OK, "Notfallcode geht trotzdem");

    for _ in 0..10 { assert_eq!(from("198.51.100.201", "AAAA-AAAA-AAAA").await, ANON); }
    assert_eq!(from("198.51.100.201", &codes[1]).await, StatusCode::TOO_MANY_REQUESTS, "dieselbe Sperre wie bei Passwörtern");
    // Ein neues Passwort hebt die Sperre des Kontos auf
    p.user("chef", Role::Admin);
    assert_eq!(p.post("/api/users", &p.session("chef"), json!({ "name": "rate", "role": "admin", "password": "ganz-neues-1" })).await.0, OK);
    assert_eq!(enter(&p, "rate", "ganz-neues-1", "").await.1, json!({ "code": true }), "ein neues Passwort lässt sie an");
    assert!(enter(&p, "rate", "ganz-neues-1", &twofactor::code(&key, step())).await.2);
}

#[tokio::test]
async fn admins_turn_off_two_factors_but_not_for_the_main_account() {
    let p = Panel::new();
    create_first_admin(&p.state, Some(PASSWORD.into())).await.unwrap();
    for (name, role) in [("eva", Role::Admin), ("max", Role::Admin), ("kim", Role::User)] { p.user(name, role); }
    let (eva, kim, max) = (p.session("eva"), p.session("kim"), p.session("max"));
    for cookie in [&p.session("admin"), &eva, &kim, &max] { turn_on(&p, cookie).await; }
    p.state.db.lock().execute("INSERT INTO curseforge VALUES ('max', 'schlüssel')", []).unwrap();
    let off = async |cookie: &str, name: &str| p.post("/api/users/twofactor", cookie, json!({ "name": name })).await;
    let on = async || p.get("/api/users", &eva).await.1.as_array().unwrap().iter().filter(|u| u["twofactor"] == true).map(|u| u["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(on().await, ["admin", "eva", "max", "kim"]);
    assert_eq!(off(&eva, "admin").await, (DENIED, json!({ "error": "Das Hauptkonto kann nur sein Besitzer ändern" })));
    assert_eq!(off(&eva, "eva").await.0, BAD, "das eigene nur mit Passwort und Code");
    assert_eq!(off(&kim, "max").await, (DENIED, json!({ "error": "Dafür brauchst du Admin-Rechte" })));
    assert_eq!(off(&eva, "niemand").await.0, BAD);
    assert_eq!(on().await.len(), 4);
    for name in ["kim", "max"] { assert_eq!(off(&eva, name).await, (OK, json!({}))); }
    assert_eq!(on().await, ["admin", "eva"]);
    assert_eq!(off(&eva, "kim").await.0, BAD, "schon aus");
    assert_eq!((p.get("/api/me", &kim).await.0, p.get("/api/me", &max).await.0), (ANON, ANON));
    assert!(!p.state.db.lock().query_row("SELECT EXISTS (SELECT 1 FROM curseforge)", [], |r| r.get::<_, bool>(0)).unwrap(), "wie bei einem neuen Passwort");
    assert!(enter(&p, "kim", PASSWORD, "").await.2);
    assert!(p.audit().contains(&("eva".into(), "Zwei-Faktor-Anmeldung von admin ausgeschaltet".into(), "Das Hauptkonto kann nur sein Besitzer ändern".into())));
    // Ein gelöschtes Konto hinterlässt dem nächsten gleichen Namens nichts
    let kim = p.session("kim"); turn_on(&p, &kim).await;
    p.post("/api/users", &eva, json!({ "name": "kim", "delete": true })).await;
    let rest: i64 = p.state.db.lock().query_row("SELECT (SELECT count(*) FROM twofactor WHERE user = 'kim') + (SELECT count(*) FROM recovery WHERE user = 'kim')", [], |r| r.get(0)).unwrap();
    assert_eq!(rest, 0);
}
