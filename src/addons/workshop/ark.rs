//! Mods für ARK: Survival Evolved. Der Server will sie ausgepackt unter `Content/Mods/<Nummer>`, daneben eine Datei
//! `<Nummer>.mod` mit den Angaben dazu. Im Workshop liegen sie gepackt und doppelt, einmal für Linux und einmal für
//! Windows. Das Panel packt eine Fassung aus und löscht danach, was Steam geladen hat.
use super::{Entry, Set, folder, gone, valid};
use crate::{
    error::{Error, Result},
    files::{Node, ServerDir},
    games,
    model::ServerSpec,
    servers,
    state::AppState,
};
use flate2::read::ZlibDecoder;
use serde_json::{Map, Value};
use std::{io::{Read, Write}, path::Path};

const APP: u32 = 346_110;
const MODS: &str = "ShooterGame/Content/Mods";
/// Kennung am Anfang jeder gepackten Datei.
const PACKED: u64 = 2_653_586_369;
/// So viel darf ein Eintrag ausgepackt belegen, und so viele Dateien darf er haben.
const MAX_SIZE: u64 = 64 << 30;
const MAX_FILES: usize = 200_000;
/// ARK packt in Stücken von 128 KiB.
const MAX_PIECE: u64 = 16 << 20;
const MAX_PIECES: usize = 1 << 20;

fn broken() -> Error { Error::bad("Die geladenen Dateien sind beschädigt") }

/// Nach dem Laden, `live.files` ist gesperrt: die Dateien an ihren Platz bringen. Rückgabe: Nummern, bei denen das nicht ging.
pub fn place(dir: &ServerDir, all: &mut [Entry]) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    for e in all.iter_mut().filter(|e| e.loaded != 0 && valid(&e.id)) {
        let from = folder(APP, &e.id);
        if !dir.is_dir(&from) { continue; }
        let result = unpack(dir, &from, &e.id);
        // Auch nach einem Fehler: Der nächste Versuch lädt neu, und nichts liegt doppelt
        gone(dir.remove(&from))?;
        match result {
            Ok(start) => (e.start, e.note) = (start, String::new()),
            Err(Error::User(_, text)) => { gone(dir.remove(&format!("{MODS}/{}.neu", e.id)))?; e.note = text; failed.push(e.id.clone()); }
            Err(e) => return Err(e),
        }
    }
    // Auch die Buchführung von Steam: Es bedient sich sonst beim nächsten Laden an den Dateien, die hier eben
    // verschwunden sind, und bricht jedes Mal mit „Failure“ ab
    gone(dir.remove("steamapps/workshop"))?;
    Ok(failed)
}
/// Was jemand im Dateimanager gelöscht hat, gilt als nicht geladen. Der Server startet dann ohne ein Wort ohne die Mod.
pub fn check(dir: &ServerDir, all: &mut [Entry]) {
    for e in all { if !there(dir, &e.id) { e.loaded = 0; } }
}
fn there(dir: &ServerDir, id: &str) -> bool { dir.is_file(&format!("{MODS}/{id}.mod")) && dir.is_dir(&format!("{MODS}/{id}")) }

/// Dateien außerhalb des Workshop-Ordners löschen.
pub fn remove(dir: &ServerDir, e: &Entry) -> Result<()> {
    for path in [format!("{}.mod", e.id), e.id.clone(), format!("{}.neu", e.id)] { gone(dir.remove(&format!("{MODS}/{path}")))?; }
    Ok(())
}

/// Danach, ohne Sperre: In die Config eintragen, was in `all` geladen ist. Was schon dasteht, behält seinen Platz.
pub async fn enroll(state: &AppState, spec: &ServerSpec, set: Set, all: &[Entry]) -> Result<()> {
    let mut items = set.items;
    // Karten und Umbauten des ganzen Spiels gehören nicht in diese Liste, sondern in den Startbefehl
    for e in all.iter().filter(|e| e.loaded != 0 && e.start.is_empty()) { if !items.contains(&e.id) { items.push(e.id.clone()); } }
    let mut values = Map::from_iter([("ActiveMods".to_owned(), Value::from(items.join(",")))]);
    // Eine entfernte Karte aus dem Startbefehl nehmen, ohne ihre Dateien startet der Server nicht mehr
    let (dir, game) = (servers::dir(state, &spec.name)?, games::of(spec));
    let config = game.map(|g| games::config(&dir, &servers::store(state, &spec.name), spec, g)).transpose()?.unwrap_or_default();
    let map = config.iter().find(|s| s.key == "map").and_then(|s| s.value.as_deref()).and_then(|m| m.strip_prefix("/Game/Mods/")?.split('/').next());
    if let Some(id) = map && valid(id) && !all.iter().any(|e| e.id == id) && !there(&dir, id) { values.insert("map".into(), "TheIsland".into()); }
    games::api::write(state, &spec.name, &values, true).await.map(drop)
}

