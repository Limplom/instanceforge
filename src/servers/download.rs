//! Dateien herunterladen, Ordner als ZIP. Das ZIP entsteht erst beim Übertragen und braucht keinen Platz auf der Platte.
use super::{Answer, dir};
use crate::{audit, auth::{Access, Right}, error::{Error, Result}, files::{Node, ServerDir}, state::AppState};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path as UrlPath, Query, State},
    http::{StatusCode, header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE}},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use std::{collections::HashMap, fs::File, io::{self, BufWriter, Read, Write}, path::{Path, PathBuf}, time::Duration};
use tokio::{runtime::Handle, sync::{Semaphore, mpsc}, task::spawn_blocking};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/// Jedes ZIP belegt einen Thread, bis der Browser alles abgeholt hat.
static ZIPS: Semaphore = Semaphore::const_new(8);
/// So lange darf der Browser nichts abholen, bevor das Panel aufgibt.
const PATIENCE: Duration = Duration::from_secs(300);
const PART: usize = 256 << 10;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/servers/{n}/download", get(link)).route("/api/servers/{n}/download/{*path}", get(download))
}

enum Found { File(File, u64), Folder(ServerDir, PathBuf) }

fn find(state: &AppState, server: &str, path: &str) -> Result<Found> {
    let d = dir(state, server)?;
    // Ein Link innerhalb des Serverordners steht für sein Ziel
    let real = d.resolve(path)?;
    if real.to_str().is_some_and(|r| d.is_dir(r)) { return Ok(Found::Folder(d, real)); }
    let file = d.open_file(&real)?;
    let size = file.metadata()?.len();
    Ok(Found::File(file, size))
}
fn busy() -> Error { Error::User(StatusCode::TOO_MANY_REQUESTS, "Es werden schon mehrere Ordner heruntergeladen. Versuche es gleich noch einmal".into()) }

/// Fertige Adresse für `download`. Den Download startet der Browser selbst: Er kann dabei keinen Header mitschicken und
/// zeigt Fehler nur als nackte Seite, deshalb fallen sie schon hier auf.
async fn link(State(state): State<AppState>, a: Access, Query(q): Query<HashMap<String, String>>) -> Answer {
    a.require(Right::Files)?;
    let path = q.get("path").cloned().unwrap_or_default();
    let (server, wanted) = (a.server.clone(), path.clone());
    let found = spawn_blocking(move || find(&state, &server, &wanted)).await.map_err(Error::internal)??;
    if matches!(found, Found::Folder(..)) && ZIPS.available_permits() == 0 { return Err(busy()); }
    // `.` und leere Teile kürzt der Browser, dann passt der Link nicht mehr
    let parts: Vec<String> = path.split('/').filter(|p| !p.is_empty() && *p != ".").map(encode).collect();
    if parts.is_empty() || parts.iter().any(|p| p == "..") { return Err(Error::bad("Ungültiger Pfad")); }
    let to = format!("/api/servers/{}/download/{}", a.server, parts.join("/"));
    let link = a.link(to.clone());
    Ok(Json(json!({ "url": format!("{to}?link={link}") })))
}

async fn download(State(state): State<AppState>, a: Access, UrlPath(path): UrlPath<HashMap<String, String>>) -> Result<Response> {
    let path = path.get("path").cloned().unwrap_or_default();
    let what = format!("Datei heruntergeladen: {path}");
    let result = async {
        a.require(Right::Files)?;
        let (s, server, wanted) = (state.clone(), a.server.clone(), path.clone());
        let found = spawn_blocking(move || find(&s, &server, &wanted)).await.map_err(Error::internal)??;
        let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
        // Nie anzeigen, sondern immer speichern: Der Inhalt ist fremd
        let kind = |k: &str| (CONTENT_TYPE, k.to_owned());
        Ok(match found {
            Found::File(file, size) => {
                // Ein Log kann weiterwachsen, während es übertragen wird
                let file = tokio::io::AsyncReadExt::take(tokio::fs::File::from_std(file), size);
                let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, PART));
                ([kind("application/octet-stream"), (CONTENT_LENGTH, size.to_string()), (CONTENT_DISPOSITION, attachment(&name))], body).into_response()
            }
            Found::Folder(d, real) => {
                let permit = ZIPS.try_acquire().map_err(|_| busy())?;
                let (tx, mut rx) = mpsc::channel(4);
                let (top, to) = (name.clone(), Handle::current());
                spawn_blocking(move || {
                    let _permit = permit;
                    if let Err(e) = pack(&d, &real, &top, Pipe { tx: tx.clone(), to: to.clone() }) {
                        tracing::warn!("Download eines Ordners abgebrochen: {e:?}");
                        // Der Browser soll das halbe ZIP nicht für fertig halten
                        let _ = to.block_on(tokio::time::timeout(PATIENCE, tx.send(Err(io::Error::other("abgebrochen")))));
                    }
                });
                let body = Body::from_stream(futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx)));
                ([kind("application/zip"), (CONTENT_DISPOSITION, attachment(&format!("{name}.zip")))], body).into_response()
            }
        })
    }.await;
    audit::record_result(&state, &a.user.name, &a.server, &what, result)
}

