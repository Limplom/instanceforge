//! server.properties lesen und ändern.
//!
//! Bei laufendem Server überschreibt Minecraft die Datei mit seinen eigenen Werten. Änderungen werden dann
//! vorgemerkt und beim nächsten Start eingetragen. Die Vormerkung liegt in `store`, einem Ordner je Server in
//! den Panel-Daten, nie im Serverordner. Wer hier schreibt, muss Start und Stopp solange sperren.
use super::numbers;
use crate::{error::{Error, Result}, files::ServerDir, model::{Kind, ServerSpec}};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{collections::{BTreeMap, HashSet}, io::ErrorKind, path::Path};

pub type Props = BTreeMap<String, String>;
const FILE: &str = "server.properties";
const PENDING: &str = "panel-props.json";

enum Type { Bool, Text, Select(&'static [&'static str]), Int(u32, u32) }
use Type::*;

struct Prop { key: &'static str, label: &'static str, kind: Type, default: Option<&'static str>, hint: &'static str }
const fn p(key: &'static str, label: &'static str, kind: Type, default: &'static str, hint: &'static str) -> Prop {
    Prop { key, label, kind, default: Some(default), hint }
}
const PROPS: [Prop; 19] = [
    p("max-players", "Maximale Spielerzahl", Int(1, 100000), "20", ""),
    p("motd", "Beschreibung in der Serverliste", Text, "A Minecraft Server", ""),
    p("gamemode", "Spielmodus", Select(&["survival", "creative", "adventure", "spectator"]), "survival", ""),
    p("difficulty", "Schwierigkeit", Select(&["peaceful", "easy", "normal", "hard"]), "easy", ""),
    p("view-distance", "Sichtweite (Chunks)", Int(2, 32), "10", "Höher braucht deutlich mehr RAM und CPU"),
    p("simulation-distance", "Simulationsweite (Chunks)", Int(2, 32), "10", "Umkreis, in dem Mobs und Redstone aktiv sind"),
    p("spawn-protection", "Spawn-Schutz (Blöcke)", Int(0, 10000), "16", "0 = aus. Greift erst, wenn es mindestens einen OP gibt"),
    p("player-idle-timeout", "Kick bei Inaktivität (Minuten)", Int(0, 100000), "0", "0 = aus"),
    p("level-seed", "Welt-Seed", Text, "", "Wirkt nur bei einer neuen Welt"),
    Prop { key: "white-list", label: "Whitelist aktiv", kind: Bool, default: None, hint: "Nur eingetragene Spieler dürfen beitreten" },
    p("enforce-whitelist", "Whitelist sofort durchsetzen", Bool, "false", "Wirft nicht eingetragene Spieler auch im laufenden Spiel raus"),
    p("allow-flight", "Fliegen erlauben", Bool, "false", "Aus: Spieler, die z. B. per Mod fliegen, werden gekickt"),
    p("pvp", "PvP (Spieler gegen Spieler)", Bool, "true", ""),
    p("hardcore", "Hardcore", Bool, "false", ""),
    p("force-gamemode", "Spielmodus beim Beitritt erzwingen", Bool, "false", ""),
    p("allow-nether", "Nether erlauben", Bool, "true", ""),
    p("spawn-monsters", "Monster spawnen", Bool, "true", ""),
    p("enable-command-block", "Befehlsblöcke erlauben", Bool, "false", ""),
    p("online-mode", "Spielerkonten prüfen (Online-Modus)", Bool, "true", "Aus: Jeder kann sich mit beliebigem Namen anmelden, auch als OP"),
];
/// Seit 1.21.9 keine server.properties-Einträge mehr, sondern Gamerules.
const GAMERULES: [&str; 4] = ["pvp", "allow-nether", "spawn-monsters", "enable-command-block"];

/// Ein Feld der Einstellungen, wie es die Oberfläche erwartet.
#[derive(Debug, Serialize)]
pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Auswahlliste, `[min, max]` oder der Name des Typs.
    pub options: Value,
    pub value: Option<String>,
    pub hint: &'static str,
    /// Vorgemerkt, wirkt erst nach einem Neustart.
    pub pending: bool,
}

