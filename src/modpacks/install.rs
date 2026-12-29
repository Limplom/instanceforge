//! Ein Modpack auf einem gestoppten Server einrichten. Alles wird zuerst in einem eigenen Ordner geladen und geprüft.
//! Erst dann werden Dateien getauscht, und zwar durch Umbenennen mit Merkliste: Klappt danach noch etwas nicht
//! (auch die Installation des Loaders), wird alles zurückgetauscht.
use super::{Choice, MAX_PACK, Source, Upload, index::{self, Files, PackFile}, is_pack, link};
use crate::{
    archive::Archive,
    curseforge::Key,
    error::{Error, Result},
    fetch::{Fetch, Hosts, PACK_HOSTS, Sum, hex},
    files::{Node, ServerDir},
    minecraft::label,
    model::ServerSpec,
    modrinth::{self, slug},
    servers::{self, Live, Reserved},
    state::AppState,
};
use axum::http::StatusCode;
use futures_util::{StreamExt, TryStreamExt};
use serde_json::{Value, json};
use sha1::Digest;
use std::{collections::HashMap, io::Read, sync::{Arc, atomic::{AtomicU64, AtomicUsize, Ordering}}};

const MAX_FILE: u64 = 1 << 30;
const MAX_TOTAL: u64 = 16 << 30;
const TEMP: &str = ".modpack-";
/// Gehört dem Server, ein Modpack fasst es nicht an.
const KEEP: &[&str] = &["eula.txt", "server.jar", "whitelist.json", "banned-players.json", "banned-ips.json", "ops.json"];
/// Teile einer Launcher-Instanz oder eines fertigen Servers, die hier nichts verloren haben. Den Loader lädt das Panel selbst.
const CLIENT: &[&str] = &["saves", "screenshots", "logs", "crash-reports", "resourcepacks", "shaderpacks", "options.txt", "servers.dat", "libraries", "versions", "assets", "downloads", "backups", "mods/.index"];

/// Angaben zum eingerichteten Modpack für die Oberfläche.
pub fn info(state: &AppState, server: &str) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(servers::store(state, server).join("pack.json")).ok()?).ok()
}
/// Der Server hat eine andere Version bekommen, das Modpack gilt nicht mehr.
pub fn forget(state: &AppState, server: &str) -> Result<()> {
    match std::fs::remove_file(servers::store(state, server).join("pack.json")) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()), _ => Ok(()) }
}
fn save_info(state: &AppState, server: &str, info: &Value) -> Result<()> {
    let store = servers::store(state, server);
    std::fs::create_dir_all(&store)?;
    std::fs::write(store.join("pack.json.tmp"), info.to_string())?;
    Ok(std::fs::rename(store.join("pack.json.tmp"), store.join("pack.json"))?)
}

/// Ordner mit einer Welt. Verlässlicher als der Name in server.properties.
fn worlds(dir: &ServerDir) -> Result<Vec<String>> {
    let world = |d: &str| d == "world" || dir.is_file(&format!("{d}/level.dat")) || dir.is_file(&format!("{d}/level.dat_old"));
    Ok(dir.list("")?.into_iter().filter(|e| e.dir && world(&e.name)).map(|e| e.name).collect())
}
pub fn has_world(dir: &ServerDir) -> Result<bool> { Ok(!worlds(dir)?.is_empty()) }
pub fn mismatch(pack: &str, spec: &ServerSpec) -> Error {
    Error::conflict(format!("Das Modpack braucht {pack}, dieser Server hat {} für {}. Lege dafür einen neuen Server an, damit die Welt nicht beschädigt wird", label(spec.kind), spec.version))
}

/// Im Hintergrund einrichten. `reserved` hält den Server so lange belegt. Gilt für den CurseForge-Schlüssel von `user`.
pub fn start(state: &AppState, server: &str, user: &str, choice: Choice, reserved: Reserved) {
    let (state, server, user) = (state.clone(), server.to_owned(), user.to_owned());
    tokio::spawn(async move {
        let live = state.servers.get(&server);
        let files = live.files.lock().await;
        let job = Job { state: &state, server: &server, user: &user, live: &live };
        if let Err(e) = job.run(choice).await { live.log(format!("[Panel] Modpack fehlgeschlagen: {}", servers::public(&e))); }
        drop(files);
        drop(reserved);
    });
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(Error::internal)?
}

struct Job<'a> { state: &'a AppState, server: &'a str, user: &'a str, live: &'a Arc<Live> }

