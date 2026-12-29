//! Kurzer Text für die Oberfläche: was installiert ist bzw. gerade läuft.
use super::label;
use crate::{files::ServerDir, model::{Kind, ServerSpec}};
use serde_json::Value;
use std::{collections::HashMap, io::{self, Read, Seek, SeekFrom}, sync::Mutex, time::SystemTime};

/// Version aus einer Konsolenzeile. Nur die erste Meldung nach dem Start zählt, spätere können aus dem Chat stammen.
pub fn live_version(line: &str) -> Option<&str> {
    line.split_once("Starting minecraft server version ")?.1.split_whitespace().next()
}

/// `live` ist die vom laufenden Server gemeldete Version, siehe `live_version`.
pub fn version_text(dir: &ServerDir, spec: &ServerSpec, live: Option<&str>) -> String {
    if spec.kind == Kind::Manual {
        let v = live.map(str::to_owned).or_else(|| cached_jar_version(dir, &spec.name));
        return v.map_or("Version noch unbekannt".into(), |v| format!("Minecraft {v}"));
    }
    if spec.kind == Kind::Pumpkin {
        return format!("Pumpkin {}{}", spec.version, spec.installed.as_ref().map_or(String::new(), |v| format!(" · Minecraft {v}")));
    }
    let extra = spec.installed.as_ref().map(|x| format!(" · {} {x}", if spec.kind == Kind::Paper { "Build" } else { "Loader" }));
    format!("{} {}{}", label(spec.kind), live.unwrap_or(&spec.version), extra.unwrap_or_default())
}

type Stamp = (SystemTime, u64);
/// Der Text wird laufend abgefragt, die server.jar deshalb nur nach Änderungen gelesen.
fn cached_jar_version(dir: &ServerDir, name: &str) -> Option<String> {
    static JARS: Mutex<Option<HashMap<String, (Stamp, Option<String>)>>> = Mutex::new(None);
    let meta = dir.open_file("server.jar").ok()?.metadata().ok()?;
    let stamp = (meta.modified().ok()?, meta.len());
    let lock = || JARS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, v)) = lock().as_ref().and_then(|j| j.get(name)) && *s == stamp { return v.clone(); }
    let v = jar_version(dir);
    lock().get_or_insert_default().insert(name.into(), (stamp, v.clone()));
    v
}

/// Minecraft-Version aus der `version.json` in der server.jar.
pub(super) fn jar_version(dir: &ServerDir) -> Option<String> {
    let data = zip_entry(&mut dir.open_file("server.jar").ok()?, b"version.json", 65536).ok()??;
    let id = serde_json::from_slice::<Value>(&data).ok()?["id"].as_str()?.to_owned();
    (id.len() <= 60 && !id.chars().any(char::is_control)).then_some(id)
}