fn visible(spec: &ServerSpec, props: &Props) -> Result<Vec<&'static Prop>> {
    if spec.kind == Kind::Steam { return Err(Error::bad("Nur für Minecraft-Server")); }
    let old = spec.kind == Kind::Manual || numbers(&spec.version) < vec![1, 21, 9];
    // level-name schreibt nur Minecraft selbst: dann ist die Datei vollständig
    let complete = props.contains_key("level-name");
    Ok(PROPS.iter().filter(|p| (old || !GAMERULES.contains(&p.key)) && (!complete || props.contains_key(p.key))).collect())
}

/// Einstellungen für die Oberfläche.
pub fn config(dir: &ServerDir, store: &Path, spec: &ServerSpec) -> Result<Vec<Setting>> {
    let (props, wait) = (read(dir)?, pending(store)?);
    Ok(visible(spec, &props)?.into_iter().map(|p| {
        let (kind, options) = match p.kind {
            Bool => ("bool", json!("bool")),
            Text => ("text", json!("text")),
            Select(o) => ("select", json!(o)),
            Int(a, b) => ("int", json!([a, b])),
        };
        let value = wait.get(p.key).or_else(|| props.get(p.key)).cloned().or(p.default.map(Into::into));
        Setting { key: p.key, label: p.label, kind, options, value, hint: p.hint, pending: wait.contains_key(p.key) }
    }).collect())
}

/// Eingaben prüfen, ohne etwas zu ändern.
pub fn check(dir: &ServerDir, spec: &ServerSpec, input: &Map<String, Value>) -> Result<Props> {
    let known = visible(spec, &read(dir)?)?;
    input.iter().map(|(k, v)| {
        let p = known.iter().find(|p| p.key == k).ok_or_else(|| Error::bad(format!("Unbekannte Einstellung: {k}")))?;
        let v = match v { Value::String(s) => s.trim().to_owned(), v => v.to_string() };
        let ok = match p.kind {
            Bool => v == "true" || v == "false",
            Text => v.chars().count() <= 300 && !v.chars().any(|c| c < ' '),
            Select(o) => o.contains(&v.as_str()),
            Int(a, b) => (1..=9).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()) && v.parse().is_ok_and(|n: u32| (a..=b).contains(&n)),
        };
        if ok { return Ok((k.clone(), v)); }
        Err(Error::bad(match p.kind { Int(a, b) => format!("{}: Zahl von {a} bis {b}", p.label), _ => format!("{}: ungültiger Wert", p.label) }))
    }).collect()
}

/// Gestoppter Server: Änderungen samt älterer Vormerkungen sofort schreiben.
pub fn save(dir: &ServerDir, store: &Path, new: &Props) -> Result<()> {
    let mut all = pending(store)?;
    all.extend(new.clone());
    write(dir, &all)?;
    set_pending(store, &Props::new())
}

/// Laufender Server: Die Whitelist lässt sich ohne Neustart umschalten. Liefert den Konsolenbefehl dafür;
/// danach bis zu 6 Sekunden auf `whitelist_applied` warten, dann `defer` aufrufen.
pub fn whitelist_command(dir: &ServerDir, new: &Props) -> Result<Option<&'static str>> {
    if whitelist_applied(dir, new)? { return Ok(None); }
    Ok(new.get("white-list").map(|v| if v == "true" { "whitelist on" } else { "whitelist off" }))
}

/// Steht der gewünschte Wert von `white-list` schon in der Datei?
pub fn whitelist_applied(dir: &ServerDir, new: &Props) -> Result<bool> {
    Ok(match new.get("white-list") { None => true, want => read(dir)?.get("white-list") == want })
}