impl Job<'_> {
    fn log(&self, line: String) { self.live.log(format!("[Panel] {line}")); }

    async fn run(&self, choice: Choice) -> Result<()> {
        let dir = Arc::new(servers::dir(self.state, self.server)?);
        let d = dir.clone();
        blocking(move || {
            // Reste, falls das Panel mittendrin beendet wurde
            for e in d.list("")?.into_iter().filter(|e| e.name.starts_with(TEMP)) { d.remove(&e.name)?; }
            Ok(())
        }).await?;
        let new = format!("{TEMP}{:016x}", rand::random::<u64>());
        dir.create_dir(&new)?;
        let result = self.install(choice, &dir, &new).await;
        let cleaned = blocking(move || dir.remove(&new)).await;
        result.and(cleaned)
    }

    async fn install(&self, choice: Choice, dir: &Arc<ServerDir>, new: &str) -> Result<()> {
        let fetch = Fetch::new()?.within(servers::disk::left(self.state, self.server));
        let mut spec = servers::spec(self.state, self.server)?;
        let (upload, title, version, slug_) = match choice.source {
            // Bleibt bei einem Fehler liegen, damit ein neuer Versuch möglich ist
            Source::Upload(path) => (Upload { key: String::new(), path, keep: true }, None, String::new(), None),
            Source::Modrinth(v) => {
                let project = modrinth::project(&fetch, &v.project_id).await?;
                let title = project["title"].as_str().unwrap_or(&v.project_id).to_owned();
                self.log(format!("Lade Modpack {title} {} ...", v.version_number));
                let file = v.file(is_pack).ok_or_else(|| Error::bad("Unbekanntes Modpack"))?;
                let (upload, out) = Upload::new(self.state)?;
                fetch.save(&file.url, Hosts::Only(PACK_HOSTS), Some(&Sum::from_hashes(&file.hashes)?), MAX_PACK, out).await?;
                (upload, Some(title), v.version_number.clone(), project["slug"].as_str().map(str::to_owned))
            }
        };
        let (zip, index) = super::open(&upload.path).await?;
        let own = title.is_none();
        let title = title.unwrap_or_else(|| index.name.clone());
        let version = if own { index.version.clone() } else { version };
        if own { self.log(format!("Richte eigenes Modpack {title} ein ...")); }
        if (&index.game, index.kind) != (&spec.version, spec.kind) && has_world(dir)? { return Err(mismatch(&index.needs(), &spec)); }

        let (files, missing) = match index.files {
            Files::CurseForge(list) if list.is_empty() => Default::default(),
            Files::CurseForge(list) => lookup(&Key::of(self.state, self.user)?, &fetch, &list).await?,
            Files::Direct(files) => (files, Vec::new()),
        };
        self.download(&fetch, files, dir, new).await?;
        unpack(zip, dir, new, index.dirs, index.sorted && !index.server).await?;
        if !index.sorted {
            match client_only(&fetch, dir, new).await {
                Ok(names) => for n in names { self.log(format!("Nur für Spieler, auf dem Server weggelassen: {n}")); },
                Err(e) => self.log(format!("Warnung: Client-Mods konnten nicht geprüft werden ({})", servers::public(&e))),
            }
        }

        let time: String = self.state.db.lock().query_row("SELECT strftime('%Y-%m-%d_%H-%M-%S', 'now', 'localtime')", [], |r| r.get(0))?;
        let old = format!("vor-modpack-{time}");
        let (d, from, to) = (dir.clone(), new.to_owned(), old.clone());
        let swap = blocking(move || Swap::run(d, &from, &to)).await?;
        (spec.kind, spec.game, spec.version) = (index.kind, slug(index.kind), index.game);
        (spec.loader, spec.installed) = (Some(index.loader), None);
        let info = json!({ "title": title, "version": version, "slug": slug_, "missing": missing });
        let done = async {
            self.loader(&mut spec).await?;
            save_info(self.state, self.server, &info)?;
            servers::save_spec(self.state, &spec)
        }.await;
        if let Err(e) = done {
            blocking(move || swap.undo()).await?;
            return Err(e);
        }
        if dir.exists(&old)? { self.log(format!("Bisherige Mods und ersetzte Dateien liegen im Ordner {old}")); }
        self.log(format!("Modpack {title} ist eingerichtet ({}, Minecraft {}).", label(spec.kind), spec.version));
        for m in &missing { self.log(format!("Fehlt, bitte von Hand in den Ordner mods laden: {} {}", m["name"].as_str().unwrap_or_default(), m["url"].as_str().unwrap_or_default())); }
        if own { let _ = std::fs::remove_file(&upload.path); }
        Ok(())
    }

    async fn loader(&self, spec: &mut ServerSpec) -> Result<()> {
        #[cfg(test)]
        if let Some(done) = super::tests::loader(spec) { return done; }
        servers::install_files(self.state, spec, self.live).await
    }

    async fn download(&self, fetch: &Fetch, files: Vec<PackFile>, dir: &ServerDir, new: &str) -> Result<()> {
        let (count, done, size) = (files.len(), AtomicUsize::new(0), AtomicU64::new(0));
        futures_util::stream::iter(files).map(Ok).try_for_each_concurrent(4, |f| {
            let (done, size) = (&done, &size);
            async move {
                let path = format!("{new}/{}", f.path);
                if let Some((parent, _)) = path.rsplit_once('/') { dir.create_dir(parent)?; }
                let file = dir.create(&path)?;
                let n = fetch.save(&f.url, Hosts::Only(PACK_HOSTS), Some(&f.sum), MAX_FILE, file.file()?).await.map_err(|e| match e {
                    Error::User(code, m) => Error::User(code, format!("{m} ({})", f.path)),
                    e => e,
                })?;
                if size.fetch_add(n, Ordering::Relaxed) + n > MAX_TOTAL { return Err(Error::bad("Das Modpack ist zu groß")); }
                file.commit_later()?;
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 20 == 0 || n == count { self.log(format!("Modpack: {n} von {count} Dateien geladen")); }
                Ok(())
            }
        }).await
    }
}

