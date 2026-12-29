//! Zugriff auf Dateien im Serverordner. Der Spielserver kann dort jederzeit alles ändern, auch Symlinks
//! anlegen. Alle Zugriffe gehen deshalb über einen geöffneten Ordner (cap-std, unter Linux openat2 mit
//! RESOLVE_BENEATH): Der Kernel selbst lehnt jeden Pfad ab, der hinausführt. Eine Prüfung vorab gibt es nicht.
//!
//! Die Funktionen blockieren. Für kleine Dateien ist das egal, `remove` auf große Ordner gehört in `spawn_blocking`.
use crate::error::{Error, Result};
use axum::http::StatusCode;
use cap_std::{ambient_authority, fs::{Dir, File, MetadataExt, OpenOptions, OpenOptionsExt, Permissions, PermissionsExt}};
use std::{collections::HashSet, ffi::{OsStr, OsString}, io::{self, ErrorKind, Read, Write}, path::{Path, PathBuf}};

const MAX_ENTRIES: usize = 20_000;
/// So viele Bytes belegen die noch nicht besuchten Ordner, die sich `walk` merkt.
const MAX_WAITING: usize = 128 << 20;
/// So viele Einträge besucht `walk`. Sonst nimmt es kein Ende, wenn ein Server schneller neue anlegt.
const MAX_WALK: usize = 10_000_000;
/// So viele Dateien mit mehreren Namen merkt sich `size`, danach zählt jeder Name.
const MAX_LINKED: usize = 1_000_000;
/// Längere Pfade nimmt der Kernel nicht, `size` geht sie in Stücken.
const MAX_PATH: usize = 4000;

pub struct ServerDir(Dir);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry { pub name: String, pub dir: bool }

/// Belegter Platz und Zahl der Einträge eines Ordners.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size { pub bytes: u64, pub files: u64 }

/// Was `ServerDir::walk` antrifft. Sockets, FIFOs und Geräte werden übergangen.
pub enum Node { Dir, File(std::fs::File), Link(PathBuf) }

fn invalid() -> Error { Error::bad("Ungültiger Pfad") }

/// Fehler beim Schreiben oder Lesen von Serverdateien als Text für den Benutzer.
pub fn explain(e: io::Error) -> Error {
    match (e.kind(), e.raw_os_error()) {
        // Ohne Betriebssystem-Code stammt der Fehler von cap-std: Der Pfad führt hinaus
        (ErrorKind::PermissionDenied, None) => invalid(),
        (ErrorKind::PermissionDenied, _) => Error::bad("Das Panel hat für diese Datei keine Rechte"),
        (ErrorKind::InvalidInput | ErrorKind::InvalidFilename | ErrorKind::NotADirectory, _) | (_, Some(libc::ELOOP)) => invalid(),
        (ErrorKind::IsADirectory, _) => Error::bad("Das ist ein Ordner"),
        (ErrorKind::NotFound, _) => Error::not_found("Datei nicht gefunden"),
        (ErrorKind::AlreadyExists, _) => Error::conflict("Name existiert schon"),
        (ErrorKind::QuotaExceeded, None) => Error::User(StatusCode::INSUFFICIENT_STORAGE, "Dafür reicht der Speicherplatz dieses Servers nicht".into()), // aus `Room`
        (ErrorKind::StorageFull | ErrorKind::QuotaExceeded, _) => Error::User(StatusCode::INSUFFICIENT_STORAGE, "Kein Speicherplatz mehr frei".into()),
        _ => Error::internal(e),
    }
}

/// Ordner und letzter Bestandteil eines Pfads. Der Serverordner selbst hat keinen.
fn split(p: &Path) -> Result<(&Path, &OsStr)> {
    let name = p.file_name().ok_or_else(invalid)?;
    let parent = p.parent().filter(|x| !x.as_os_str().is_empty()).unwrap_or(Path::new("."));
    Ok((parent, name))
}

fn temp_name() -> String { format!(".{:016x}.tmp", rand::random::<u64>()) }

impl ServerDir {
    /// `root` ist der Serverordner. Sein Pfad gehört dem Panel, erst der Inhalt ist nicht vertrauenswürdig.
    pub fn open(root: &Path) -> Result<Self> {
        Dir::open_ambient_dir(root, ambient_authority()).map(Self).map_err(|e| match e.kind() {
            ErrorKind::NotFound => Error::not_found("Server nicht gefunden"),
            _ => Error::internal(e),
        })
    }

