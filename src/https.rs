//! Zugriff von außen. Das Panel hat keine Root-Rechte: Es hinterlegt nur den gewünschten Namen, Caddy richtet der
//! Hilfsdienst `https.sh` ein, den systemd bei jeder Änderung startet. Sein Stand kommt über eine Datei zurück.
use crate::{audit, auth::{Admin, User}, error::{Error, Result}, servers::detached, state::AppState};
use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Map, Value, json};
use std::{net::{IpAddr, SocketAddr, UdpSocket}, path::PathBuf, time::Duration};

pub fn routes() -> Router<AppState> { Router::new().route("/api/https", get(status).post(set)) }

fn wish(state: &AppState) -> PathBuf { state.config.data.join("https/domain") }

/// Name ohne `https://` und Pfad. Dieselbe Regel prüft `https.sh` noch einmal.
fn domain(text: &str) -> Option<String> {
    let name = text.trim().to_lowercase();
    let name = name.strip_prefix("https://").or(name.strip_prefix("http://")).unwrap_or(&name).split('/').next()?.trim_end_matches('.').to_owned();
    let parts: Vec<&str> = name.split('.').collect();
    let part = |p: &&str| (1..=63).contains(&p.len()) && !p.starts_with('-') && !p.ends_with('-') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let ok = name.len() <= 253 && parts.len() > 1 && parts.iter().all(part) && parts.last().is_some_and(|p| p.len() > 1 && p.as_bytes()[0].is_ascii_alphabetic());
    ok.then_some(name)
}

/// Adresse dieses Rechners im eigenen Netz. Es wird nichts gesendet.
fn own_address() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
}

/// Antwortet dieser Rechner unter dem Namen mit einem gültigen Zertifikat?
async fn certified(name: &str) -> bool {
    let client = reqwest::Client::builder().resolve(name, SocketAddr::from(([127, 0, 0, 1], 443))).no_proxy()
        .redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(3)).build();
    match client { Ok(c) => c.get(format!("https://{name}/")).send().await.is_ok(), Err(_) => false }
}

async fn status(State(state): State<AppState>, _: Admin) -> Result<Json<Value>> {
    let Some(file) = &state.config.https else { return Ok(Json(json!({ "available": false }))) };
    let name = std::fs::read_to_string(wish(&state)).unwrap_or_default().lines().next().unwrap_or_default().to_owned();
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines = text.lines();
    let (code, of, detail) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
    let port = state.config.listen.port();
    let mut out = json!({ "available": true, "domain": name, "port": port, "local": own_address(), "points": [], "state": "off", "error": "", "detail": "" });
    if name.is_empty() { return Ok(Json(out)); }
    let points = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((name.as_str(), 443))).await;
    let mut points: Vec<IpAddr> = points.ok().and_then(|r| r.ok()).map(|l| l.map(|a| a.ip()).collect()).unwrap_or_default();
    points.dedup();
    let error = match code {
        "name" => "Der Hilfsdienst nimmt diesen Namen nicht an",
        "port-80" => "Port 80 ist auf diesem Rechner schon belegt",
        "port-443" => "Port 443 ist auf diesem Rechner schon belegt",
        "install" => "Caddy ließ sich nicht installieren",
        "caddy" => "Caddy nimmt die Einstellungen nicht an",
        _ => "",
    };
    // Nach einem Neustart des Rechners gibt es noch keinen Stand, dann zählt nur, ob es geht
    let current = of == name || code == "name";
    let phase = if !text.is_empty() && !current || code == "busy" { "busy" }
        else if !error.is_empty() { "error" }
        else if certified(&name).await { "ready" }
        else { "waiting" };
    out["points"] = json!(points);
    out["state"] = phase.into();
    if phase == "error" { out["error"] = error.into(); }
    if phase == "waiting" { out["detail"] = detail.into(); }
    Ok(Json(out))
}