/// Eine Fassung auspacken und gegen die alte tauschen. Rückgabe: was dafür im Startbefehl stehen muss.
fn unpack(dir: &ServerDir, from: &str, id: &str) -> Result<String> {
    // Auch der Server unter Linux nimmt die Fassung für Windows, wenn er selbst lädt; viele Einträge haben nur die.
    // Ganz alte liegen offen da
    let source = ["WindowsNoEditor", "LinuxNoEditor"].iter().map(|p| format!("{from}/{p}")).find(|p| dir.is_dir(p)).unwrap_or_else(|| from.to_owned());
    let read = |name: &str| dir.read_opt(&format!("{source}/{name}"), 1 << 20).and_then(|d| d.map_or_else(|| dir.read_opt(&format!("{from}/{name}"), 1 << 20), |d| Ok(Some(d))));
    let info = read("mod.info")?.ok_or_else(broken)?;
    let (head, start) = describe(id, &info, read("modmeta.info")?.as_deref()).ok_or_else(broken)?;

    let (to, new) = (format!("{MODS}/{id}"), format!("{MODS}/{id}.neu"));
    gone(dir.remove(&new))?;
    dir.create_dir(&new)?;
    let (mut left, mut files) = (MAX_SIZE, 0);
    dir.walk(&source, &mut |path, node| {
        let rel = path.strip_prefix(&source).map_err(Error::internal)?;
        let to = Path::new(&new).join(rel);
        files += 1;
        if files > MAX_FILES { return Err(Error::bad(format!("Der Eintrag hat mehr als {MAX_FILES} Dateien"))); }
        match node {
            Node::Dir if rel.as_os_str().is_empty() => Ok(()),
            Node::Dir => dir.create_dir(to),
            Node::Link(_) => Err(broken()),
            Node::File(_) if rel.extension().is_some_and(|e| e == "uncompressed_size") => Ok(()),
            Node::File(f) => {
                let packed = rel.extension().is_some_and(|e| e == "z");
                let file = dir.create(if packed { to.with_extension("") } else { to })?;
                let mut out = file.file()?;
                if packed { inflate(std::io::BufReader::new(f), &mut out, &mut left)?; } else {
                    let size = std::io::copy(&mut f.take(left + 1), &mut out).map_err(crate::files::explain)?;
                    left = left.checked_sub(size).ok_or_else(too_big)?;
                }
                file.commit_later()
            }
        }
    })?;
    dir.sync()?;
    remove_old(dir, id)?;
    dir.rename(&new, &to)?;
    // Die Datei kommt zuletzt: Mit ihr gilt die Mod als vollständig
    dir.write(format!("{MODS}/{id}.mod"), &head)?;
    Ok(start)
}
fn remove_old(dir: &ServerDir, id: &str) -> Result<()> {
    gone(dir.remove(&format!("{MODS}/{id}.mod")))?;
    gone(dir.remove(&format!("{MODS}/{id}")))
}
fn too_big() -> Error { Error::bad(format!("Der Eintrag ist größer als {} GB", MAX_SIZE >> 30)) }

