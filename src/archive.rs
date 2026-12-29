//! ZIP-Archive lesen und in einen Serverordner entpacken. Archive sind nicht vertrauenswürdig: Alle Namen werden
//! beim Öffnen geprüft, bevor etwas geschrieben wird, und die Größe zählt beim Entpacken, nicht nach den Kopfdaten.
//! Geschrieben wird nur über `ServerDir`.
//!
//! Die Funktionen blockieren und gehören in `spawn_blocking`.
use crate::{error::{Error, Result}, files::{Room, ServerDir, explain}};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};
use zip::ZipArchive;

/// So viel darf das Inhaltsverzeichnis eines Archivs belegen. Es liegt beim Lesen ganz im Speicher.
const MAX_DIRECTORY: u64 = 32 << 20;

/// Grenzen für ein Archiv, `bytes` zählt über alle Aufrufe von `read` und `unpack` zusammen.
#[derive(Clone, Copy)]
pub struct Limits { pub entries: usize, pub bytes: u64 }
impl Default for Limits { fn default() -> Self { Self { entries: 100_000, bytes: 32 << 30 } } }

pub struct Archive {
    zip: ZipArchive<BufReader<Metered>>,
    /// Geprüfter Name und Nummer jeder Datei, in der Reihenfolge des Archivs.
    files: Vec<(String, usize)>,
    left: u64,
}

impl Archive {
    /// `file` muss lesbar sein. Ein Archiv mit nur einem unzulässigen Eintrag wird ganz abgelehnt.
    pub fn open(file: File, limits: Limits) -> Result<Self> {
        let budget = Arc::new(AtomicU64::new(MAX_DIRECTORY));
        let zip = ZipArchive::new(BufReader::new(Metered { file, budget: budget.clone() })).map_err(broken)?;
        budget.store(u64::MAX, Ordering::Relaxed); // gilt nur für das Inhaltsverzeichnis
        if zip.len() > limits.entries { return Err(Error::bad("Das Archiv hat zu viele Einträge")); }
        let mut files = Vec::new();
        for i in 0..zip.len() {
            let entry = zip.by_index_data(i).map_err(broken)?;
            let raw = entry.name().map_err(broken)?;
            let name = clean(&raw).ok_or_else(|| Error::bad(format!("Ungültiger Pfad im Archiv: {}", raw.escape_debug())))?;
            match entry.unix_mode().unwrap_or(0) & libc::S_IFMT {
                0 | libc::S_IFREG | libc::S_IFDIR => {}
                _ => return Err(Error::bad(format!("Das Archiv enthält einen Symlink oder eine Gerätedatei: {name}"))),
            }
            if !raw.ends_with(['/', '\\']) { files.push((name, i)); }
        }
        Ok(Self { zip, files, left: limits.bytes })
    }

    /// Namen aller Dateien, z. B. `overrides/config/a.toml`. Ordner haben keinen eigenen Eintrag.
    pub fn names(&self) -> impl Iterator<Item = &str> { self.files.iter().map(|f| f.0.as_str()) }

    /// Kleine Datei lesen, z. B. das Verzeichnis eines Modpacks. `None`, wenn sie fehlt.
    pub fn read(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>> {
        let Some(&(_, i)) = self.files.iter().rfind(|f| f.0 == name) else { return Ok(None) };
        let (mut data, mut left) = (Vec::new(), max.min(self.left));
        copy(&mut self.zip.by_index(i).map_err(broken)?, &mut data, &mut left)?;
        self.left -= data.len() as u64;
        Ok(Some(data))
    }

    /// Dateien entpacken. `pick` bekommt den Namen im Archiv und nennt den Pfad in `dir`, `None` lässt die Datei weg:
    /// `|n| n.strip_prefix("overrides/").map(Into::into)` entpackt den Inhalt eines Unterordners.
    /// Bestehende Dateien werden ersetzt. Bei einem Fehler bleibt liegen, was schon entpackt ist. Rückgabe: Zahl der Dateien.
    pub fn unpack(&mut self, dir: &ServerDir, pick: impl Fn(&str) -> Option<String>) -> Result<usize> {
        let picked: Vec<_> = self.files.iter().filter_map(|(name, i)| Some((pick(name)?, *i))).collect();
        // Ehrliche Archive, die nicht passen, gleich ablehnen. Verlass ist darauf nicht, deshalb zählt `copy` mit
        let mut size = 0u64;
        for (_, i) in &picked { size = size.saturating_add(self.zip.by_index_data(*i).map_err(broken)?.size()); }
        if size > self.left { return Err(too_big()); }
        let mut last = String::new();
        for (path, i) in &picked {
            if let Some((parent, _)) = path.rsplit_once('/') && parent != last {
                dir.create_dir(parent)?;
                last = parent.into();
            }
            let new = dir.create(path)?;
            copy(&mut self.zip.by_index(*i).map_err(broken)?, &mut Room::new(new.file()?), &mut self.left)?;
            new.commit_later()?;
        }
        dir.sync()?;
        Ok(picked.len())
    }
}

/// Name mit `/` als Trenner und ohne leere Teile. `None`, wenn er hinausführen könnte. Alte Windows-Programme
/// trennen mit `\`, das gilt deshalb überall als Trenner und wird genauso geprüft.
fn clean(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    let drive = name.as_bytes().get(1) == Some(&b':') && name.as_bytes()[0].is_ascii_alphabetic();
    if name.starts_with('/') || drive || name.chars().any(char::is_control) { return None; }
    let parts: Vec<_> = name.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.contains(&"..") { return None; }
    Some(parts.join("/"))
}

/// Alles aus einem Archiv nach `to` kopieren, höchstens `left` Bytes.
pub fn copy(from: &mut dyn Read, to: &mut dyn Write, left: &mut u64) -> Result<()> {
    let mut buf = vec![0; 128 << 10];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(broken(e)),
        };
        *left = left.checked_sub(n as u64).ok_or_else(too_big)?;
        to.write_all(&buf[..n]).map_err(explain)?;
    }
}