async fn set(State(state): State<AppState>, user: User, Json(j): Json<Map<String, Value>>) -> Result<Json<Value>> {
    let text = j.get("domain").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let name = if text.is_empty() { Some(String::new()) } else { domain(&text) };
    let what = match name.as_deref() {
        Some("") => "Zugriff von außen ausgeschaltet".into(),
        Some(n) => format!("Zugriff von außen eingerichtet: {n}"),
        None => "Zugriff von außen eingerichtet".to_owned(),
    };
    detached(async move {
        let save = || -> Result<Json<Value>> {
            user.require_admin()?;
            if state.config.https.is_none() { return Err(Error::conflict("Das geht nur, wenn das Panel mit dem Installer eingerichtet wurde")); }
            let name = name.ok_or_else(|| Error::bad("Bitte einen Namen wie panel.example.org eingeben"))?;
            let file = wish(&state);
            if let Some(dir) = file.parent() { std::fs::create_dir_all(dir)?; }
            // Mit der Zeit löst auch derselbe Name einen neuen Versuch aus
            std::fs::write(file, format!("{name}\n{}\n", audit::now()))?;
            Ok(Json(json!({})))
        };
        audit::record_result(&state, &user.name, "", &what, save())
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::Panel, model::Role};
    use axum::http::StatusCode;

    #[test]
    fn names() {
        for (text, name) in [("panel.example.org", "panel.example.org"), (" HTTPS://Panel.Example.org/#/x ", "panel.example.org"), ("a-b.xn--p1ai", "a-b.xn--p1ai")] {
            assert_eq!(domain(text).as_deref(), Some(name));
        }
        for bad in ["localhost", "192.168.0.5", "a..de", "-a.de", "a-.de", "a.de {", "a.de\nb.de", "a.d", "a_b.de", "müll.de", "a.de:443", &format!("{}.de", "a".repeat(64))] {
            assert_eq!(domain(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn wish_and_status() {
        let p = Panel::new();
        p.user("chef", Role::Admin);
        p.user("kim", Role::User);
        let (chef, kim) = (p.session("chef"), p.session("kim"));
        assert_eq!(p.get("/api/https", &kim).await.0, StatusCode::FORBIDDEN);
        assert_eq!(p.post("/api/https", &kim, json!({"domain": "a.example"})).await.0, StatusCode::FORBIDDEN);
        assert_eq!(p.audit().last().unwrap(), &("kim".into(), "Zugriff von außen eingerichtet: a.example".into(), "Dafür brauchst du Admin-Rechte".into()), "auch Abgelehntes");
        assert_eq!(p.get("/api/https", &chef).await.1["state"], "off");
        assert_eq!(p.post("/api/https", &chef, json!({"domain": "a b"})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(p.post("/api/https", &chef, json!({"domain": "https://a.invalid/"})).await.0, StatusCode::OK);
        let file = p.state.config.https.clone().unwrap();
        assert!(std::fs::read_to_string(wish(&p.state)).unwrap().starts_with("a.invalid\n"));
        for (text, phase, key, value) in [
            ("", "waiting", "domain", "a.invalid"),
            ("ready\nalt.invalid\n\n", "busy", "error", ""),
            ("port-80\na.invalid\n\n", "error", "error", "Port 80 ist auf diesem Rechner schon belegt"),
            ("wait\na.invalid\nNXDOMAIN\n", "waiting", "detail", "NXDOMAIN"),
        ] {
            std::fs::write(&file, text).unwrap();
            let v = p.get("/api/https", &chef).await.1;
            assert_eq!((v["state"].as_str(), v[key].as_str()), (Some(phase), Some(value)), "{text}");
        }
        assert_eq!(p.post("/api/https", &chef, json!({"domain": ""})).await.0, StatusCode::OK);
        assert_eq!(p.get("/api/https", &chef).await.1["state"], "off");
        assert_eq!(p.audit().last().unwrap().1, "Zugriff von außen ausgeschaltet");
    }
}