/// Aufbau: Kennung, Größe der Stücke, dann gepackte und echte Größe, erst für alles zusammen und danach für jedes Stück.
fn inflate(mut from: impl Read, to: &mut std::fs::File, left: &mut u64) -> Result<()> {
    let number = |from: &mut dyn Read| -> Result<u64> {
        let mut b = [0; 8];
        from.read_exact(&mut b).map_err(|_| broken())?;
        Ok(u64::from_le_bytes(b))
    };
    let (kind, _, _, size) = (number(&mut from)?, number(&mut from)?, number(&mut from)?, number(&mut from)?);
    if kind != PACKED { return Err(broken()); }
    *left = left.checked_sub(size).ok_or_else(too_big)?;
    let (mut pieces, mut sum) = (Vec::new(), 0);
    while sum < size {
        let (packed, full) = (number(&mut from)?, number(&mut from)?);
        if packed > MAX_PIECE || !(1..=MAX_PIECE).contains(&full) || pieces.len() == MAX_PIECES { return Err(broken()); }
        sum += full;
        pieces.push((packed, full));
    }
    if sum != size { return Err(broken()); }
    let mut data = Vec::new();
    for (packed, full) in pieces {
        data.clear();
        let mut piece = (&mut from).take(packed);
        ZlibDecoder::new(&mut piece).take(full + 1).read_to_end(&mut data).map_err(|_| broken())?;
        std::io::copy(&mut piece, &mut std::io::sink()).map_err(|_| broken())?;
        if data.len() as u64 != full { return Err(broken()); }
        to.write_all(&data).map_err(crate::files::explain)?;
    }
    Ok(())
}

