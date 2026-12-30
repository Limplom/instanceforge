mod addons;
mod archive;
mod audit;
mod auth;
mod config;
mod curseforge;
mod db;
mod error;
mod fetch;
mod files;
mod form;
mod games;
mod https;
mod minecraft;
mod model;
mod modpacks;
mod modrinth;
mod mods;
mod netguard;
mod rescue;
mod runtime;
mod serve;
mod servers;
mod state;
mod steam;
mod updates;

use axum::{Router, extract::{Path, State}, http::header::{CACHE_CONTROL, CONTENT_TYPE}, response::{Html, IntoResponse}, routing::get};

#[tokio::main]
async fn main() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    if let Some(code) = rescue::run().await { return Ok(code); }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())
            // Schreibt sonst bei debug jede Container-Konfiguration mit
            .add_directive("bollard=info".parse()?))
        .init();
    let config = config::Config::from_env()?;
    let listen = config.listen;
    let runtime = runtime::docker::Docker::connect(&config.instance()?).await?;
    let state = state::AppState::new(config, std::sync::Arc::new(runtime))?;
    auth::ensure_admin(&state).await?;
    servers::resume(&state).await?;
    tokio::spawn(servers::schedule(state.clone()));
    tokio::spawn(servers::disk::watch(state.clone()));
    tokio::spawn(updates::watch(state.clone()));
    let app = app(state);
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("InstanceForge läuft auf http://{listen}");
    serve::run(listener, app).await;
    Ok(std::process::ExitCode::SUCCESS)
}

fn app(state: state::AppState) -> Router {
    Router::new()
        .route("/", get(async || Html(include_str!("../web/index.html"))))
        .merge(web())
        .route("/img/{key}", get(image))
        .merge(auth::routes())
        .merge(audit::routes())
        .merge(servers::routes())
        .merge(minecraft::routes())
        .merge(steam::routes())
        .merge(mods::routes())
        .merge(addons::routes())
        .merge(modpacks::routes())
        .merge(curseforge::routes())
        .merge(games::api::routes())
        .merge(https::routes())
        .merge(netguard::routes())
        .merge(updates::routes())
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth::recheck_session))
        .layer(axum::middleware::from_fn(auth::require_panel_header)) // nach allen Routen
        .layer(axum::middleware::from_fn(auth::protect))
        .layer(axum::middleware::map_response(async |mut r: axum::response::Response| {
            r.headers_mut().insert("x-web", web_state().into());
            r
        }))
        .with_state(state)
}

/// Kennung der eingebauten Oberfläche. Ändert sie sich, lädt sich ein noch offener Tab neu
fn web_state() -> u64 {
    static STATE: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        (include_str!("../web/index.html"), WEB).hash(&mut h);
        h.finish()
    });
    *STATE
}

const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";
/// Eingebaute Dateien der Oberfläche
const WEB: &[(&str, &str, &str)] = &[
    ("/app.css", "text/css; charset=utf-8", include_str!("../web/app.css")),
    ("/icon.svg", SVG, include_str!("../web/icon.svg")),
    ("/logo.svg", SVG, include_str!("../web/logo.svg")),
    ("/name.svg", SVG, include_str!("../web/name.svg")),
    ("/app.js", JS, include_str!("../web/app.js")),
    ("/ui.js", JS, include_str!("../web/ui.js")),
    ("/i18n.js", JS, include_str!("../web/i18n.js")),
    ("/games-en.json", "application/json", include_str!("../web/games-en.json")),
    ("/lang-en.json", "application/json", include_str!("../web/lang-en.json")),
    ("/lang-fr.json", "application/json", include_str!("../web/lang-fr.json")),
    ("/lang-es.json", "application/json", include_str!("../web/lang-es.json")),
    ("/lang-pl.json", "application/json", include_str!("../web/lang-pl.json")),
    ("/lang-tr.json", "application/json", include_str!("../web/lang-tr.json")),
    ("/games.js", JS, include_str!("../web/games.js")),
    ("/server.js", JS, include_str!("../web/server.js")),
    ("/mods.js", JS, include_str!("../web/mods.js")),
    ("/addons.js", JS, include_str!("../web/addons.js")),
    ("/add.js", JS, include_str!("../web/add.js")),
    ("/admin.js", JS, include_str!("../web/admin.js")),
];

/// `no-cache`, damit nach einem Update nichts Altes mitläuft.
fn web() -> Router<state::AppState> {
    WEB.iter().copied().fold(Router::new(), |r, (path, kind, body)| r.route(path, get(async move || ([(CONTENT_TYPE, kind), (CACHE_CONTROL, "no-cache")], body))))
}

/// Eigenes Bild für eine Kachel: `<data>/img/<Spiel>.png`. Fehlt es, nimmt die Oberfläche ihr eingebautes.
async fn image(State(state): State<state::AppState>, _: auth::User, Path(key): Path<String>) -> error::Result<impl IntoResponse> {
    let missing = || error::Error::not_found("Kein eigenes Bild");
    if !model::valid_server_name(&key) { return Err(missing()); }
    let data = tokio::fs::read(state.config.data.join("img").join(key + ".png")).await.map_err(|_| missing())?;
    Ok(([(CONTENT_TYPE, "image/png")], data))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_web_file_is_served() {
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/web")).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            assert!(name == "index.html" || super::WEB.iter().any(|w| w.0[1..] == name), "{name} fehlt in WEB");
        }
    }
}
