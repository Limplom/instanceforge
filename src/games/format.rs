//! Einzelne Werte in Config-Dateien lesen und ändern. Geändert wird nur die Stelle, an der der Wert steht: Kommentare,
//! Reihenfolge, Zeilenenden und Unbekanntes bleiben Byte für Byte stehen.
//!
//! Aus einem Wert darf nie eine zweite Einstellung werden. Was ein Format nicht darstellen kann, gibt einen Fehler, und
//! nach jeder Änderung wird nachgelesen, ob wirklich der gewünschte Wert dasteht.
use super::{bohemia, lines, tree, xml};
use crate::error::{Error, Result};
use serde::Deserialize;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format { Ini, Cfg, Json, XmlProperty, Xml, UeStruct, Space, Lua, Sii, Bohemia, Toml }

/// Wo ein Wert steht.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub format: Format,
    pub name: &'a str,
    pub section: Option<&'a str>,
    /// INI einer Unreal-Engine: Dort trennen `//` und `|`, und `{` und `\` verbinden Zeilen, außer in Anführungszeichen.
    pub unreal: bool,
    /// Fehlt der Eintrag noch: als Text anlegen (in Anführungszeichen, wo das Format unterscheidet).
    pub text: bool,
}

pub fn broken() -> Error { Error::bad("Die Datei ist beschädigt oder anders aufgebaut als erwartet") }
pub fn forbidden(what: &str) -> Error { Error::bad(format!("{what} geht in dieser Datei nicht")) }
/// Dort steht kein einzelner Wert, sondern eine Liste, ein Aufruf oder eine Rechnung.
pub fn composed() -> Error { Error::bad("Dort steht in der Datei kein einfacher Wert, bitte unter „Dateien“ ändern") }

/// Steuerzeichen und alles, was irgendwo als Zeilenende zählt.
pub fn is_control(c: char) -> bool { c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') }

/// `None`: nicht eingetragen.
pub fn get(p: &Place, text: &str) -> Result<Option<String>> {
    match p.format {
        Format::Json | Format::Lua => tree::get(p, text),
        Format::Bohemia => bohemia::get(p, text),
        Format::Xml | Format::XmlProperty => xml::get(p, text),
        _ => lines::get(p, text),
    }
}

/// Wert eintragen, `None` entfernt den Eintrag.
pub fn set(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    if value.is_some_and(|v| v.contains(is_control)) { return Err(forbidden("Ein Zeilenumbruch oder Steuerzeichen")); }
    if get(p, text)?.as_deref() == value { return Ok(text.into()); }
    let new = match p.format {
        Format::Json | Format::Lua => tree::set(p, text, value),
        Format::Bohemia => bohemia::set(p, text, value),
        Format::Xml | Format::XmlProperty => xml::set(p, text, value),
        _ => lines::set(p, text, value),
    }?;
    if get(p, &new).ok().is_some_and(|v| v.as_deref() == value) { Ok(new) } else { Err(Error::bad("Dieser Wert lässt sich in der Datei nicht speichern")) }
}

/// Stellen ersetzen. Sie dürfen sich nicht überschneiden.
pub fn splice(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    // In einem Durchgang: Bei zigtausend Stellen dauerte das Verschieben des Rests sonst Minuten
    let (mut out, mut done) = (String::with_capacity(text.len()), 0);
    for (at, new) in edits {
        out += &text[done..at.start];
        out += &new;
        done = at.end;
    }
    out + &text[done..]
}

/// Zeilenende der Datei.
pub fn newline(text: &str) -> &'static str { if text.split_once('\n').is_some_and(|(l, _)| l.ends_with('\r')) { "\r\n" } else { "\n" } }

/// Harmlos auch ohne Anführungszeichen.
pub fn simple(v: &str) -> bool { !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b)) }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Encoding { Utf8 { bom: bool }, Utf16 { big: bool }, /** Alte Windows-Kodierung, 1:1 übernommen */ Latin1 }

/// Inhalt einer Datei samt Kodierung. Unreal schreibt UTF-16, sobald ein Umlaut vorkommt.
pub struct Text { encoding: Encoding, pub text: String }

impl Text {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let wide = |big: bool| {
            let (pairs, rest) = data[2..].as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|p| if big { u16::from_be_bytes(*p) } else { u16::from_le_bytes(*p) }).collect();
            String::from_utf16(&units).ok().filter(|_| rest.is_empty()).map(|text| Self { encoding: Encoding::Utf16 { big }, text }).ok_or_else(broken)
        };
        if data.starts_with(&[0xff, 0xfe]) { return wide(false); }
        if data.starts_with(&[0xfe, 0xff]) { return wide(true); }
        let (bom, rest) = match data.strip_prefix(b"\xef\xbb\xbf") { Some(rest) => (true, rest), None => (false, data) };
        Ok(match std::str::from_utf8(rest) {
            Ok(text) => Self { encoding: Encoding::Utf8 { bom }, text: text.into() },
            Err(_) => Self { encoding: Encoding::Latin1, text: data.iter().map(|b| *b as char).collect() },
        })
    }
    pub fn encode(&self) -> Result<Vec<u8>> {
        Ok(match self.encoding {
            Encoding::Utf8 { bom } => [if bom { &b"\xef\xbb\xbf"[..] } else { b"" }, self.text.as_bytes()].concat(),
            Encoding::Utf16 { big } => std::iter::once(0xfeff).chain(self.text.encode_utf16()).flat_map(|u| if big { u.to_be_bytes() } else { u.to_le_bytes() }).collect(),
            Encoding::Latin1 => self.text.chars().map(|c| u8::try_from(u32::from(c)).map_err(|_| forbidden(&format!("Das Zeichen „{c}“")))).collect::<Result<_>>()?,
        })
    }
}