/// Inhalt der Datei `<Nummer>.mod` und das, was im Startbefehl stehen muss (leer bei gewöhnlichen Mods).
fn describe(id: &str, info: &[u8], meta: Option<&[u8]>) -> Option<(Vec<u8>, String)> {
    // Der Name bleibt leer, so schreibt es auch der Server
    let mut out = [&id.parse::<u64>().ok()?.to_le_bytes()[..], &[0; 4]].concat();
    let mut rest = info;
    text(&mut rest)?;
    let path = format!("../../../ShooterGame/Content/Mods/{id}\0");
    out.extend(u32::try_from(path.len()).ok()?.to_le_bytes());
    out.extend(path.as_bytes());
    let count = number(&mut rest)?;
    out.extend(count.to_le_bytes());
    let mut map = None;
    for _ in 0..count {
        let (raw, name) = text(&mut rest)?;
        out.extend(raw);
        map.get_or_insert(name);
    }
    // Ohne eigene Angaben ist es eine gewöhnliche Mod
    let meta = meta.unwrap_or(b"\x01\0\0\0\x08\0\0\0ModType\0\x02\0\0\x001\0");
    let (mut rest, mut kind) = (meta, 1u8);
    for _ in 0..number(&mut rest)? {
        let (key, value) = (text(&mut rest)?.1, text(&mut rest)?.1);
        if key == "ModType" { kind = value.parse().ok()?; }
    }
    out.extend([0x33, 0xFF, 0x22, 0xFF, 2, 0, 0, 0, kind]);
    out.extend(meta);
    let sound = |m: &String| !m.is_empty() && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    Some((out, match kind {
        2 => map.filter(sound).map(|m| format!("/Game/Mods/{id}/{m}")).unwrap_or_default(),
        3 => format!("-TotalConversionMod={id}"),
        _ => String::new(),
    }))
}
fn number(data: &mut &[u8]) -> Option<u32> {
    let (n, rest) = data.split_first_chunk()?;
    *data = rest;
    Some(u32::from_le_bytes(*n))
}
/// Text der Unreal Engine: Länge mit Nullzeichen, dann die Zeichen, bei negativer Länge je zwei Bytes. Roh und lesbar.
fn text<'a>(data: &mut &'a [u8]) -> Option<(&'a [u8], String)> {
    let all = *data;
    let len = number(data)?.cast_signed();
    let size = len.unsigned_abs() as usize * if len < 0 { 2 } else { 1 };
    let chars = data.get(..size)?;
    *data = &data[size..];
    let name = if len < 0 { String::from_utf16_lossy(&chars.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()) } else { String::from_utf8_lossy(chars).into_owned() };
    Some((&all[..4 + size], name.trim_end_matches('\0').to_owned()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};

    pub fn content() -> Vec<u8> { (0..300_000u32).map(|i| (i / 7) as u8).collect() }
    fn packed(data: &[u8]) -> Vec<u8> {
        const PIECE: usize = 128 << 10;
        let pieces: Vec<(Vec<u8>, usize)> = data.chunks(PIECE).map(|c| {
            let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
            z.write_all(c).unwrap();
            (z.finish().unwrap(), c.len())
        }).collect();
        let head = [PACKED, PIECE as u64, pieces.iter().map(|p| p.0.len() as u64).sum(), data.len() as u64];
        let index = pieces.iter().flat_map(|p| [p.0.len() as u64, p.1 as u64]);
        head.into_iter().chain(index).flat_map(u64::to_le_bytes).chain(pieces.iter().flat_map(|p| p.0.clone())).collect()
    }
    fn unreal(texts: &[&str]) -> Vec<u8> { texts.iter().flat_map(|t| [&(t.len() as u32 + 1).to_le_bytes()[..], t.as_bytes(), b"\0"].concat()).collect() }

    /// Eintrag wie von Steam: 3 ist eine Karte, 4 beschädigt, 5 gibt es nur für Linux.
    pub fn pack(at: &Path, id: &str) {
        for system in ["WindowsNoEditor", "LinuxNoEditor"].iter().skip(usize::from(id == "5")) {
            let to = at.join(system).join("Ordner");
            std::fs::create_dir_all(&to).unwrap();
            let mut data = packed(&content());
            if id == "4" { let end = data.len() - 9; data[end] ^= 1; }
            std::fs::write(to.join("Datei.uasset.z"), data).unwrap();
            std::fs::write(to.join("Datei.uasset.z.uncompressed_size"), "300000").unwrap();
        }
        std::fs::write(at.join("mod.info"), [unreal(&["Name"]), 1u32.to_le_bytes().to_vec(), unreal(&["Insel_P"]), vec![0; 9]].concat()).unwrap();
        std::fs::write(at.join("modmeta.info"), [1u32.to_le_bytes().to_vec(), unreal(&["ModType", if id == "3" { "2" } else { "1" }])].concat()).unwrap();
    }

    #[test]
    fn packed_files() {
        let t = crate::files::TestDir::new();
        let run = |data: &[u8], mut left: u64| {
            let path = t.0.join("aus");
            inflate(data, &mut std::fs::File::create(&path).unwrap(), &mut left).map(|()| std::fs::read(path).unwrap()).map_err(|_| ())
        };
        let good = packed(&content());
        assert_eq!(run(&good, 300_000), Ok(content()));
        assert_eq!(run(&packed(b""), 0), Ok(Vec::new()));
        assert!(run(&good, 299_999).is_err(), "zu groß");
        for (at, value) in [(0, 1u64), (24, 299_999), (24, u64::MAX), (32, u64::MAX), (40, 0), (40, 5)] {
            let mut bad = good.clone();
            bad[at..at + 8].copy_from_slice(&value.to_le_bytes());
            assert!(run(&bad, u64::MAX).is_err(), "{at} {value}");
        }
        for len in [0, 7, 31, 40, 100, good.len() - 1] { assert!(run(&good[..len], u64::MAX).is_err(), "{len}"); }
    }

    #[test]
    fn descriptions() {
        let info = |map: &str| [unreal(&["Name"]), 1u32.to_le_bytes().to_vec(), unreal(&[map])].concat();
        let meta = |kind: &str| [1u32.to_le_bytes().to_vec(), unreal(&["ModType", kind])].concat();
        let (data, start) = describe("7", &info("Karte"), None).unwrap();
        assert_eq!(start, "");
        assert_eq!(data, [&7u64.to_le_bytes()[..], &[0; 4], &unreal(&["../../../ShooterGame/Content/Mods/7"]), &1u32.to_le_bytes(), &unreal(&["Karte"]), &[0x33, 0xFF, 0x22, 0xFF, 2, 0, 0, 0, 1], &meta("1")].concat());
        for (kind, map, want) in [("1", "Karte", ""), ("2", "Karte", "/Game/Mods/7/Karte"), ("2", "a b;rm", ""), ("3", "Karte", "-TotalConversionMod=7"), ("4", "/Game/Maps/X", "")] {
            assert_eq!(describe("7", &info(map), Some(&meta(kind))).unwrap().1, want, "{kind} {map}");
        }
        let full = info("Karte");
        for len in 0..full.len() { assert!(describe("7", &full[..len], None).is_none(), "{len}"); }
        assert!(describe("7", &full, Some(b"\xff\xff\xff\xff")).is_none());
        assert_eq!(text(&mut &b"\xfd\xff\xff\xff\xe4\0b\0\0\0"[..]).unwrap().1, "äb");
    }
}