fn too_big() -> Error { Error::bad("Das Archiv ist entpackt zu groß") }
fn broken(e: impl std::fmt::Display) -> Error {
    tracing::debug!("Archiv: {e}");
    Error::bad("Das Archiv ist beschädigt, verschlüsselt oder hat ein unbekanntes Format")
}

/// Datei, aus der nur `budget` Bytes gelesen werden können.
struct Metered { file: File, budget: Arc<AtomicU64> }
impl Read for Metered {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        let left = self.budget.load(Ordering::Relaxed);
        self.budget.store(left.checked_sub(n as u64).ok_or_else(|| io::Error::other("Inhaltsverzeichnis zu groß"))?, Ordering::Relaxed);
        Ok(n)
    }
}
impl Seek for Metered { fn seek(&mut self, to: SeekFrom) -> io::Result<u64> { self.file.seek(to) } }

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::files::TestDir;
    use std::io::Cursor;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    /// ZIP aus Namen und Inhalten.
    pub fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            z.start_file(*name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap().into_inner()
    }
    fn file(t: &TestDir, data: &[u8]) -> File {
        std::fs::write(t.0.join("a.zip"), data).unwrap();
        File::open(t.0.join("a.zip")).unwrap()
    }
    fn open(t: &TestDir, data: &[u8]) -> Result<Archive> { Archive::open(file(t, data), Limits::default()) }
    fn all(n: &str) -> Option<String> { Some(n.into()) }
    fn message<T>(r: Result<T>) -> String {
        match r { Err(Error::User(_, m)) => m, Err(Error::Internal(e)) => panic!("interner Fehler: {e}"), Ok(_) => panic!("kein Fehler") }
    }

    #[test]
    fn picks_and_replaces() {
        let t = TestDir::new();
        let d = t.dir();
        d.write("alt.txt", b"alt").unwrap();
        let mut a = open(&t, &zip(&[("index.json", b"{}"), ("overrides/config/a", b"1"), ("overrides\\config\\b", b"2"), ("./server//config/a", b"3"), ("overrides/alt.txt", b"neu"), ("leer/", b"")])).unwrap();
        assert_eq!(a.names().collect::<Vec<_>>(), ["index.json", "overrides/config/a", "overrides/config/b", "server/config/a", "overrides/alt.txt"]);
        assert_eq!(a.read("index.json", 2).unwrap().unwrap(), b"{}");
        assert_eq!(message(a.read("index.json", 1)), "Das Archiv ist entpackt zu groß");
        assert!(a.read("fehlt", 9).unwrap().is_none());
        for from in ["overrides/", "server/"] { a.unpack(&d, |n| n.strip_prefix(from).map(Into::into)).unwrap(); }
        assert_eq!((d.read("config/a", 9).unwrap(), d.read("config/b", 9).unwrap(), d.read("alt.txt", 9).unwrap()), (b"3".to_vec(), b"2".to_vec(), b"neu".to_vec()));
        assert_eq!(d.list("").unwrap().len(), 2);
    }

    #[test]
    fn paths_outside() {
        let t = TestDir::new();
        for name in ["../x", "a/../../x", "a/..", "..\\x", "a\\..\\..\\x", "/etc/x", "\\x", "\\\\srv\\x", "C:\\x", "c:x", "a\nb", ""] {
            assert!(message(open(&t, &zip(&[("gut", b"1"), (name, b"x")]))).starts_with("Ungültiger Pfad"), "{name:?}");
        }
        // Auch ein Ziel, das der Aufrufer falsch zusammensetzt, führt nicht hinaus
        assert_eq!(message(open(&t, &zip(&[("x", b"1")])).unwrap().unpack(&t.dir(), |n| Some(format!("../{n}")))), "Ungültiger Pfad");
        assert!(!t.0.join("x").exists() && t.dir().list("").unwrap().is_empty());
    }

    #[test]
    fn links_in_archive_and_on_disk() {
        let t = TestDir::new();
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        z.add_symlink("link", "/etc", SimpleFileOptions::default()).unwrap();
        assert!(message(open(&t, &z.finish().unwrap().into_inner())).contains("Symlink"));
        // Der Server hat vorher selbst Symlinks nach draußen gelegt
        std::fs::create_dir(t.0.join("geheim")).unwrap();
        std::os::unix::fs::symlink("../geheim", t.root().join("mods")).unwrap();
        std::os::unix::fs::symlink("../geheim/key", t.root().join("datei")).unwrap();
        message(open(&t, &zip(&[("mods/x", b"1")])).unwrap().unpack(&t.dir(), all));
        open(&t, &zip(&[("datei", b"1")])).unwrap().unpack(&t.dir(), all).unwrap();
        assert_eq!(std::fs::read_dir(t.0.join("geheim")).unwrap().count(), 0);
    }

    #[test]
    fn devices() {
        let t = TestDir::new();
        // Gerätedatei: Art steht in den oberen 16 Bit der externen Attribute im Inhaltsverzeichnis
        let mut data = zip(&[("sda", b"")]);
        let at = data.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        data[at + 5] = 3; // Unix
        data[at + 38..at + 42].copy_from_slice(&((libc::S_IFBLK | 0o666) << 16).to_le_bytes());
        assert!(message(open(&t, &data)).contains("Gerätedatei"));
    }

    #[test]
    fn limits() {
        let t = TestDir::new();
        let data = zip(&[("a", &[0; 60_000]), ("b", &[0; 60_000])]);
        let small = |entries, bytes| Archive::open(file(&t, &data), Limits { entries, bytes });
        assert_eq!(message(small(1, 1 << 20)), "Das Archiv hat zu viele Einträge");
        assert_eq!(message(small(2, 119_999).unwrap().unpack(&t.dir(), all)), "Das Archiv ist entpackt zu groß");
        assert!(t.dir().list("").unwrap().is_empty(), "vor dem Schreiben abgelehnt");
        assert_eq!(small(2, 120_000).unwrap().unpack(&t.dir(), all).unwrap(), 2);
        // Kopfdaten behaupten 1 Byte: trotzdem wird beim Lesen gezählt
        let mut lie = zip(&[("bombe", &vec![0; 50 << 20])]);
        for (magic, at) in [(b"PK\x01\x02", 24), (b"PK\x03\x04", 22)] {
            let i = lie.windows(4).position(|w| w == magic).unwrap();
            lie[i + at..i + at + 4].copy_from_slice(&1u32.to_le_bytes());
        }
        let r = Archive::open(file(&t, &lie), Limits { entries: 9, bytes: 1 << 20 }).unwrap().unpack(&t.dir(), all);
        message(r);
        assert!(!t.dir().is_file("bombe") && t.dir().list("").unwrap().len() == 2, "kein Rest");
    }

    #[test]
    fn huge_directory_is_not_loaded() {
        let t = TestDir::new();
        let one = zip(&[("x", b"")]);
        let (dir, end) = (one.windows(4).position(|w| w == b"PK\x01\x02").unwrap(), one.windows(4).position(|w| w == b"PK\x05\x06").unwrap());
        // Viele Einträge zu je 47 Bytes, dazu ZIP64-Kopfdaten
        let build = |n: u64| {
            let mut data = one[..dir].to_vec();
            for _ in 0..n { data.extend(&one[dir..end]); }
            let (size, at) = (data.len() as u64 - dir as u64, data.len() as u64);
            data.extend(b"PK\x06\x06");
            for (v, len) in [(44, 8), (45, 2), (45, 2), (0, 4), (0, 4), (n, 8), (n, 8), (size, 8), (dir as u64, 8)] { data.extend(&v.to_le_bytes()[..len]); }
            data.extend(b"PK\x06\x07\0\0\0\0");
            data.extend(at.to_le_bytes());
            data.extend(1u32.to_le_bytes());
            data.extend(b"PK\x05\x06\0\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\0\0");
            data
        };
        assert_eq!(open(&t, &build(100_000)).unwrap().names().count(), 1, "gleiche Namen zählen einmal");
        message(open(&t, &build(1_000_000)));
    }

    #[test]
    fn broken_archives() {
        let t = TestDir::new();
        for data in [&b""[..], b"kein zip", b"PK\x05\x06"] { message(open(&t, data)); }
        let mut data = zip(&[("a", &(0..=255).cycle().take(9999).collect::<Vec<u8>>())]);
        data[60] ^= 0xff;
        message(open(&t, &data).unwrap().unpack(&t.dir(), all));
        assert!(t.dir().list("").unwrap().is_empty());
    }
}
