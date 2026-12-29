//! Gibt es ein neueres Release? Fragt einmal am Tag bei GitHub nach, installiert wird nichts: Das Panel hat dafür keine Rechte.
//! Die Anfrage nennt weder Version noch Kennung dieses Panels. `INSTANCEFORGE_UPDATE_CHECK=off` schaltet sie ab.
use crate::{auth::User, error::{Error, Result}, fetch::{Fetch, gateway}, state::AppState};
use axum::{Json, Router, extract::State, http::{Method, StatusCode}, routing::get};
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;

const HOST: &str = "api.github.com";
const REPO: &str = "Limplom/instanceforge";
const DAY: Duration = Duration::from_secs(86_400);
/// Nach einem Fehlschlag, etwa ohne Internet.
const RETRY: Duration = Duration::from_secs(6 * 3600);

type Version = [u32; 3];

pub fn routes() -> Router<AppState> { Router::new().route("/api/update", get(status)) }

/// Neuere Version oder `null`.
async fn status(State(state): State<AppState>, user: User) -> Result<Json<Value>> {
    user.require_admin()?;
    let new = state.release.lock().unwrap_or_else(|e| e.into_inner()).filter(|v| Some(*v) > parse(env!("CARGO_PKG_VERSION")));
    Ok(Json(match new {
        Some([a, b, c]) => json!({ "version": format!("{a}.{b}.{c}"), "url": format!("https://github.com/{REPO}/releases/tag/v{a}.{b}.{c}"), "command": format!("curl -fsSL https://github.com/{REPO}/releases/latest/download/install.sh | sudo bash") }),
        None => json!({ "version": null }),
    }))
}

pub fn wanted(setting: Option<&str>) -> bool { !matches!(setting.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("off" | "0" | "no" | "false")) }

pub async fn watch(state: AppState) {
    if !wanted(std::env::var("INSTANCEFORGE_UPDATE_CHECK").ok().as_deref()) { return; }
    loop {
        let pause = match look(&state).await { Ok(()) => DAY, Err(e) => { tracing::debug!("Suche nach neuer Version: {e}"); RETRY } };
        tokio::time::sleep(pause).await;
    }
}

async fn look(state: &AppState) -> Result<()> {
    let fetch = Fetch::new()?;
    let url = Url::parse(&format!("https://{HOST}/repos/{REPO}/releases/latest")).map_err(Error::internal)?;
    let found = match fetch.json(HOST, fetch.request(Method::GET, url).header("accept", "application/vnd.github+json")).await? {
        (s, j) if s.is_success() => Some(j["tag_name"].as_str().and_then(parse).ok_or_else(|| gateway("GitHub nennt keine Version"))?),
        (StatusCode::NOT_FOUND, _) => None, // noch kein Release
        (s, _) => return Err(gateway(format!("GitHub antwortet mit Fehler {}", s.as_u16()))),
    };
    *state.release.lock().unwrap_or_else(|e| e.into_inner()) = found;
    Ok(())
}

/// `v1.2.3` oder `1.2.3`. Vorabversionen zählen nicht.
fn parse(tag: &str) -> Option<Version> {
    let parts = tag.strip_prefix('v').unwrap_or(tag).split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok()).flatten()).collect::<Option<Vec<u32>>>()?;
    parts.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::Panel, fetch::testing::internet, model::Role};

    #[test]
    fn versions() {
        assert!(parse("v0.10.0") > parse("0.9.12") && parse("v1.0.0") > parse("v0.99.99"));
        for bad in ["", "v1", "v1.2", "1.2.3.4", "v1.2.3-rc1", "v1.2.+3", "../1.2.3", "v1.2.99999999999"] { assert_eq!(parse(bad), None, "{bad}"); }
        assert!(wanted(None) && wanted(Some("on")) && !wanted(Some("off")) && !wanted(Some(" OFF ")));
    }

    #[tokio::test]
    async fn only_newer_releases_for_admins() {
        let p = Panel::new();
        p.user("chef", Role::Admin);
        p.user("lena", Role::User);
        let (chef, lena) = (p.session("chef"), p.session("lena"));
        for (answer, want) in [
            (json!({"tag_name": "v999.0.1", "html_url": "https://evil.example/"}), json!("999.0.1")),
            (json!({"tag_name": concat!("v", env!("CARGO_PKG_VERSION"))}), Value::Null), (json!({"tag_name": "v0.0.1"}), Value::Null),
        ] {
            internet(Router::new().route("/api.github.com/repos/Limplom/instanceforge/releases/latest", get(async move || Json(answer)))).await;
            look(&p.state).await.unwrap();
            let j = p.get("/api/update", &chef).await.1;
            assert_eq!(j["version"], want);
            assert!(!j.to_string().contains("evil"));
        }
        assert_eq!(p.get("/api/update", &lena).await.0, StatusCode::FORBIDDEN);
        internet(Router::new()).await;
        look(&p.state).await.unwrap();
        assert_eq!(p.get("/api/update", &chef).await.1, json!({ "version": null }));
        internet(Router::new().route("/api.github.com/repos/Limplom/instanceforge/releases/latest", get(async || Json(json!({"tag_name": "<b>"}))))).await;
        assert!(look(&p.state).await.is_err());
    }
}
