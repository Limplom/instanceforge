//! Dateimanager: ansehen, bearbeiten, hochladen, JAR oder ZIP importieren.
use super::{Answer, Input, detached, dir, disk, manager::Live, spec, text};
use crate::{
    archive::{Archive, Limits},
    audit,
    auth::{Access, Right},
    error::{Error, Result},
    files::{NewFile, Room, ServerDir, explain},
    form,
    model::State as Phase,
    state::AppState,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State, multipart::{MultipartError, MultipartRejection}, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{collections::HashMap, fs::File};
use tokio::{io::AsyncWriteExt, task::spawn_blocking};

const MAX_UPLOAD: usize = 4 << 30;
/// Größte Datei für den Editor.
const MAX_TEXT: u64 = 500_000;
pub const INCOMPLETE: &str = "Unvollständige oder ungültige Anfrage";

type Form = std::result::Result<form::Form, MultipartRejection>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/servers/{n}/upload", post(upload))
        .route("/api/servers/{n}/import", post(import))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
        .route("/api/servers/{n}/files", get(browse))
        // Als JSON kann ein Zeichen sechs Bytes brauchen
        .route("/api/servers/{n}/remove", post(remove))
        .route("/api/servers/{n}/save", post(save).layer(DefaultBodyLimit::max(6 * MAX_TEXT as usize)))
}

/// Installation und Wiederherstellung tauschen Dateien aus, da passt keine Änderung dazwischen.
fn need_idle(live: &Live) -> Result<()> {
    match live.state() {
        Phase::Installing | Phase::Updating | Phase::Restoring => Err(Error::conflict("Bitte warten, der Server arbeitet gerade")),
        _ => Ok(()),
    }
}

async fn browse(State(state): State<AppState>, a: Access, Query(q): Query<HashMap<String, String>>) -> Answer {
    a.require(Right::Files)?;
    let path = q.get("path").cloned().unwrap_or_default();
    spawn_blocking(move || {
        let d = dir(&state, &a.server)?;
        if d.is_dir(&path) {
            let names = d.list(&path)?.into_iter().map(|e| if e.dir { e.name + "/" } else { e.name });
            return Ok(Json(json!({ "dir": names.collect::<Vec<_>>() })));
        }
        if d.open_file(&path)?.metadata()?.len() > MAX_TEXT { return Err(Error::bad("Datei zu groß für den Editor")); }
        Ok(Json(json!({ "text": String::from_utf8_lossy(&d.read(&path, MAX_TEXT)?) })))
    }).await.map_err(Error::internal)?
}