/// Dateien eines CurseForge-Modpacks nachschlagen. Rückgabe: Downloads und was man von Hand holen muss.
async fn lookup(key: &Key, fetch: &Fetch, list: &[(u64, u64)]) -> Result<(Vec<PackFile>, Vec<Value>)> {
    let (mut files, mut mods) = (HashMap::new(), HashMap::new());
    let by_id = |v: Value| match v { Value::Array(a) => a.into_iter().filter_map(|x| Some((x["id"].as_u64()?, x))).collect(), _ => Vec::new() };
    for part in list.chunks(200) {
        let (projects, ids): (Vec<_>, Vec<_>) = part.iter().copied().unzip();
        files.extend(by_id(key.call(fetch, "/v1/mods/files", &[], Some(json!({ "fileIds": ids }))).await?));
        mods.extend(by_id(key.call(fetch, "/v1/mods", &[], Some(json!({ "modIds": projects }))).await?));
    }
    let (mut load, mut missing) = (Vec::new(), Vec::new());
    for (project, id) in list {
        let (file, project_info) = (files.get(id).unwrap_or(&Value::Null), mods.get(project).unwrap_or(&Value::Null));
        // 6 = Mods. Ressourcenpakete und Shader braucht ein Server nicht
        if project_info["classId"].as_u64().is_some_and(|c| c != 6) { continue; }
        let name = file["fileName"].as_str();
        match (name, file["downloadUrl"].as_str(), link::sha1(file)) {
            (Some(name), Some(url), Some(sum)) => {
                let path = index::clean_path(&format!("mods/{}", name.rsplit(['/', '\\']).next().unwrap_or_default()))?;
                load.push(PackFile { path, url: url.into(), sum: Sum::Sha1(sum) });
            }
            _ if missing.len() < 100 => {
                let name = name.or(project_info["name"].as_str()).map_or_else(|| format!("Projekt {project}"), str::to_owned);
                let page = project_info["links"]["websiteUrl"].as_str().filter(|l| l.starts_with("https://"));
                missing.push(json!({ "name": name, "url": page.map_or(String::new(), |p| format!("{p}/files/{id}")) }));
            }
            _ => {}
        }
    }
    Ok((load, missing))
}

/// Beigelegte Dateien nach `new` entpacken. `sorted`: ohne auszusortieren.
async fn unpack(mut zip: Archive, dir: &Arc<ServerDir>, new: &str, dirs: Vec<String>, sorted: bool) -> Result<()> {
    let (dir, new) = (dir.clone(), new.to_owned());
    blocking(move || {
        for from in dirs {
            zip.unpack(&dir, |name| {
                let rel = name.strip_prefix(&from)?;
                let client = CLIENT.iter().any(|c| rel.strip_prefix(c).is_some_and(|r| r.is_empty() || r.starts_with('/')));
                (sorted || !client).then(|| format!("{new}/{rel}"))
            })?;
        }
        Ok(())
    }).await
}