/// Server läuft oder arbeitet: Änderungen für den nächsten Start vormerken. Rückgabe: Ist dafür ein Neustart nötig?
pub fn defer(dir: &ServerDir, store: &Path, new: &Props) -> Result<bool> {
    let (props, mut wait) = (read(dir)?, pending(store)?);
    wait.extend(new.clone());
    wait.retain(|k, v| props.get(k) != Some(v));
    set_pending(store, &wait)?;
    Ok(new.keys().any(|k| wait.contains_key(k)))
}

/// Direkt vor jedem Start: Vormerkungen und Port eintragen.
pub fn before_start(dir: &ServerDir, store: &Path, port: u16) -> Result<()> {
    save(dir, store, &["server-port", "query.port"].map(|k| (k.into(), port.to_string())).into())
}

/// Gültiger Wert, eine Vormerkung geht vor.
pub fn current(dir: &ServerDir, store: &Path, key: &str) -> Result<Option<String>> {
    if let Some(v) = pending(store)?.remove(key) { return Ok(Some(v)); }
    Ok(read(dir)?.remove(key))
}

/// Vorgemerkte Werte, auch die von Steam-Servern.
pub fn pending(store: &Path) -> Result<Props> {
    match std::fs::read(store.join(PENDING)) {
        Ok(data) => Ok(serde_json::from_slice(&data).unwrap_or_else(|e| { tracing::warn!("{}: {e}", store.join(PENDING).display()); Props::new() })),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Props::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn set_pending(store: &Path, wait: &Props) -> Result<()> {
    let path = store.join(PENDING);
    if wait.is_empty() {
        return match std::fs::remove_file(path) { Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()), _ => Ok(()) };
    }
    std::fs::create_dir_all(store)?;
    let temp = store.join(format!("{PENDING}.tmp"));
    std::fs::write(&temp, serde_json::to_vec(wait).map_err(Error::internal)?)?;
    Ok(std::fs::rename(temp, path)?)
}

fn raw(dir: &ServerDir) -> Result<Vec<u8>> { Ok(dir.read_opt(FILE, 1 << 20)?.unwrap_or_default()) }
fn read(dir: &ServerDir) -> Result<Props> { Ok(parse(&raw(dir)?).into_iter().filter_map(|l| l.entry).collect()) }
fn write(dir: &ServerDir, new: &Props) -> Result<()> {
    let old = raw(dir)?;
    let data = replace(&old, new);
    if data == old { Ok(()) } else { dir.write(FILE, &data) }
}

/// Ein Eintrag mit allen Fortsetzungszeilen, ein Kommentar oder eine Leerzeile. `raw` enthält das Zeilenende.
struct Line { raw: Vec<u8>, entry: Option<(String, String)> }

fn is_space(b: &u8) -> bool { matches!(b, b' ' | b'\t' | 0x0c) }
fn trim(b: &[u8]) -> &[u8] { &b[b.iter().take_while(|b| is_space(b)).count()..] }
/// Länge des Zeilenendes: 0, 1 oder 2.
fn ending(raw: &[u8]) -> usize { if raw.ends_with(b"\r\n") { 2 } else { raw.ends_with(b"\n") as usize | raw.ends_with(b"\r") as usize } }

/// Zerlegt die Datei nach den Regeln von java.util.Properties.
fn parse(data: &[u8]) -> Vec<Line> {
    // Minecraft liest UTF-8 und weicht sonst auf Latin-1 aus
    let utf8 = std::str::from_utf8(data).is_ok();
    let mut rest = data;
    let mut next = || {
        let end = rest.iter().position(|b| matches!(b, b'\n' | b'\r')).map_or(rest.len(), |i| i + if rest[i..].starts_with(b"\r\n") { 2 } else { 1 });
        let (line, r) = rest.split_at(end);
        rest = r;
        (!line.is_empty()).then_some(line)
    };
    let mut res = Vec::new();
    while let Some(line) = next() {
        let mut raw = line.to_vec();
        let mut text = trim(&line[..line.len() - ending(line)]).to_vec();
        if text.is_empty() || matches!(text[0], b'#' | b'!') { res.push(Line { raw, entry: None }); continue; }
        // Nur im neuen Stück zählen: Davor steht eine gerade Zahl, und alles noch einmal zu zählen dauert bei vielen Zeilen Minuten
        let mut from = 0;
        while text[from..].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1 {
            text.pop();
            from = text.len();
            match next() {
                Some(more) => { raw.extend(more); text.extend(trim(&more[..more.len() - ending(more)])); }
                // Fortsetzung ohne nächste Zeile: weglassen, sonst verschluckt sie, was dahinter angefügt wird
                None => { raw.truncate(raw.len() - ending(&raw) - 1); }
            }
        }
        let text = if utf8 { String::from_utf8_lossy(&text).into_owned() } else { text.iter().map(|b| *b as char).collect() };
        res.push(Line { raw, entry: Some(split(&text)) });
    }
    res
}

fn split(text: &str) -> (String, String) {
    let (mut end, mut escaped) = (text.len(), false);
    for (i, c) in text.char_indices() {
        if !escaped && matches!(c, '=' | ':' | ' ' | '\t' | '\x0c') { end = i; break; }
        escaped = c == '\\' && !escaped;
    }
    let space = [' ', '\t', '\x0c'];
    let value = text[end..].trim_start_matches(space);
    let value = value.strip_prefix(['=', ':']).unwrap_or(value).trim_start_matches(space);
    (unescape(&text[..end]), unescape(value))
}

fn unescape(s: &str) -> String {
    let (mut out, mut chars) = (Vec::new(), s.chars());
    while let Some(c) = chars.next() {
        let c = if c != '\\' { c } else {
            match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some('f') => '\x0c',
                Some('u') => match chars.as_str().get(..4).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u16::from_str_radix(h, 16).ok()) {
                    Some(n) => { out.push(n); chars.nth(3); continue; }
                    None => 'u',
                },
                Some(c) => c,
                None => break,
            }
        };
        out.extend(c.encode_utf16(&mut [0; 2]).iter());
    }
    String::from_utf16_lossy(&out)
}