/// Schreibt aus einem blockierenden Thread in die Antwort.
struct Pipe { tx: mpsc::Sender<io::Result<Bytes>>, to: Handle }
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let part = Ok(Bytes::copy_from_slice(buf));
        match self.to.block_on(tokio::time::timeout(PATIENCE, self.tx.send(part))) {
            Ok(Ok(())) => Ok(buf.len()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// Ordner `from` als ZIP nach `out`, alles darin unter `top`. Symlinks fehlen: Sie könnten nach draußen zeigen, und
/// unter Windows lassen sie sich nicht entpacken.
fn pack(d: &ServerDir, from: &Path, top: &str, out: impl Write) -> Result<()> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut zip = ZipWriter::new_stream(BufWriter::with_capacity(PART, out));
    let mut buf = vec![0; 128 << 10];
    d.walk(from.to_str().ok_or_else(|| Error::bad("Ungültiger Pfad"))?, &mut |path, node| {
        let rel = path.strip_prefix(from).unwrap_or(path).to_string_lossy().into_owned();
        let name = if rel.is_empty() { top.to_owned() } else { format!("{top}/{rel}") };
        match node {
            Node::Dir => zip.add_directory(name, options).map_err(Error::internal)?,
            Node::File(file) => {
                let size = file.metadata()?.len();
                zip.start_file(name, options.large_file(size >= u32::MAX.into())).map_err(Error::internal)?;
                let mut file = file.take(size);
                loop { match file.read(&mut buf)? { 0 => break, n => zip.write_all(&buf[..n])? } }
            }
            Node::Link(_) => {}
        }
        Ok(())
    })?;
    Ok(zip.finish().map_err(Error::internal)?.flush()?)
}

/// Für einen Teil einer Adresse oder eines Headers.
fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}
/// Den Namen bestimmt, wer die Datei angelegt hat. Er darf den Header nicht verlassen.
fn attachment(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "-._ ".contains(c) { c } else { '_' }).collect();
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{}", encode(name))
}

#[cfg(test)]
mod tests {
    use crate::{archive::{Archive, Limits}, servers::tests::Test};
    use axum::{body::Body, http::{HeaderMap, Request, StatusCode, header::COOKIE}};

    /// Wie die Oberfläche: Adresse holen, dann ruft der Browser sie ohne `X-Key` ab.
    async fn fetch(t: &Test, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let path: String = path.bytes().map(|b| format!("%{b:02X}")).collect();
        let (code, j) = t.p.get(&format!("/api/servers/mc/download?path={path}"), &t.chef).await;
        if code != StatusCode::OK { return (code, HeaderMap::new(), j["error"].as_str().unwrap().into()); }
        let (code, headers, body) = t.p.send(Request::get(j["url"].as_str().unwrap()).header(COOKIE, &t.chef).body(Body::empty()).unwrap()).await;
        (code, headers, body.to_vec())
    }

    #[tokio::test]
    async fn files_and_folders() {
        let t = Test::new().await;
        let root = t.p.state.config.data.join("servers/mc");
        std::fs::create_dir_all(root.join("plugins/leer")).unwrap();
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        std::fs::write(root.join("plugins/groß.jar"), &big).unwrap();
        for name in ["ü \"a\"; filename=x.html", "50% #1?.txt", "a\r\nX-Evil: 1", "a\\b"] {
            std::fs::write(root.join(name), name).unwrap();
            let (code, headers, body) = fetch(&t, name).await;
            assert_eq!((code, body), (StatusCode::OK, name.as_bytes().to_vec()), "{name:?}");
            assert!(!headers.contains_key("x-evil"));
            assert_eq!(headers["content-type"], "application/octet-stream");
            let how = headers["content-disposition"].to_str().unwrap();
            assert!(how.starts_with("attachment; filename=\"") && how.matches('"').count() == 2, "{how}");
        }
        assert_eq!(fetch(&t, "plugins/groß.jar").await.2, big);

        // Links: nach drinnen das Ziel, nach draußen nichts
        std::fs::write(t.p.state.config.data.join("geheim"), "geheim").unwrap();
        for (from, to) in [("innen", "plugins"), ("aussen", "../../geheim"), ("ordner", "../.."), ("plugins/raus", "../../../geheim")] { std::os::unix::fs::symlink(to, root.join(from)).unwrap(); }
        for path in ["aussen", "ordner", "ordner/geheim", "plugins/raus", "../../geheim", "/etc/passwd", "", "."] { assert_eq!(fetch(&t, path).await.0, StatusCode::BAD_REQUEST, "{path}"); }
        assert_eq!(fetch(&t, "fehlt").await.0, StatusCode::NOT_FOUND);

        for name in ["plugins", "innen"] {
            let (code, headers, body) = fetch(&t, name).await;
            assert_eq!((code, headers["content-type"].to_str().unwrap()), (StatusCode::OK, "application/zip"));
            assert!(headers["content-disposition"].to_str().unwrap().contains(&format!("filename=\"{name}.zip\"")));
            let file = t.p.state.config.data.join("x.zip");
            std::fs::write(&file, body).unwrap();
            let mut zip = Archive::open(std::fs::File::open(&file).unwrap(), Limits::default()).unwrap();
            assert_eq!(zip.names().collect::<Vec<_>>(), [format!("{name}/groß.jar")]);
            assert_eq!(zip.read(&format!("{name}/groß.jar"), 9 << 20).unwrap().unwrap(), big);
        }
        let log = t.p.get("/api/audit", &t.chef).await.1.to_string();
        assert!(log.contains("Datei heruntergeladen: plugins/groß.jar"), "{log}");
    }
}