    pub fn try_clone(&self) -> Result<Self> { self.0.try_clone().map(Self).map_err(explain) }

    /// Normale Datei zum Lesen öffnen. O_NONBLOCK, damit ein FIFO nicht hängt, sondern abgelehnt wird.
    pub fn open_file(&self, rel: impl AsRef<Path>) -> Result<std::fs::File> {
        let f = self.0.open_with(rel, OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)).map_err(|e| match e.raw_os_error() {
            Some(libc::ENXIO) => Error::bad("Das ist keine normale Datei"), // Socket
            _ => explain(e),
        })?;
        let meta = f.metadata().map_err(explain)?;
        if meta.is_dir() { return Err(Error::bad("Das ist ein Ordner")); }
        if !meta.is_file() { return Err(Error::bad("Das ist keine normale Datei")); }
        Ok(f.into_std())
    }

    /// Datei mit höchstens `max` Bytes lesen.
    pub fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        // Beim Lesen begrenzen, nicht vorher: Die Datei kann währenddessen wachsen
        self.open_file(rel)?.take(max + 1).read_to_end(&mut data).map_err(explain)?;
        if data.len() as u64 > max { return Err(Error::bad("Datei zu groß")); }
        Ok(data)
    }

    /// Wie `read`, eine fehlende Datei ist `None`.
    pub fn read_opt(&self, rel: &str, max: u64) -> Result<Option<Vec<u8>>> {
        match self.read(rel, max) {
            Err(Error::User(StatusCode::NOT_FOUND, _)) => Ok(None),
            r => r.map(Some),
        }
    }

    pub fn is_file(&self, rel: &str) -> bool { self.0.metadata(rel).is_ok_and(|m| m.is_file()) }
    pub fn is_dir(&self, rel: &str) -> bool { self.0.metadata(if rel.is_empty() { "." } else { rel }).is_ok_and(|m| m.is_dir()) }

    /// Neue Datei beginnen. Unter dem richtigen Namen erscheint sie erst mit `NewFile::commit`.
    pub fn create(&self, rel: impl AsRef<Path>) -> Result<NewFile> {
        let (parent, name) = split(rel.as_ref())?;
        let dir = self.0.open_dir(parent).map_err(explain)?;
        let temp = temp_name();
        let file = dir.open_with(&temp, OpenOptions::new().write(true).create_new(true)).map_err(explain)?;
        Ok(NewFile { dir, file, temp, name: name.into(), done: false })
    }

    /// Symlinks innerhalb des Ordners auflösen, damit eine Änderung die verlinkte Datei trifft statt den Link zu ersetzen.
    pub fn resolve(&self, rel: &str) -> Result<PathBuf> {
        match self.0.canonicalize(rel) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(rel.into()),
            r => r.map_err(explain),
        }
    }

    /// Datei atomar schreiben. Ein Symlink an dieser Stelle wird ersetzt, nicht verfolgt.
    pub fn write(&self, rel: impl AsRef<Path>, data: &[u8]) -> Result<()> {
        let mut f = self.create(rel)?;
        f.file.write_all(data).map_err(explain)?;
        f.commit()
    }

    /// Inhalt eines Ordners, sortiert. `""` ist der Serverordner. Symlinks nach draußen gelten als Datei.
    pub fn list(&self, rel: &str) -> Result<Vec<Entry>> {
        let dir = self.0.open_dir(if rel.is_empty() { "." } else { rel }).map_err(explain)?;
        let mut res = Vec::new();
        for e in dir.entries().map_err(explain)? {
            let e = e.map_err(explain)?;
            if res.len() == MAX_ENTRIES { return Err(Error::bad("Der Ordner hat zu viele Einträge")); }
            // Kann zwischenzeitlich gelöscht sein
            let Ok(kind) = e.file_type() else { continue };
            // Vom Serverordner aus auflösen, damit `../` im Link erlaubt bleibt, solange er drinnen endet
            let is_dir = kind.is_dir() || kind.is_symlink() && self.0.metadata(Path::new(rel).join(e.file_name())).is_ok_and(|m| m.is_dir());
            res.push(Entry { name: e.file_name().to_string_lossy().into_owned(), dir: is_dir });
        }
        res.sort();
        Ok(res)
    }

    /// Ordner samt fehlender Eltern anlegen. Bestehende Ordner sind kein Fehler.
    pub fn create_dir(&self, rel: impl AsRef<Path>) -> Result<()> { self.0.create_dir_all(rel).map_err(explain) }

    /// Umbenennen oder verschieben, auch ganze Ordner. Eine Datei am Ziel wird ersetzt, ein voller Ordner nicht.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> { self.0.rename(from, &self.0, to).map_err(explain) }

    /// Gibt es den Eintrag? Zählt auch Symlinks, die ins Leere oder nach draußen zeigen.
    pub fn exists(&self, rel: &str) -> Result<bool> {
        match self.0.symlink_metadata(rel) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            r => r.map(|_| true).map_err(explain),
        }
    }

    /// Dieselbe Datei unter einem zweiten Namen, ohne weiteren Platz zu brauchen.
    pub fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<()> { self.0.hard_link(from, &self.0, to).map_err(explain) }

    /// Symlink mit beliebigem Ziel anlegen. Unbedenklich, weil jeder Zugriff hier den Ordner nicht verlassen kann.
    pub fn link(&self, target: &Path, rel: &Path) -> Result<()> { self.0.symlink_contents(target, rel).map_err(explain) }

    /// Alles unter `rel` besuchen, Ordner vor ihrem Inhalt, Symlinks nur als Link. Was währenddessen verschwindet, fehlt.
    pub fn walk(&self, rel: &str, visit: &mut dyn FnMut(&Path, Node) -> Result<()>) -> Result<()> {
        // Ordner werden vorgemerkt statt rekursiv besucht, siehe `remove`
        let (mut waiting, mut size, mut count) = (Vec::new(), 0, 0);
        let weight = |p: &PathBuf| p.as_os_str().len() + size_of::<PathBuf>();
        self.visit(rel.into(), &mut waiting, visit)?;
        size += waiting.iter().map(weight).sum::<usize>();
        while let Some(at) = waiting.pop() {
            size -= weight(&at);
            let entries = match self.0.read_dir(&at) { Err(e) if e.kind() == ErrorKind::NotFound => continue, r => r.map_err(explain)? };
            for e in entries {
                count += 1;
                if count > MAX_WALK { return Err(Error::bad("Zu viele Dateien")); }
                let known = waiting.len();
                self.visit(at.join(e.map_err(explain)?.file_name()), &mut waiting, visit)?;
                size += waiting[known..].iter().map(weight).sum::<usize>();
                if size > MAX_WAITING { return Err(Error::bad("Zu viele Ordner")); }
            }
        }
        Ok(())
    }

    fn visit(&self, path: PathBuf, waiting: &mut Vec<PathBuf>, visit: &mut dyn FnMut(&Path, Node) -> Result<()>) -> Result<()> {
        let gone = |e: &Error| matches!(e, Error::User(StatusCode::NOT_FOUND, _));
        let kind = match self.0.symlink_metadata(&path).map_err(explain) { Err(e) if gone(&e) => return Ok(()), r => r?.file_type() };
        let node = if kind.is_dir() {
            waiting.push(path.clone());
            Node::Dir
        } else if kind.is_symlink() {
            match self.0.read_link_contents(&path).map_err(explain) { Err(e) if gone(&e) => return Ok(()), r => Node::Link(r?) }
        } else if kind.is_file() {
            match self.open_file(&path) { Err(e) if gone(&e) => return Ok(()), r => Node::File(r?) }
        } else {
            return Ok(());
        };
        visit(&path, node)
    }

    /// Belegter Platz. Zählt wirklich belegte Blöcke, eine Datei mit mehreren Namen nur einmal und folgt keinem Link. Öffnet
    /// keine Dateien. Was sich nicht lesen lässt, fehlt, und nach `MAX_WALK` Einträgen ist Schluss: Es ist mindestens so viel.
    pub fn size(&self) -> Size {
        let weight = |p: &PathBuf| p.as_os_str().len() + size_of::<PathBuf>();
        let (mut waiting, mut held, mut linked, mut sum) = (vec![PathBuf::from(".")], 0, HashSet::new(), Size::default());
        while let Some(at) = waiting.pop() {
            held -= if at == Path::new(".") { 0 } else { weight(&at) };
            let Ok(entries) = self.deep(&at).and_then(|d| d.entries()) else { continue };
            for e in entries {
                let Some((e, meta)) = e.ok().and_then(|e| { let m = e.metadata().ok()?; Some((e, m)) }) else { continue };
                sum.files += 1;
                if meta.is_dir() {
                    let path = at.join(e.file_name());
                    held += weight(&path);
                    waiting.push(path);
                } else if meta.nlink() > 1 && linked.len() < MAX_LINKED && !linked.insert((meta.dev(), meta.ino())) { continue; }
                sum.bytes = sum.bytes.saturating_add(meta.blocks().saturating_mul(512));
                if sum.files >= MAX_WALK as u64 || held > MAX_WAITING { return sum; }
            }
        }
        sum
    }

    /// Ordner öffnen, auch wenn sein Pfad zu lang ist oder der Server ihm die Rechte genommen hat: Sonst ließe sich dort etwas verstecken.
    fn deep(&self, path: &Path) -> io::Result<Dir> {
        let open = |dir: &Dir, p: &Path| dir.open_dir(p).and_then(|d| d.entries().map(|_| d)).or_else(|e| {
            // Ohne Code stammt der Fehler von cap-std, dann führt der Pfad hinaus
            if e.kind() != ErrorKind::PermissionDenied || e.raw_os_error().is_none() { return Err(e); }
            let parent = dir.open_dir(p.parent().filter(|x| !x.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
            unlock(&parent, p.file_name().unwrap_or_default())?;
            dir.open_dir(p)
        });
        if path.as_os_str().len() <= MAX_PATH { return open(&self.0, path); }
        // Sehr tief verschachtelt: Hier soll auch das Zählen ein Ende haben
        if path.as_os_str().len() > 16 * MAX_PATH { return Err(ErrorKind::InvalidFilename.into()); }
        let (mut dir, mut part) = (self.0.try_clone()?, PathBuf::new());
        for name in path {
            if part.as_os_str().len() + name.len() >= MAX_PATH { dir = open(&dir, &part)?; part.clear(); }
            part.push(name);
        }
        open(&dir, &part)
    }

    /// Warten, bis alles auf der Platte ist. Einmal nach vielen `NewFile::commit_later`.
    pub fn sync(&self) -> Result<()> {
        // cap-std hält Ordner nur mit O_PATH offen, das reicht syncfs nicht
        rustix::fs::syncfs(self.0.open(".").map_err(explain)?).map_err(|e| explain(e.into()))
    }

    /// Größe der Platte, auf der der Ordner liegt.
    pub fn capacity(&self) -> Result<u64> {
        let disk = rustix::fs::fstatvfs(self.0.open(".").map_err(explain)?).map_err(|e| explain(e.into()))?;
        Ok(disk.f_blocks.saturating_mul(disk.f_frsize))
    }

    /// Datei oder Ordner samt Inhalt löschen. Bei Symlinks verschwindet nur der Link.
    pub fn remove(&self, rel: &str) -> Result<()> {
        let (parent, name) = split(rel.as_ref())?;
        let dir = self.0.open_dir(parent).map_err(explain)?;
        if !dir.symlink_metadata(name).map_err(explain)?.is_dir() { return dir.remove_file(name).map_err(explain); }
        // Unterordner werden nach oben geholt statt rekursiv besucht. Sonst könnte ein Server mit sehr tief
        // verschachtelten Ordnern den Stapel oder die Dateideskriptoren des Panels erschöpfen.
        unlock(&dir, name).map_err(explain)?;
        let top = dir.open_dir(name).map_err(explain)?;
        let mut open = Vec::new();
        empty(&top, &top, &mut open).map_err(explain)?;
        while let Some(sub) = open.pop() {
            empty(&top.open_dir(&sub).map_err(explain)?, &top, &mut open).map_err(explain)?;
            top.remove_dir(&sub).map_err(explain)?;
        }
        dir.remove_dir(name).map_err(explain)
    }
}

/// Der Server kann seinen Ordnern alle Rechte nehmen (`chmod 0`) und ließe sich dann nicht mehr löschen.
fn unlock(dir: &Dir, name: &OsStr) -> io::Result<()> {
    if dir.symlink_metadata(name)?.mode() & 0o700 == 0o700 { return Ok(()); }
    dir.set_permissions(name, Permissions::from_mode(0o700))
}

/// Dateien in `dir` löschen, Unterordner nach `top` holen und in `open` vormerken.
fn empty(dir: &Dir, top: &Dir, open: &mut Vec<OsString>) -> io::Result<()> {
    let mut folders = Vec::new();
    for e in dir.entries()? {
        let e = e?;
        if e.file_type()?.is_dir() { folders.push(e.file_name()); } else { dir.remove_file(e.file_name())?; }
    }
    // Erst nach dem Lesen umbenennen: In `top` selbst kämen die neuen Namen sonst noch einmal an die Reihe
    for name in folders {
        let new = OsString::from(temp_name());
        unlock(dir, &name)?;
        dir.rename(&name, top, &new)?;
        open.push(new);
    }
    Ok(())
}

/// Datei im Aufbau. Ohne `commit` verschwindet sie wieder.
pub struct NewFile { dir: Dir, file: File, temp: String, name: OsString, done: bool }

impl NewFile {
    /// Zum Schreiben, z. B. für tokio.
    pub fn file(&self) -> Result<std::fs::File> { Ok(self.file.try_clone().map_err(explain)?.into_std()) }

    pub fn commit(self) -> Result<()> {
        self.file.sync_all().map_err(explain)?;
        self.commit_later()
    }

    /// Wie `commit`, aber ohne auf die Platte zu warten. Für viele Dateien, danach `ServerDir::sync`.
    pub fn commit_later(mut self) -> Result<()> {
        // Rechte der ersetzten Datei behalten, sonst verlieren Startskripte ihr Ausführungsrecht
        if let Ok(old) = self.dir.symlink_metadata(&self.name) && old.is_file() {
            self.file.set_permissions(Permissions::from_mode(old.mode() & 0o777)).map_err(explain)?;
        }
        self.dir.rename(&self.temp, &self.dir, &self.name).map_err(explain)?;
        self.done = true;
        // Wer den Ordner beobachtet, übersieht sonst das Umbenennen (Oxide bei Rust)
        self.file()?.set_modified(std::time::SystemTime::now())?;
        Ok(())
    }
}

impl Drop for NewFile {
    fn drop(&mut self) { if !self.done { let _ = self.dir.remove_file(&self.temp); } }
}

/// So viel bleibt auf der Platte mindestens frei, bei kleinen Platten 5 %. Ist sie ganz voll, kann das Panel nichts mehr
/// in seine Datenbank schreiben, und niemand kann sich noch anmelden.
const RESERVE: u64 = 1 << 30;

/// Was auf einer Platte frei ist und davon mindestens frei bleiben soll. Auch die Zahl der Dateien ist begrenzt; wo nicht
/// (btrfs), gilt sie als unendlich.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Free { pub bytes: u64, pub keep: u64, pub files: u64, pub keep_files: u64 }

impl Free {
    pub fn at(path: &Path) -> io::Result<Self> { Ok(Self::of(&rustix::fs::statvfs(path)?)) }
    fn of(d: &rustix::fs::StatVfs) -> Self {
        let endless = d.f_files == 0;
        Self {
            bytes: d.f_bavail.saturating_mul(d.f_frsize),
            keep: RESERVE.min((d.f_blocks / 20).saturating_mul(d.f_frsize)),
            files: if endless { u64::MAX } else { d.f_favail },
            keep_files: if endless { 0 } else { (d.f_files / 20).min(100_000) },
        }
    }
}

/// Schreibt in eine Datei, solange genug Platz frei bleibt.
pub struct Room { file: std::fs::File, unchecked: usize, left: u64 }

impl Room {
    pub fn new(file: std::fs::File) -> Self { Self::within(file, u64::MAX) }
    /// Höchstens `left` Bytes, so viel darf der Server noch belegen.
    pub fn within(file: std::fs::File, left: u64) -> Self { Self { file, unchecked: 0, left } }
    /// Vor dem Schreiben von `n` Bytes aufrufen, `write` macht das selbst.
    pub fn need(&mut self, n: usize) -> io::Result<()> {
        if self.unchecked < n {
            let free = Free::of(&rustix::fs::fstatvfs(&self.file)?);
            if free.bytes < free.keep.saturating_add(n as u64) || free.files < free.keep_files { return Err(ErrorKind::StorageFull.into()); }
            self.unchecked = n.max(16 << 20);
        }
        self.left = self.left.checked_sub(n as u64).ok_or(ErrorKind::QuotaExceeded)?;
        self.unchecked -= n;
        Ok(())
    }
}
impl Write for Room {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> { self.need(data.len())?; self.file.write(data) }
    fn flush(&mut self) -> io::Result<()> { self.file.flush() }
}

/// Leerer Ordner für Tests, wird am Ende gelöscht.
#[cfg(test)]
pub struct TestDir(pub std::path::PathBuf);
#[cfg(test)]
impl TestDir {
    pub fn new() -> Self {
        let p = std::env::temp_dir().join(format!("instanceforge-test-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(p.join("srv")).unwrap();
        Self(p)
    }
    /// Serverordner; daneben ist Platz für Dateien, die der Server nicht erreichen darf.
    pub fn root(&self) -> std::path::PathBuf { self.0.join("srv") }
    pub fn dir(&self) -> ServerDir { ServerDir::open(&self.root()).unwrap() }
}
#[cfg(test)]
impl Drop for TestDir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::{PermissionsExt as _, symlink}, sync::atomic::{AtomicBool, Ordering}};

    fn code<T>(r: Result<T>) -> u16 {
        match r { Ok(_) => 200, Err(Error::User(c, _)) => c.as_u16(), Err(Error::Internal(e)) => panic!("interner Fehler: {e}") }
    }

    /// Serverordner mit einem geheimen Nachbarordner.
    fn setup() -> (TestDir, ServerDir) {
        let t = TestDir::new();
        fs::create_dir(t.0.join("geheim")).unwrap();
        fs::write(t.0.join("geheim/key"), "geheim").unwrap();
        let d = t.dir();
        (t, d)
    }

    #[test]
    fn normal_use() {
        let (t, d) = setup();
        d.create_dir("a/b").unwrap();
        d.create_dir("a/b").unwrap();
        d.write("a/b/x.txt", b"eins").unwrap();
        d.write("a/b/x.txt", b"zwei").unwrap();
        assert_eq!(d.read("a/b/x.txt", 4).unwrap(), b"zwei");
        assert_eq!(code(d.read("a/b/x.txt", 3)), 400);
        assert_eq!(code(d.read("a", 9)), 400);
        assert_eq!(d.read_opt("fehlt", 9).unwrap(), None);
        assert_eq!(code(d.write("fehlt/x", b"")), 404);
        assert_eq!(code(d.write("a/b", b"")), 400);
        d.write("start.sh", b"").unwrap();
        fs::set_permissions(t.root().join("start.sh"), fs::Permissions::from_mode(0o750)).unwrap();
        d.write("start.sh", b"neu").unwrap();
        assert_eq!(fs::metadata(t.root().join("start.sh")).unwrap().permissions().mode() & 0o777, 0o750);
        drop(d.create("halb").unwrap());
        assert_eq!(d.list("").unwrap(), [Entry { name: "a".into(), dir: true }, Entry { name: "start.sh".into(), dir: false }]);
        d.remove("a").unwrap();
        assert!(!d.is_dir("a") && d.is_dir("") && d.is_file("start.sh"));
    }

    #[test]
    fn paths_outside() {
        let (t, d) = setup();
        let abs = t.0.join("geheim/key").to_str().unwrap().to_owned();
        for p in ["../geheim/key", "x/../../geheim/key", abs.as_str(), "/etc/passwd", "a\0b", ".."] {
            assert_ne!(code(d.read(p, 100)), 200, "{p}");
            assert_ne!(code(d.write(p, b"x")), 200, "{p}");
            assert_ne!(code(d.remove(p)), 200, "{p}");
            assert_ne!(code(d.list(p)), 200, "{p}");
        }
        assert_eq!(code(d.read("../geheim/key", 100)), 400);
        for p in ["../neu", t.0.join("neu").to_str().unwrap()] { assert_eq!(code(d.create_dir(p)), 400, "{p}"); }
        assert_eq!((code(d.remove("")), code(d.remove("."))), (400, 400));
        assert!(!t.0.join("neu").exists());
        assert_eq!(fs::read(t.0.join("geheim/key")).unwrap(), b"geheim");
    }

    #[test]
    fn symlinks_outside() {
        let (t, d) = setup();
        for (link, target) in [("abs", t.0.join("geheim")), ("rel", "../geheim".into()), ("kette", "rel".into())] {
            symlink(target, t.root().join(link)).unwrap();
            assert_eq!(code(d.list(link)), 400);
            assert_eq!(code(d.read(&format!("{link}/key"), 100)), 400);
            assert_eq!(code(d.write(&format!("{link}/key"), b"x")), 400);
            assert_eq!(code(d.create_dir(&format!("{link}/neu"))), 400);
            assert_eq!(code(d.remove(&format!("{link}/key"))), 400);
        }
        assert!(d.list("").unwrap().iter().all(|e| !e.dir));
        symlink("../geheim/key", t.root().join("datei")).unwrap();
        assert_eq!(code(d.read("datei", 100)), 400);
        assert!(!d.is_file("datei"));
        d.write("datei", b"neu").unwrap(); // ersetzt den Link
        assert_eq!(d.read("datei", 100).unwrap(), b"neu");
        // Löschen trifft nur die Links, auch in einem Unterordner
        d.create_dir("u/v").unwrap();
        symlink(t.0.join("geheim"), t.root().join("u/v/link")).unwrap();
        for p in ["abs", "rel", "kette", "u"] { d.remove(p).unwrap(); }
        assert_eq!(fs::read_dir(t.root()).unwrap().count(), 1);
        assert_eq!(fs::read(t.0.join("geheim/key")).unwrap(), b"geheim");
        assert_eq!(fs::read_dir(t.0.join("geheim")).unwrap().count(), 1);
    }

    #[test]
    fn symlinks_inside() {
        let (t, d) = setup();
        d.create_dir("welt/a").unwrap();
        d.write("welt/x", b"1").unwrap();
        symlink("../welt", t.root().join("welt/a/link")).unwrap();
        assert_eq!(code(d.list("welt/a/link")), 404); // zeigt auf welt/welt
        symlink("../../welt", t.root().join("welt/a/hoch")).unwrap();
        assert_eq!(d.read("welt/a/hoch/x", 9).unwrap(), b"1");
        assert!(d.list("welt/a").unwrap().contains(&Entry { name: "hoch".into(), dir: true }));
    }

    #[test]
    fn rename_and_walk() {
        let (t, d) = setup();
        d.create_dir("welt/a/leer").unwrap();
        d.write("welt/a/x", b"1").unwrap();
        d.link(Path::new("/etc"), Path::new("welt/raus")).unwrap();
        symlink("a", t.root().join("welt/rein")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(t.root().join("welt/fifo")).status().unwrap().success());
        assert_eq!((code(d.rename("welt", "../neu")), code(d.rename("../geheim", "x"))), (400, 400));
        d.rename("welt", "neu").unwrap();
        assert_eq!((d.exists("welt").unwrap(), d.exists("neu/raus").unwrap()), (false, true));
        let mut seen = Vec::new();
        d.walk("neu", &mut |p, n| {
            seen.push(p.display().to_string() + match n { Node::Dir => "/", Node::File(_) => "", Node::Link(_) => "@" });
            Ok(())
        }).unwrap();
        seen.sort();
        assert_eq!(seen, ["neu/", "neu/a/", "neu/a/leer/", "neu/a/x", "neu/raus@", "neu/rein@"]);
        d.walk("fehlt", &mut |_, _| panic!()).unwrap();
        d.sync().unwrap();
    }

    #[test]
    fn special_files() {
        let (t, d) = setup();
        let fifo = t.root().join("fifo");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let _sock = std::os::unix::net::UnixListener::bind(t.root().join("sock")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = [code(d.read("fifo", 9)), code(d.read("sock", 9)), code(d.write("fifo", b"x")), code(d.read("fifo", 9))];
            tx.send(r).unwrap();
        });
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).expect("Zugriff hängt"), [400, 400, 200, 200]);
    }

    /// Auf einer echten Platte (ext4) prüfen, im Arbeitsspeicher fällt der Fehler nicht auf.
    #[test]
    fn many_folders() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("target/viele-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let d = ServerDir::open(&root).unwrap();
        for i in 0..2000 { d.create_dir(format!("viele/Ordner mit langem Namen {i}/x")).unwrap(); }
        let result = d.remove("viele");
        let left = d.list("").unwrap().len();
        std::fs::remove_dir_all(&root).unwrap();
        result.unwrap();
        assert_eq!(left, 0);
    }

    /// Viele Ordner mit langen Pfaden dürfen nicht den Speicher füllen.
    #[test]
    fn walk_limits_memory() {
        let (_t, d) = setup();
        let deep = vec!["n".repeat(250); 15].join("/");
        d.create_dir(&deep).unwrap();
        let at = d.0.open_dir(&deep).unwrap();
        for i in 0..36_000 { at.create_dir(format!("{}{i:06}", "v".repeat(200))).unwrap(); }
        assert_eq!(code(d.walk(".", &mut |_, _| Ok(()))), 400);
    }

    #[test]
    fn locked_folders() {
        let (t, d) = setup();
        d.create_dir("a/b/c").unwrap();
        d.write("a/b/c/x", b"").unwrap();
        for (p, mode) in [("a/b/c", 0), ("a/b", 0o500), ("a", 0)] { fs::set_permissions(t.root().join(p), fs::Permissions::from_mode(mode)).unwrap(); }
        d.remove("a").unwrap();
        assert!(d.list("").unwrap().is_empty());
    }

    #[test]
    fn deep_folders() {
        let (_t, d) = setup();
        d.create_dir("tief").unwrap();
        let mut at = d.0.open_dir("tief").unwrap();
        for _ in 0..3000 {
            at.create_dir("d").unwrap();
            at.write("f", "x").unwrap();
            at = at.open_dir("d").unwrap();
        }
        d.remove("tief").unwrap();
        assert!(d.list("").unwrap().is_empty());
    }

    #[test]
    fn keeps_some_space_free() {
        let (t, _d) = setup();
        let mut room = Room::new(fs::File::create(t.0.join("x")).unwrap());
        room.write_all(b"passt").unwrap();
        assert_eq!(room.need(usize::MAX).unwrap_err().kind(), ErrorKind::StorageFull);
        assert_eq!(fs::read(t.0.join("x")).unwrap(), b"passt");
    }

    #[test]
    fn counts_what_is_really_used() {
        let (t, d) = setup();
        let empty = d.size();
        assert_eq!(empty, Size::default());
        d.create_dir("a/b").unwrap();
        d.write("a/b/x", &[1; 100_000]).unwrap();
        let one = d.size();
        assert!(one.files == 3 && (100_000..200_000).contains(&one.bytes), "{one:?}");
        // Dünne Datei, zweiter Name, Link nach draußen und FIFO belegen (fast) nichts
        fs::File::create(t.root().join("dünn")).unwrap().set_len(1 << 40).unwrap();
        d.hard_link("a/b/x", "a/y").unwrap();
        fs::write(t.0.join("geheim/groß"), vec![1; 5_000_000]).unwrap();
        symlink("../geheim", t.root().join("raus")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(t.root().join("fifo")).status().unwrap().success());
        let more = d.size();
        assert!(more.files == 7 && more.bytes < one.bytes + 50_000, "{more:?}");
    }

    /// Weder gesperrte Rechte noch ein Pfad über 4096 Zeichen versteckt etwas.
    #[test]
    fn size_finds_hidden_folders() {
        let (t, d) = setup();
        d.create_dir("zu/innen").unwrap();
        d.write("zu/innen/x", &[1; 1_000_000]).unwrap();
        for p in ["zu/innen", "zu"] { fs::set_permissions(t.root().join(p), fs::Permissions::from_mode(0)).unwrap(); }
        assert!(d.size().bytes >= 1_000_000);
        let mut at = d.0.try_clone().unwrap();
        for _ in 0..40 { let n = "n".repeat(200); at.create_dir(&n).unwrap(); at = at.open_dir(&n).unwrap(); }
        at.write("x", vec![1; 1_000_000]).unwrap();
        assert!(d.size().bytes >= 2_000_000);
    }

    #[test]
    fn room_of_one_server() {
        let (t, _d) = setup();
        let mut room = Room::within(fs::File::create(t.0.join("x")).unwrap(), 5);
        room.write_all(b"passt").unwrap();
        assert_eq!(explain(room.write_all(b"!").unwrap_err()).to_string(), "Dafür reicht der Speicherplatz dieses Servers nicht");
    }

    /// Ein zweiter Faden tauscht ständig Ordner gegen Symlink nach draußen.
    #[test]
    fn swapped_while_in_use() {
        let (t, d) = setup();
        let (root, stop) = (t.root(), AtomicBool::new(false));
        fs::create_dir(root.join("ordner")).unwrap();
        fs::write(root.join("ordner/key"), "eigen").unwrap();
        symlink("../geheim", root.join("link")).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| while !stop.load(Ordering::Relaxed) {
                for (a, b) in [("ordner", "o"), ("link", "ordner"), ("ordner", "link"), ("o", "ordner")] { let _ = fs::rename(root.join(a), root.join(b)); }
            });
            let mut own = 0;
            for _ in 0..5000 {
                if let Ok(x) = d.read("ordner/key", 100) { assert_eq!(x, b"eigen"); own += 1; }
                let _ = d.write("ordner/key", b"eigen");
                let _ = d.write("ordner/neu", b"x");
                let _ = d.remove("ordner/neu");
            }
            stop.store(true, Ordering::Relaxed);
            assert!(own > 0 && own < 5000, "{own}"); // beide Zustände kamen vor
        });
        assert_eq!(fs::read(t.0.join("geheim/key")).unwrap(), b"geheim");
        assert_eq!(fs::read_dir(t.0.join("geheim")).unwrap().count(), 1);
    }
}
