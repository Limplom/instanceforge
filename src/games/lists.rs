//! Textdateien mit einem Eintrag je Zeile: Admins, Gebannte, Whitelist. Kommentare und Unbekanntes bleiben stehen.
//! Endet der Name auf `.json`, ist es wie bei Minecraft Bedrock eine Liste aus Objekten mit `name`.
use super::{Id, List, format::{Text, is_control, newline, splice}};
use crate::{error::{Error, Result}, files::ServerDir};
use serde_json::{Value, json};

const MAX_FILE: u64 = 1 << 20;
/// So viele Einträge gehen höchstens an die Oberfläche.
const MAX_SHOWN: usize = 5000;

impl Id {
    fn check(self, v: &str) -> Result<()> {
        let number = |s: &str| (1..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
        let (ok, hint) = match self {
            Self::Steamid64 => (v.len() == 17 && v.starts_with("7656") && v.bytes().all(|b| b.is_ascii_digit()), "SteamID64: 17 Ziffern, beginnt mit 7656"),
            Self::Steamid => {
                let old = v.strip_prefix("STEAM_").and_then(|r| { let mut p = r.split(':'); Some((p.next()?, p.next()?, p.next()?, p.next())) });
                let old = old.is_some_and(|(x, y, z, end)| x.len() == 1 && matches!(x.as_bytes()[0], b'0'..=b'5') && matches!(y, "0" | "1") && number(z) && end.is_none());
                (old || v.strip_prefix("[U:1:").and_then(|r| r.strip_suffix(']')).is_some_and(number), "SteamID: STEAM_0:1:12345 oder [U:1:12345]")
            }
            Self::Name => ((1..=64).contains(&v.chars().count()) && !v.contains(is_control) && v.trim() == v && !is_comment(v), "Name: 1 bis 64 Zeichen, nicht mit # oder // am Anfang"),
        };
        if ok { Ok(()) } else { Err(Error::bad(hint)) }
    }
    /// Eintrag einer Zeile. Hinter einer Steam-ID stehen oft Name oder Kommentar.
    fn entry(self, line: &str) -> Option<&str> {
        let line = line.trim();
        if line.is_empty() || is_comment(line) { return None; }
        if self == Self::Name { Some(line) } else { line.split_whitespace().next() }
    }
}

fn is_comment(line: &str) -> bool { line.starts_with(['#', ';']) || line.starts_with("//") }

impl List {
    fn read(&self, dir: &ServerDir) -> Result<Text> { Text::decode(&dir.read_opt(&self.file, MAX_FILE)?.unwrap_or_default()) }

    fn is_json(&self) -> bool { self.file.ends_with(".json") }
    fn objects(&self, dir: &ServerDir) -> Result<Vec<Value>> {
        let text = self.read(dir)?.text;
        if text.trim().is_empty() { return Ok(Vec::new()); }
        serde_json::from_str(&text).map_err(|_| Error::conflict(format!("{} ist beschädigt, bitte im Dateimanager prüfen", self.file)))
    }

    pub fn show(&self, dir: &ServerDir) -> Result<Value> {
        let text = if self.is_json() { self.objects(dir)?.iter().filter_map(|o| o["name"].as_str()).collect::<Vec<_>>().join("\n") } else { self.read(dir)?.text };
        let entries: Vec<String> = text.lines().filter_map(|l| self.id.entry(l)).take(MAX_SHOWN).map(|e| e.chars().filter(|c| !is_control(*c)).take(200).collect()).collect();
        Ok(json!({ "label": self.label, "id": self.id, "entries": entries }))
    }

    pub fn change(&self, dir: &ServerDir, value: &str, remove: bool) -> Result<()> {
        if self.is_json() {
            let mut all = self.objects(dir)?;
            let before = all.len();
            let is = |o: &Value| o["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(value));
            if remove {
                all.retain(|o| !is(o));
                if all.len() == before { return Err(Error::conflict("Steht nicht auf der Liste")); }
            } else {
                if all.iter().any(is) { return Err(Error::conflict("Steht schon auf der Liste")); }
                self.id.check(value)?;
                all.push(json!({ "ignoresPlayerLimit": false, "name": value }));
            }
            return dir.write(dir.resolve(&self.file)?, &serde_json::to_vec_pretty(&all).map_err(Error::internal)?);
        }
        let mut text = self.read(dir)?;
        let (mut hits, mut at) = (Vec::new(), 0);
        for line in text.text.split_inclusive('\n') {
            if self.id.entry(line).is_some_and(|e| e.eq_ignore_ascii_case(value)) { hits.push((at..at + line.len(), String::new())); }
            at += line.len();
        }
        text.text = match (remove, hits.is_empty()) {
            (true, true) => return Err(Error::conflict("Steht nicht auf der Liste")),
            (true, false) => splice(&text.text, hits),
            (false, false) => return Err(Error::conflict("Steht schon auf der Liste")),
            (false, true) => {
                self.id.check(value)?;
                let nl = newline(&text.text);
                format!("{}{}{value}{nl}", text.text, if text.text.is_empty() || text.text.ends_with('\n') { "" } else { nl })
            }
        };
        let data = text.encode()?;
        if let Some((parent, _)) = self.file.rsplit_once('/') { dir.create_dir(parent)?; }
        dir.write(dir.resolve(&self.file)?, &data)
    }
}
