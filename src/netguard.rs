//! Stand des Netzschutzes. Die Regeln lädt der Hilfsdienst `netguard.sh`; das Panel liest nur, was er in einer Datei
//! hinterlässt, und braucht dafür keine Rechte.
use crate::{auth::Admin, error::Result, state::AppState};
use axum::{Json, Router, extract::State, routing::get};
use serde_json::{Value, json};
use std::time::Duration;

/// Der Dienst schreibt den Stand mindestens alle 30 Sekunden neu. Ist er älter, läuft er nicht mehr.
const FRESH: Duration = Duration::from_secs(180);

pub fn routes() -> Router<AppState> { Router::new().route("/api/netguard", get(status)) }

async fn status(State(state): State<AppState>, _: Admin) -> Result<Json<Value>> {
    let Some(file) = &state.config.netguard else { return Ok(Json(json!({ "available": false }))) };
    let fresh = std::fs::metadata(file).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() < FRESH);
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines = text.lines();
    let mut words = || lines.next().unwrap_or_default().split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let (code, open, skipped) = (words(), words(), words());
    let code = code.first().map_or("", String::as_str);
    let error = match code {
        _ if !fresh => "Der Hilfsdienst läuft nicht",
        "nft" => "Das Paket nftables fehlt auf diesem Rechner",
        "on" => "",
        _ => "Dieses System nimmt die Regeln nicht an",
    };
    Ok(Json(json!({ "available": true, "on": error.is_empty(), "error": error, "open": open, "skipped": skipped })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth::testing::Panel, model::Role};
    use axum::http::StatusCode;

    #[tokio::test]
    async fn reports() {
        let p = Panel::new();
        p.user("chef", Role::Admin);
        p.user("kim", Role::User);
        let (chef, kim) = (p.session("chef"), p.session("kim"));
        assert_eq!(p.get("/api/netguard", &kim).await.0, StatusCode::FORBIDDEN);
        let off = |error: &str| json!({"available": true, "on": false, "error": error, "open": [], "skipped": []});
        assert_eq!(p.get("/api/netguard", &chef).await.1, off("Der Hilfsdienst läuft nicht"));
        let file = p.state.config.netguard.clone().unwrap();
        for (text, answer) in [
            ("", off("Dieses System nimmt die Regeln nicht an")),
            ("rules\n\n\n", off("Dieses System nimmt die Regeln nicht an")),
            ("nft\n\n\n", off("Das Paket nftables fehlt auf diesem Rechner")),
            ("on\n\n\n", json!({"available": true, "on": true, "error": "", "open": [], "skipped": []})),
            ("on\n192.168.1.10:3306/tcp 192.168.1.11:53/udp\n4 7\n", json!({"available": true, "on": true, "error": "", "open": ["192.168.1.10:3306/tcp", "192.168.1.11:53/udp"], "skipped": ["4", "7"]})),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(p.get("/api/netguard", &chef).await.1, answer, "{text}");
        }
        // Der Dienst ist stehen geblieben: Dann stimmt auch „on“ nicht mehr sicher
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() - FRESH * 2).unwrap();
        assert_eq!(p.get("/api/netguard", &chef).await.1["error"], "Der Hilfsdienst läuft nicht");
    }
}