async fn save(State(state): State<AppState>, a: Access, body: std::result::Result<Json<Input>, JsonRejection>) -> Answer {
    let what = body.as_ref().map_or_else(|_| INCOMPLETE.to_owned(), |j| format!("Datei bearbeitet: {}", text(j, "path")));
    // Ganz in `detached`, damit auch das Protokoll nicht vom Browser abhängt
    detached(async move {
        let result = async {
            a.require(Right::Files)?;
            let Json(j) = body.map_err(|e| Error::User(e.status(), INCOMPLETE.into()))?;
            let field = |k: &str| j.get(k).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| Error::bad(INCOMPLETE));
            let (path, text) = (field("path")?, field("text")?);
            change(&state, &a, move |d| d.write(d.resolve(&path)?, text.as_bytes())).await
        }.await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

/// Datei oder Ordner löschen, auch bei laufendem Server: Sonst ließe sich ein voller Server nicht aufräumen.
async fn remove(State(state): State<AppState>, a: Access, Json(j): Json<Input>) -> Answer {
    let path = j.get("path").and_then(Value::as_str).unwrap_or_default().to_owned();
    let what = format!("Datei gelöscht: {path}");
    detached(async move {
        let result = async {
            a.require(Right::Files)?;
            change(&state, &a, move |d| d.remove(&path)).await
        }.await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

/// Kleine Änderung an den Serverdateien, auch bei laufendem Server. Prüft das Recht erst, wenn es wirklich losgeht:
/// Übertragung und Warten können dauern.
async fn change(state: &AppState, a: &Access, work: impl FnOnce(ServerDir) -> Result<()> + Send + 'static) -> Answer {
    let live = state.servers.get(&a.server);
    need_idle(&live)?;
    let _files = live.files.lock().await;
    a.require(Right::Files)?;
    let d = dir(state, &a.server)?;
    spawn_blocking(move || work(d)).await.map_err(Error::internal)??;
    live.disk().touch();
    Ok(Json(json!({})))
}

async fn upload(State(state): State<AppState>, a: Access, form: Form) -> Answer {
    detached(async move {
        let mut what = "Datei hochgeladen: ".to_owned();
        let result = async {
            a.require(Right::Files)?;
            need_idle(&state.servers.get(&a.server))?;
            let d = dir(&state, &a.server)?;
            // Die Übertragung kann dauern, deshalb ohne Sperre. Sichtbar wird die Datei erst mit `commit`
            let new = receive(form, &mut what, disk::left(&state, &a.server), |path, name| {
                let new = d.create(d.resolve(&if path.is_empty() { name.to_owned() } else { format!("{path}/{name}") })?)?;
                Ok((new.file()?, new))
            }).await?;
            change(&state, &a, |_| new.commit()).await
        }.await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

enum Import { Jar(NewFile), Zip(File) }

async fn import(State(state): State<AppState>, a: Access, form: Form) -> Answer {
    detached(async move {
        let mut what = "Serverdateien hochgeladen: ".to_owned();
        let result = import_files(&state, &a, form, &mut what).await;
        audit::record_result(&state, &a.user.name, &a.server, &what, result)
    }).await
}

async fn import_files(state: &AppState, a: &Access, form: Form, what: &mut String) -> Answer {
    a.require(Right::Files)?;
    let live = state.servers.get(&a.server);
    live.need_stopped()?;
    let d = dir(state, &a.server)?;
    let left = disk::left(state, &a.server);
    let got = receive(form, what, left, |_, name| {
        let name = name.to_lowercase();
        if name.ends_with(".jar") {
            let new = d.create("server.jar")?;
            Ok((new.file()?, Import::Jar(new)))
        } else if name.ends_with(".zip") {
            let file = spool(state)?;
            Ok((file.try_clone()?, Import::Zip(file)))
        } else {
            Err(Error::bad("Nur .jar oder .zip"))
        }
    }).await?;
    a.require(Right::Files)?; // kann während der Übertragung entzogen worden sein
    let _reserved = live.reserve(Phase::Installing)?;
    let _files = live.files.lock().await;
    let java = spec(state, &a.server)?.kind.java();
    spawn_blocking(move || match got {
        Import::Jar(new) => new.commit(),
        Import::Zip(file) => unpack(&d, file, java, left),
    }).await.map_err(Error::internal)??;
    Ok(Json(json!({})))
}

/// Namenlose Datei für ein hochgeladenes Archiv. Der Platz wird frei, sobald sie geschlossen ist, auch nach einem Absturz.
fn spool(state: &AppState) -> Result<File> {
    let dir = state.config.data.join("uploads");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{:016x}", rand::random::<u64>()));
    let file = File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

/// Serverdateien aus einem ZIP übernehmen. Liegt alles in einem einzigen Ordner, zählt dessen Inhalt.
fn unpack(d: &ServerDir, file: File, java: bool, left: u64) -> Result<()> {
    let limits = Limits::default();
    let mut archive = Archive::open(file, Limits { bytes: limits.bytes.min(left), ..limits })?;
    let wanted = |n: &str| !n.starts_with("__MACOSX/");
    let top = {
        let mut tops = archive.names().filter(|n| wanted(n)).map(|n| n.split_once('/').map(|x| x.0));
        tops.next().flatten().filter(|t| tops.all(|x| x == Some(t))).map(|t| format!("{t}/")).unwrap_or_default()
    };
    let count = archive.unpack(d, |n| if wanted(n) { n.strip_prefix(&top).map(Into::into) } else { None })?;
    if count == 0 { return Err(Error::bad("Das Archiv ist leer")); }
    // Der EULA wurde schon beim Anlegen zugestimmt
    if java { d.write("eula.txt", b"eula=true\n")?; }
    Ok(())
}

/// Formular mit `path` (optional, zuerst) und `file` lesen. `open` bekommt beide und nennt, wohin der Inhalt geht;
/// er wird direkt dorthin geschrieben, höchstens `left` Bytes, und nie ganz im Speicher gehalten. `what` wird um den Dateinamen ergänzt.
async fn receive<T>(form: Form, what: &mut String, left: u64, open: impl Fn(&str, &str) -> Result<(File, T)>) -> Result<T> {
    let mut form = form.map_err(|e| Error::User(e.status(), INCOMPLETE.into()))?;
    let (mut path, mut got) = (String::new(), None);
    while let Some(mut field) = form.next().await.map_err(aborted)? {
        match field.name() {
            Some("path") => {
                if got.is_some() { return Err(Error::bad("Das Feld path muss vor der Datei stehen")); }
                let mut raw = Vec::new();
                while let Some(part) = field.chunk().await.map_err(aborted)? {
                    if raw.len() + part.len() > 4096 { return Err(Error::bad("Ungültiger Pfad")); }
                    raw.extend(part);
                }
                path = String::from_utf8(raw).map_err(|_| Error::bad("Ungültiger Pfad"))?;
            }
            Some("file") if got.is_none() => {
                let name = field.file_name().unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
                if name.is_empty() { return Err(Error::bad("Keine Datei ausgewählt")); }
                what.push_str(&if path.is_empty() { name.clone() } else { format!("{path}/{name}") });
                if name.chars().any(char::is_control) { return Err(Error::bad("Ungültiger Dateiname")); }
                let (file, target) = open(&path, &name)?;
                let mut room = Room::within(file.try_clone()?, left);
                let mut file = tokio::fs::File::from_std(file);
                while let Some(part) = field.chunk().await.map_err(aborted)? { room.need(part.len()).map_err(explain)?; file.write_all(&part).await.map_err(explain)?; }
                file.flush().await.map_err(explain)?;
                got = Some(target);
            }
            _ => {}
        }
    }
    got.ok_or_else(|| Error::bad("Keine Datei ausgewählt"))
}

fn aborted(e: MultipartError) -> Error {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE { return Error::User(e.status(), "Datei zu groß, höchstens 4 GB".into()); }
    Error::bad("Die Übertragung wurde abgebrochen oder ist unvollständig")
}

#[cfg(test)]
mod tests {
    use crate::{archive::tests::zip, model::Role, servers::tests::Test};
    use axum::{body::Body, http::{Request, StatusCode, header::COOKIE}};
    use serde_json::{Value, json};

    /// Formular wie vom Browser. Teile: Feld, Dateiname, Inhalt.
    fn form(parts: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (field, file, data) in parts {
            out.extend(format!("--GRENZE\r\nContent-Disposition: form-data; name=\"{field}\"{}\r\n\r\n", file.map_or(String::new(), |f| format!("; filename=\"{f}\""))).bytes());
            out.extend(*data);
            out.extend(b"\r\n");
        }
        out.extend(b"--GRENZE--\r\n");
        out
    }
    async fn send(t: &Test, cookie: &str, to: &str, body: Vec<u8>) -> (u16, String) {
        let r = Request::post(format!("/api/servers/mc/{to}")).header("x-panel", "1").header(COOKIE, cookie).header("content-type", "multipart/form-data; boundary=GRENZE").body(Body::from(body)).unwrap();
        let (code, _, body) = t.p.send(r).await;
        (code.as_u16(), serde_json::from_slice::<Value>(&body).ok().and_then(|j| j["error"].as_str().map(Into::into)).unwrap_or_default())
    }
    async fn upload(t: &Test, path: &str, name: &str, data: &[u8]) -> (u16, String) {
        send(t, &t.chef, "upload", form(&[("path", None, path.as_bytes()), ("file", Some(name), data)])).await
    }
    async fn import(t: &Test, name: &str, data: &[u8]) -> (u16, String) { send(t, &t.chef, "import", form(&[("file", Some(name), data)])).await }
    async fn files(t: &Test, path: &str) -> (StatusCode, Value) { t.p.get(&format!("/api/servers/mc/files?path={path}"), &t.chef).await }
    fn root(t: &Test) -> std::path::PathBuf { t.p.state.config.data.join("servers/mc") }

    #[tokio::test]
    async fn browse_edit_upload() {
        let t = Test::new().await;
        std::fs::create_dir_all(root(&t).join("plugins/a")).unwrap();
        assert_eq!(files(&t, "").await.1, json!({"dir": ["eula.txt", "plugins/", "server.jar"]}));
        assert_eq!(files(&t, "eula.txt").await.1, json!({"text": "eula=true\n"}));
        // Mehr als die üblichen 2 MB
        let big = vec![7; 5 << 20];
        assert_eq!(upload(&t, "plugins", "groß.jar", &big).await, (200, String::new()));
        assert!(std::fs::read(root(&t).join("plugins/groß.jar")).unwrap() == big);
        assert_eq!(files(&t, "plugins").await.1, json!({"dir": ["a/", "groß.jar"]}));
        assert_eq!(files(&t, "plugins/groß.jar").await, (StatusCode::BAD_REQUEST, json!({"error": "Datei zu groß für den Editor"})));
        assert_eq!(t.p.post("/api/servers/mc/save", &t.chef, json!({"path": "plugins/a/x.yml", "text": " a: ü\n"})).await.0, StatusCode::OK);
        assert_eq!(files(&t, "plugins/a/x.yml").await.1, json!({"text": " a: ü\n"}));
        // Links im Serverordner bleiben Links
        std::os::unix::fs::symlink("plugins/a/x.yml", root(&t).join("link")).unwrap();
        assert_eq!(t.p.post("/api/servers/mc/save", &t.chef, json!({"path": "link", "text": "eins"})).await.0, StatusCode::OK);
        assert_eq!(std::fs::read(root(&t).join("plugins/a/x.yml")).unwrap(), b"eins");
        assert_eq!(upload(&t, "", "link", b"zwei").await.0, 200);
        assert_eq!(std::fs::read(root(&t).join("plugins/a/x.yml")).unwrap(), b"zwei");
        // Der Dateiname zählt nur ohne Ordner
        assert_eq!(upload(&t, "", "C:\\ordner\\../b.txt", b"b").await.0, 200);
        assert!(root(&t).join("b.txt").exists());
        let what: Vec<_> = t.p.audit().into_iter().map(|x| x.1).collect();
        for w in ["Datei hochgeladen: plugins/groß.jar", "Datei bearbeitet: plugins/a/x.yml"] { assert!(what.iter().any(|x| x == w), "{what:?}"); }
    }

    #[tokio::test]
    async fn rejected_paths_and_forms() {
        let t = Test::new().await;
        std::os::unix::fs::symlink("../..", root(&t).join("raus")).unwrap();
        let before = std::fs::read(t.p.state.config.data.join("panel.db")).unwrap();
        for path in ["..", "../..", "/tmp", "raus", "a/../..", "../mc/../.."] {
            assert_ne!(upload(&t, path, "panel.db", b"x").await.0, 200, "{path}");
            assert_ne!(files(&t, &format!("{path}/panel.db")).await.0, StatusCode::OK, "{path}");
            assert_ne!(t.p.post("/api/servers/mc/save", &t.chef, json!({"path": format!("{path}/panel.db"), "text": "x"})).await.0, StatusCode::OK, "{path}");
        }
        assert!(std::fs::read(t.p.state.config.data.join("panel.db")).unwrap()[..100] == before[..100]);
        std::os::unix::fs::symlink("../../panel.db", root(&t).join("db")).unwrap();
        assert_eq!(upload(&t, "", "db", b"x").await, (400, "Ungültiger Pfad".into()));
        std::fs::remove_file(root(&t).join("db")).unwrap();
        for name in ["", "..", "."] { assert_eq!(upload(&t, "", name, b"x").await.0, 400, "{name}"); }
        assert_eq!(send(&t, &t.chef, "upload", form(&[("file", None, b"undefined")])).await, (400, "Keine Datei ausgewählt".into()));
        assert_eq!(send(&t, &t.chef, "upload", form(&[("file", Some("a"), b"x"), ("path", None, b"b")])).await.0, 400);
        let mut half = form(&[("file", Some("halb"), b"xxxx")]);
        half.truncate(half.len() - 14);
        assert_eq!(send(&t, &t.chef, "upload", half).await.0, 400);
        assert_eq!(t.p.post("/api/servers/mc/save", &t.chef, json!({"path": "x"})).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(files(&t, "").await.1, json!({"dir": ["eula.txt", "raus", "server.jar"]}), "keine Reste");
    }

    #[tokio::test]
    async fn too_big() {
        use tower::ServiceExt;
        let t = Test::new().await;
        let small = axum::Router::new().route("/{n}", axum::routing::post(super::upload)).layer(axum::extract::DefaultBodyLimit::max(100_000)).with_state(t.p.state.clone());
        let r = Request::post("/mc").header(COOKIE, &t.chef).header("x-key", t.p.key(&t.chef)).header("content-type", "multipart/form-data; boundary=GRENZE").body(Body::from(form(&[("file", Some("x"), &[0; 200_000])]))).unwrap();
        assert_eq!(small.oneshot(r).await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(files(&t, "").await.1, json!({"dir": ["eula.txt", "server.jar"]}), "kein Rest");
    }

    #[tokio::test]
    async fn removes_and_respects_the_limit() {
        let t = Test::new().await;
        std::fs::create_dir_all(root(&t).join("logs/alt")).unwrap();
        std::os::unix::fs::symlink("../../panel.db", root(&t).join("logs/link")).unwrap();
        let remove = async |path: &str| t.p.post("/api/servers/mc/remove", &t.chef, json!({"path": path})).await.0.as_u16();
        for bad in ["", ".", "..", "../mc", "../../panel.db", "/tmp", "logs/.."] { assert_eq!(remove(bad).await, 400, "{bad}"); }
        assert_eq!(remove("fehlt").await, 404);
        assert_eq!(remove("logs").await, 200);
        assert!(!root(&t).join("logs").exists() && t.p.state.config.data.join("panel.db").exists());
        assert!(t.p.audit().iter().any(|x| x.1 == "Datei gelöscht: logs"));
        // In Tests ist ein GB der Einstellung ein MB
        assert_eq!(t.act("port", json!({"port": "25565", "ram": "2", "disk": "1"})).await, StatusCode::OK);
        let full = (507, "Dafür reicht der Speicherplatz dieses Servers nicht".to_owned());
        assert_eq!(upload(&t, "", "a", &vec![1; 2 << 20]).await, full);
        assert_eq!(import(&t, "a.jar", &vec![1; 2 << 20]).await, full);
        assert_eq!(import(&t, "a.zip", &zip(&[("a", &vec![1; 2 << 20])])).await.0, 400);
        assert_eq!(upload(&t, "", "b", b"x").await.0, 200);
        assert_eq!(files(&t, "").await.1, json!({"dir": ["b", "eula.txt", "server.jar"]}), "keine Reste");
    }

    #[tokio::test]
    async fn import_zip_and_jar() {
        let t = Test::new().await;
        assert_eq!(import(&t, "neu.JAR", b"jar").await.0, 200);
        assert_eq!(std::fs::read(root(&t).join("server.jar")).unwrap(), b"jar");
        // Gemeinsamer Oberordner fällt weg, Beiwerk von macOS auch
        assert_eq!(import(&t, "welt.zip", &zip(&[("srv/server.jar", b"zip"), ("srv/world/level.dat", b"w"), ("__MACOSX/srv/x", b"m")])).await, (200, String::new()));
        assert_eq!(files(&t, "").await.1, json!({"dir": ["eula.txt", "server.jar", "world/"]}));
        assert_eq!(std::fs::read(root(&t).join("server.jar")).unwrap(), b"zip");
        assert_eq!(import(&t, "b.zip", &zip(&[("world/a", b"1"), ("b", b"2")])).await.0, 200);
        assert!(root(&t).join("world/a").exists() && root(&t).join("world/level.dat").exists());
        assert_eq!(import(&t, "böse.zip", &zip(&[("c", b"1"), ("../../x", b"2")])).await, (400, "Ungültiger Pfad im Archiv: ../../x".into()));
        assert!(!root(&t).join("c").exists());
        for (name, data) in [("a.rar", &b"x"[..]), ("a.zip", b"kein zip"), ("a.zip", &zip(&[]))] { assert_eq!(import(&t, name, data).await.0, 400); }
        assert_eq!(std::fs::read_dir(t.p.state.config.data.join("uploads")).unwrap().count(), 0);
        assert_eq!(t.state().await, "stopped");
        t.act("start", json!({})).await;
        t.wait("running").await;
        assert_eq!(import(&t, "a.zip", &zip(&[("c", b"1")])).await, (409, "Der Server muss dafür gestoppt sein".into()));
        assert_eq!(upload(&t, "", "laufend.txt", b"x").await.0, 200, "einzelne Dateien gehen auch bei laufendem Server");
    }

    #[tokio::test]
    async fn needs_the_right() {
        let t = Test::new().await;
        t.p.user("lena", Role::User);
        let lena = t.p.session("lena");
        let data = form(&[("file", Some("a.jar"), b"x")]);
        assert_eq!(send(&t, &lena, "upload", data.clone()).await.0, 404, "fremder Server");
        t.p.grant("lena", "mc", "start stop restart console");
        for to in ["upload", "import"] { assert_eq!(send(&t, &lena, to, data.clone()).await.0, 403); }
        assert_eq!(t.p.post("/api/servers/mc/save", &lena, json!({"path": "a", "text": ""})).await.0, StatusCode::FORBIDDEN);
        assert_eq!(t.p.get("/api/servers/mc/files", &lena).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&t, "", "upload", data).await.0, 401);
        let denied = t.p.audit().into_iter().filter(|x| x.0 == "lena" && x.2 == "Dafür fehlt dir auf diesem Server die Berechtigung").count();
        assert_eq!(denied, 3);
    }
}