/// Mods aussortieren, die laut Modrinth nur im Client laufen. CurseForge und Prism kennzeichnen das nicht, auf
/// Forge-Servern führen sie oft zum Absturz. Rückgabe: ihre Namen.
async fn client_only(fetch: &Fetch, dir: &Arc<ServerDir>, new: &str) -> Result<Vec<String>> {
    let (d, mods) = (dir.clone(), format!("{new}/mods"));
    if !dir.is_dir(&mods) { return Ok(Vec::new()); }
    let sums: HashMap<String, String> = blocking(move || {
        d.list(&mods)?.into_iter().filter(|e| !e.dir && e.name.ends_with(".jar")).map(|e| {
            let (mut file, mut sha1, mut buf) = (d.open_file(format!("{mods}/{}", e.name))?, sha1::Sha1::new(), vec![0; 64 << 10]);
            loop { match file.read(&mut buf)? { 0 => break, n => sha1.update(&buf[..n]) } }
            Ok((hex(&sha1.finalize()), e.name))
        }).collect()
    }).await?;
    if sums.is_empty() { return Ok(Vec::new()); }
    let found = modrinth::client_only(fetch, sums.keys().cloned().collect()).await?;
    let mut names: Vec<String> = found.iter().filter_map(|s| sums.get(s).cloned()).collect();
    names.sort();
    if !names.is_empty() { dir.create_dir(format!("{new}/mods-nur-client"))?; }
    for n in &names { dir.rename(&format!("{new}/mods/{n}"), &format!("{new}/mods-nur-client/{n}"))?; }
    Ok(names)
}

/// Getauschte Dateien, zum Zurücknehmen.
struct Swap { dir: Arc<ServerDir>, steps: Vec<Step> }
enum Step { Moved { from: String, to: String }, Created(String) }

impl Swap {
    /// Alles aus `new` an seinen Platz bringen. Bisherige Mods und ersetzte Dateien kommen nach `old`.
    fn run(dir: Arc<ServerDir>, new: &str, old: &str) -> Result<Self> {
        let mut swap = Self { dir, steps: Vec::new() };
        match swap.fill(new, old) {
            Ok(()) => Ok(swap),
            Err(e) => { swap.undo()?; Err(e) }
        }
    }

    fn fill(&mut self, new: &str, old: &str) -> Result<()> {
        let mut files = Vec::new();
        self.dir.walk(new, &mut |path, node| {
            if !matches!(node, Node::Dir) { files.push(path.to_str().and_then(|p| p.strip_prefix(new)).map(|p| p.trim_start_matches('/').to_owned()).ok_or_else(|| Error::bad("Ungültiger Dateiname im Modpack"))?); }
            Ok(())
        })?;
        let mut keep: Vec<String> = KEEP.iter().map(|k| (*k).to_owned()).chain(worlds(&self.dir)?).collect();
        if self.dir.exists("server.properties")? { keep.push("server.properties".into()); }
        if self.dir.exists("mods")? && self.dir.list("mods").map_or(true, |l| !l.is_empty()) { self.rename("mods".into(), format!("{old}/mods"))?; }
        for rel in files {
            if keep.iter().any(|k| rel.split('/').next() == Some(k)) { continue; }
            if self.dir.exists(&rel)? { self.rename(rel.clone(), format!("{old}/{rel}"))?; }
            self.rename(format!("{new}/{rel}"), rel)?;
        }
        self.dir.sync()
    }

    fn rename(&mut self, from: String, to: String) -> Result<()> {
        // Den obersten Ordner merken, den es noch nicht gab
        for (i, _) in to.match_indices('/') {
            if self.dir.exists(&to[..i])? { continue; }
            self.dir.create_dir(&to[..i])?;
            self.steps.push(Step::Created(to[..i].to_owned()));
        }
        self.dir.rename(&from, &to)?;
        self.steps.push(Step::Moved { from, to });
        Ok(())
    }

    /// Alten Stand wiederherstellen.
    fn undo(self) -> Result<()> {
        for step in self.steps.into_iter().rev() {
            match step {
                Step::Moved { from, to } => self.dir.rename(&to, &from)?,
                Step::Created(d) => match self.dir.remove(&d) { Err(Error::User(StatusCode::NOT_FOUND, _)) => {} r => r? },
            }
        }
        self.dir.sync()
    }
}