/// Eine kleine Datei aus einem ZIP lesen. Von Hand, weil die Datei vom Spielserver stammen kann: Der Speicher
/// bleibt begrenzt, egal wie viele Einträge das Archiv behauptet.
fn zip_entry(f: &mut (impl Read + Seek), name: &[u8], max: u64) -> io::Result<Option<Vec<u8>>> {
    const MAX_DIRECTORY: u32 = 16 << 20;
    let u16_at = |b: &[u8], i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as usize);
    let u32_at = |b: &[u8], i: usize| b.get(i..i + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(len.saturating_sub(65557)))?;
    let mut tail = Vec::new();
    f.take(65557).read_to_end(&mut tail)?;
    let Some(end) = tail.windows(4).rposition(|w| w == b"PK\x05\x06") else { return Ok(None) };
    let (Some(size), Some(start)) = (u32_at(&tail, end + 12), u32_at(&tail, end + 16)) else { return Ok(None) };
    if size > MAX_DIRECTORY { return Ok(None); }
    f.seek(SeekFrom::Start(start.into()))?;
    let mut list = Vec::new();
    f.take(size.into()).read_to_end(&mut list)?;
    let mut at = 0;
    while list.get(at..at + 4) == Some(b"PK\x01\x02") {
        let (Some(method), Some(packed), Some(n), Some(extra), Some(comment), Some(offset)) =
            (u16_at(&list, at + 10), u32_at(&list, at + 20), u16_at(&list, at + 28), u16_at(&list, at + 30), u16_at(&list, at + 32), u32_at(&list, at + 42)) else { break };
        if list.get(at + 46..at + 46 + n) != Some(name) { at += 46 + n + extra + comment; continue; }
        let mut head = [0; 30];
        f.seek(SeekFrom::Start(offset.into()))?;
        f.read_exact(&mut head)?;
        let skip = u16::from_le_bytes([head[26], head[27]]) as i64 + u16::from_le_bytes([head[28], head[29]]) as i64;
        f.seek(SeekFrom::Current(skip))?;
        let (raw, mut out) = (f.take(packed.into()), Vec::new());
        match method {
            0 => raw.take(max).read_to_end(&mut out)?,
            8 => flate2::read::DeflateDecoder::new(raw).take(max).read_to_end(&mut out)?,
            _ => return Ok(None),
        };
        return Ok(Some(out));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{super::install::spec, *};
    use crate::files::TestDir;
    use std::io::Write;

    /// ZIP mit je einem Eintrag davor und danach; Prüfsummen fehlen, gelesen werden sie nicht.
    fn zip(json: &[u8], deflate: bool) -> Vec<u8> {
        let packed = if deflate {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(json).unwrap();
            e.finish().unwrap()
        } else { json.to_vec() };
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for (name, data, method) in [("META-INF/a", &b"x"[..], 0u8), ("version.json", &packed, if deflate { 8 } else { 0 }), ("z", b"y", 0)] {
            let (offset, size, n) = ((out.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes(), [name.len() as u8, 0]);
            out.extend([&b"PK\x03\x04"[..], &[0; 4], &[method, 0], &[0; 8], &size, &[0; 4], &n, &[0; 2], name.as_bytes(), data].concat());
            list.extend([&b"PK\x01\x02"[..], &[0; 6], &[method, 0], &[0; 8], &size, &[0; 4], &n, &[0; 12], &offset, name.as_bytes()].concat());
        }
        let start = (out.len() as u32).to_le_bytes();
        out.extend(&list);
        out.extend([&b"PK\x05\x06"[..], &[0; 8], &(list.len() as u32).to_le_bytes(), &start, &[0; 2]].concat());
        out
    }

    #[test]
    fn texts() {
        let t = TestDir::new();
        let d = t.dir();
        let mut s = spec(Kind::Paper, "1.21.1");
        assert_eq!(version_text(&d, &s, None), "Paper 1.21.1");
        s.installed = Some("133".into());
        assert_eq!(version_text(&d, &s, None), "Paper 1.21.1 · Build 133");
        s.kind = Kind::Neoforge;
        assert_eq!(version_text(&d, &s, Some("1.21.2")), "NeoForge 1.21.2 · Loader 133");
        let mut m = spec(Kind::Manual, "");
        m.name = "version-text-test".into();
        assert_eq!(version_text(&d, &m, None), "Version noch unbekannt");
        for (i, deflate) in [false, true].into_iter().enumerate() {
            d.write("server.jar", &zip(format!(r#"{{"id": "1.2{i}", "x": "{}"}}"#, "a".repeat(i * 50)).as_bytes(), deflate)).unwrap();
            assert_eq!(version_text(&d, &m, None), format!("Minecraft 1.2{i}"));
        }
        assert_eq!(version_text(&d, &m, Some("26.4")), "Minecraft 26.4");
    }

    #[test]
    fn broken_jars() {
        let t = TestDir::new();
        let d = t.dir();
        let good = zip(br#"{"id": "1.21"}"#, true);
        for n in 0..good.len() - 2 { // die letzten zwei Bytes sind nur die Kommentarlänge
            d.write("server.jar", &good[..n]).unwrap();
            assert_eq!(jar_version(&d), None);
            let mut bad = good.clone();
            bad[n] ^= 0xff;
            zip_entry(&mut io::Cursor::new(bad), b"version.json", 100).ok(); // darf nur nicht abstürzen
        }
    }

    #[test]
    fn console_line() {
        assert_eq!(live_version("[12:00:00] [Server thread/INFO]: Starting minecraft server version 1.21.1"), Some("1.21.1"));
        assert_eq!(live_version("[12:00:00] [Server thread/INFO]: Done (3.2s)!"), None);
    }
}