/// Nur ASCII, damit es unabhängig von der Kodierung der Datei stimmt.
fn escape(value: &str) -> String {
    let mut out = String::new();
    for (i, c) in value.encode_utf16().enumerate() {
        match c {
            0x0a => out.push_str("\\n"),
            0x20 if i == 0 => out.push_str("\\ "),
            0x20..0x7f => {
                let c = c as u8 as char;
                if "\\=:#!".contains(c) { out.push('\\'); }
                out.push(c);
            }
            _ => out.push_str(&format!("\\u{c:04x}")),
        }
    }
    out
}

/// Werte an Ort und Stelle ersetzen, fehlende anfügen. Alles andere bleibt Byte für Byte stehen.
fn replace(data: &[u8], new: &Props) -> Vec<u8> {
    let (mut out, mut done) = (Vec::new(), HashSet::new());
    for l in parse(data) {
        let Some((k, old)) = &l.entry else { out.extend(l.raw); continue };
        let Some(v) = new.get(k) else { out.extend(l.raw); continue };
        if !done.insert(k.clone()) { continue; } // doppelter Eintrag, Minecraft nähme den letzten
        if old == v { out.extend(l.raw); continue; }
        out.extend(format!("{k}={}", escape(v)).bytes());
        out.extend(&l.raw[l.raw.len() - ending(&l.raw)..]);
    }
    for (k, v) in new.iter().filter(|(k, _)| !done.contains(*k)) {
        if !out.is_empty() && ending(&out) == 0 { out.push(b'\n'); }
        out.extend(format!("{k}={}\n", escape(v)).bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{super::install::spec, *};
    use crate::files::TestDir;

    fn props(l: &[(&str, &str)]) -> Props { l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    fn values(data: &[u8]) -> Props { parse(data).into_iter().filter_map(|l| l.entry).collect() }
    fn text(data: &str, new: &[(&str, &str)]) -> String { String::from_utf8(replace(data.as_bytes(), &props(new))).unwrap() }

    #[test]
    fn java_format() {
        let v = values(b"#pvp=x\n  ! k=v\n\na=1\nb : 2\r\nc 3\rd=x\\=y\\:\\u00e4\\ud83d\\ude00\\\\\ne = lang\\\n   weiter\nf\\=g=h\nleer=\nmotd=\\ x \ng=\\uZZ\nh=\\ud83d");
        let want = props(&[("a", "1"), ("b", "2"), ("c", "3"), ("d", "x=y:ä😀\\"), ("e", "langweiter"), ("f=g", "h"), ("leer", ""), ("motd", " x "), ("g", "uZZ"), ("h", "\u{fffd}")]);
        assert_eq!(v, want);
        assert_eq!(values("m=§aä".as_bytes())["m"], "§aä");
        assert_eq!(values(b"m=\xa7a\xe4")["m"], "§aä");
        assert_eq!(values(b"a=1\na=2")["a"], "2");
    }

    #[test]
    fn endless_continuation() {
        let start = std::time::Instant::now();
        let n = 1 << 18;
        assert_eq!(values(&[b"a=".to_vec(), b"\\\\\\\n".repeat(n)].concat())["a"].len(), n);
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn keeps_everything_else() {
        let old = "#Minecraft server properties\r\n#Thu Dec 24\r\nmotd=\\u00a7aHallo\r\nmod.eigen : x\\=\\\r\n   y\r\n\r\npvp=true\r\nlevel-name=world";
        assert_eq!(text(old, &[]), old);
        assert_eq!(text(old, &[("motd", "§aHallo"), ("pvp", "true")]), old);
        assert_eq!(text(old, &[("pvp", "false"), ("hardcore", "true")]), old.replace("pvp=true", "pvp=false") + "\nhardcore=true\n");
        assert_eq!(text("a=1\npvp=true\na=2\npvp=true\n", &[("pvp", "false")]), "a=1\npvp=false\na=2\n");
        assert_eq!(replace(b"x=\xe4\npvp=true\n", &props(&[("pvp", "false")])), b"x=\xe4\npvp=false\n");
        // Eine offene Fortsetzung am Ende darf die neue Zeile nicht verschlucken
        for end in ["", "\n"] { assert_eq!(values(text(&format!("x=1\\{end}"), &[("pvp", "false")]).as_bytes()), props(&[("x", "1"), ("pvp", "false")])); }
    }

    #[test]
    fn values_survive() {
        for v in ["", " führend", "a=b:c#d!e\\", "\\n", "zwei\nZeilen", "ä😀§c", "ende ", "\\u0041"] {
            let t = text("motd=alt\nx=1\n", &[("motd", v)]);
            assert!(t.is_ascii() && t.lines().count() == 2, "{t}");
            assert_eq!(values(t.as_bytes()), props(&[("motd", v), ("x", "1")]));
        }
    }

    fn input(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }

    #[test]
    fn checks() {
        let t = TestDir::new();
        let d = t.dir();
        let s = spec(Kind::Paper, "1.21.1");
        let run = |s: &ServerSpec, v: Value| check(&d, s, &input(v)).map_err(|e| e.to_string());
        assert_eq!(run(&s, json!({"max-players": 50, "pvp": false, "motd": " Hallo "})).unwrap(), props(&[("max-players", "50"), ("pvp", "false"), ("motd", "Hallo")]));
        for (v, msg) in [
            (json!({"max-players": "0"}), "Maximale Spielerzahl: Zahl von 1 bis 100000"),
            (json!({"view-distance": "+5"}), "Sichtweite (Chunks): Zahl von 2 bis 32"),
            (json!({"gamemode": "x"}), "Spielmodus: ungültiger Wert"),
            (json!({"pvp": "ja"}), "PvP (Spieler gegen Spieler): ungültiger Wert"),
            (json!({"motd": "a\nserver-port=1"}), "Beschreibung in der Serverliste: ungültiger Wert"),
            (json!({"motd": "ä".repeat(301)}), "Beschreibung in der Serverliste: ungültiger Wert"),
            (json!({"server-port": "1"}), "Unbekannte Einstellung: server-port"),
        ] { assert_eq!(run(&s, v).unwrap_err(), msg); }
        assert!(run(&spec(Kind::Steam, ""), json!({})).is_err());
        assert_eq!(run(&spec(Kind::Paper, "1.21.9"), json!({"pvp": "true"})).unwrap_err(), "Unbekannte Einstellung: pvp");
        assert!(run(&spec(Kind::Manual, ""), json!({"pvp": "true"})).is_ok());
        // Vollständige Datei: nur anbieten, was sie enthält
        d.write(FILE, b"level-name=world\npvp=true\n").unwrap();
        assert!(run(&s, json!({"hardcore": "true"})).is_err() && run(&s, json!({"pvp": "false"})).is_ok());
    }

    #[test]
    fn saving_and_deferring() {
        let t = TestDir::new();
        let (d, store) = (t.dir(), t.0.join("panel/s"));
        let s = spec(Kind::Paper, "1.21.1");
        let field = |k: &str| { let c = config(&d, &store, &s).unwrap(); let f = c.into_iter().find(|f| f.key == k).unwrap(); (f.value, f.pending) };
        assert_eq!(field("white-list"), (None, false));
        assert_eq!(field("max-players"), (Some("20".into()), false));
        save(&d, &store, &props(&[("max-players", "30"), ("pvp", "true")])).unwrap();
        // Server läuft
        let new = props(&[("max-players", "40"), ("pvp", "true"), ("white-list", "true")]);
        assert_eq!(whitelist_command(&d, &new).unwrap(), Some("whitelist on"));
        assert!(!whitelist_applied(&d, &new).unwrap());
        d.write(FILE, b"max-players=30\npvp=true\nwhite-list=true\n").unwrap();
        assert!(whitelist_applied(&d, &new).unwrap() && whitelist_command(&d, &new).unwrap().is_none());
        assert!(defer(&d, &store, &new).unwrap());
        assert_eq!((field("max-players"), field("pvp"), field("white-list")), ((Some("40".into()), true), (Some("true".into()), false), (Some("true".into()), false)));
        assert_eq!(d.list("").unwrap().len(), 1);
        assert_eq!(current(&d, &store, "max-players").unwrap().unwrap(), "40");
        // Zurück auf den laufenden Wert: nichts mehr vorzumerken
        assert!(!defer(&d, &store, &props(&[("max-players", "30")])).unwrap());
        assert!(!store.join(PENDING).exists());
        defer(&d, &store, &props(&[("max-players", "50")])).unwrap();
        before_start(&d, &store, 25570).unwrap();
        assert_eq!(d.read(FILE, 999).unwrap(), b"max-players=50\npvp=true\nwhite-list=true\nquery.port=25570\nserver-port=25570\n");
        assert_eq!(field("max-players"), (Some("50".into()), false));
    }

    #[test]
    fn hostile_file() {
        let t = TestDir::new();
        let d = t.dir();
        std::fs::write(t.0.join("fremd"), "motd=geheim\n").unwrap();
        std::os::unix::fs::symlink("../fremd", t.root().join(FILE)).unwrap();
        assert!(config(&d, &t.0.join("p"), &spec(Kind::Paper, "1.21.1")).is_err());
        assert!(before_start(&d, &t.0.join("p"), 1).is_err());
        assert_eq!(std::fs::read(t.0.join("fremd")).unwrap(), b"motd=geheim\n");
    }

    #[test]
    fn json_shape() {
        let t = TestDir::new();
        let c = serde_json::to_value(config(&t.dir(), &t.0.join("p"), &spec(Kind::Paper, "1.21.1")).unwrap()).unwrap();
        assert_eq!(c[0], json!({"key": "max-players", "label": "Maximale Spielerzahl", "type": "int", "options": [1, 100000], "value": "20", "hint": "", "pending": false}));
        assert_eq!((c[2]["type"].clone(), c[2]["options"][1].clone(), c[9]["value"].clone()), (json!("select"), json!("creative"), Value::Null));
        assert_eq!(c.as_array().unwrap().len(), 19);
    }
}
