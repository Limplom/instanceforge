//! Formate mit einem Eintrag je Zeile: `ini`, `cfg`, `space`, `sii`, `toml`, dazu `ue-struct` innerhalb einer INI-Zeile.
//! Groß- und Kleinschreibung der Namen ist egal, wie in den Spielen auch. Doppelte Einträge bekommen alle denselben Wert,
//! dann ist gleich, ob das Spiel den ersten oder den letzten nimmt.
use super::format::{Format, Place, broken, forbidden, newline, simple, splice};
use crate::error::Result;
use std::ops::Range;

/// Ein gefundener Eintrag. `value` samt Anführungszeichen, `line` samt Zeilenende.
struct Hit { line: Range<usize>, value: Range<usize>, /** Steht allein in seiner Zeile */ alone: bool }

/// Zeilen als (Bereich samt Zeilenende, Ende ohne Zeilenende).
fn lines(text: &str) -> impl Iterator<Item = (Range<usize>, usize)> {
    let mut start = 0;
    text.split_inclusive('\n').map(move |l| {
        let line = start..start + l.len();
        start = line.end;
        (line.clone(), line.start + l.trim_end_matches(['\n', '\r']).len())
    })
}

/// Bereich ohne Leerraum am Rand.
fn trim(text: &str, r: Range<usize>) -> Range<usize> {
    let s = &text[r.clone()];
    let start = r.start + (s.len() - s.trim_start().len());
    start..(start + s.trim().len()).max(start)
}

fn quoted(raw: &str) -> Option<&str> { raw.strip_prefix('"')?.strip_suffix('"') }

fn section(line: &str) -> Option<&str> { Some(line.trim().strip_prefix('[')?.rsplit_once(']')?.0) }

/// Alle Einträge von `name`, bei `ini` im richtigen Abschnitt.
fn find(p: &Place, text: &str, name: &str) -> Vec<Hit> {
    let (mut hits, mut inside) = (Vec::new(), p.section.is_none());
    for (line, end) in lines(text) {
        let body = trim(text, line.start..end);
        let s = &text[body.clone()];
        let entry = |key: &str, from: usize| key.trim().eq_ignore_ascii_case(name).then(|| Hit { line: line.clone(), value: trim(text, from..end), alone: true });
        match p.format {
            Format::Ini | Format::UeStruct => {
                if let Some(found) = section(s) { inside = p.section.is_some_and(|want| want.eq_ignore_ascii_case(found)); continue; }
                if !inside || s.starts_with([';', '#']) { continue; }
                if let Some((key, _)) = s.split_once('=') { hits.extend(entry(key, body.start + key.len() + 1)); }
            }
            Format::Toml => {
                if let Some(found) = section(s) { inside = p.section == Some(found); continue; }
                if !inside || s.starts_with('#') { continue; }
                let Some((key, rest)) = s.split_once('=') else { continue };
                if let Some(mut hit) = entry(key, body.start + key.len() + 1) {
                    hit.value.end = hit.value.start + sii_len(rest.trim_start());
                    hits.push(hit);
                }
            }
            Format::Space => {
                if s.starts_with(['#', ';']) || s.starts_with("//") { continue; }
                let key = s.split(char::is_whitespace).next().unwrap_or_default();
                hits.extend(entry(key, body.start + key.len()));
            }
            Format::Sii => {
                if s.starts_with('#') || s.starts_with("//") || s.ends_with('{') { continue; }
                let Some((key, rest)) = s.split_once(':') else { continue };
                if let Some(mut hit) = entry(key, body.start + key.len() + 1) {
                    hit.value.end = hit.value.start + sii_len(rest.trim_start());
                    hits.push(hit);
                }
            }
            _ => {
                let all = statements(text, body.start..end);
                let alone = all.len() == 1;
                hits.extend(all.into_iter().filter(|s| s.0.eq_ignore_ascii_case(name)).map(|s| Hit { line: line.clone(), value: s.1, alone }));
            }
        }
    }
    hits
}

/// Länge des Werts, ein Kommentar dahinter gehört nicht dazu.
fn sii_len(s: &str) -> usize {
    if !s.starts_with('"') { return s.find(|c: char| c.is_whitespace() || c == '#').unwrap_or(s.len()); }
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        if c == '"' && !escaped { return i + 1; }
        escaped = c == '\\' && !escaped;
    }
    s.len()
}

/// Eine Zeile einer Source-Config in Befehle zerlegen: (Name, Bereich der Werte). `;` trennt, `//` beginnt einen Kommentar,
/// beides nicht in Anführungszeichen. Quake-Spiele schreiben `set` davor.
fn statements(text: &str, line: Range<usize>) -> Vec<(&str, Range<usize>)> {
    let (b, mut i, mut out, mut words) = (text.as_bytes(), line.start, Vec::new(), Vec::<Range<usize>>::new());
    let mut done = |words: &mut Vec<Range<usize>>| {
        let word = |r: &Range<usize>| { let raw = &text[r.clone()]; quoted(raw).unwrap_or(raw) };
        let skip = usize::from(words.len() > 1 && matches!(word(&words[0]), "set" | "seta" | "sets" | "setu"));
        if let Some(name) = words.get(skip) {
            let value = match (words.get(skip + 1), words.last()) { (Some(a), Some(z)) => a.start..z.end, _ => name.end..name.end };
            out.push((word(name), value));
        }
        words.clear();
    };
    while i < line.end {
        let start = i;
        match b[i] {
            b';' => { done(&mut words); i += 1; continue; }
            b'/' if b.get(i + 1) == Some(&b'/') => break,
            b' ' | b'\t' => { i += 1; continue; }
            b'"' => {
                i += 1;
                while i < line.end && b[i] != b'"' { i += 1; }
                i = (i + 1).min(line.end);
            }
            _ => while i < line.end && !matches!(b[i], b' ' | b'\t' | b';' | b'"') && !b[i..line.end].starts_with(b"//") { i += 1; },
        }
        words.push(start..i);
    }
    done(&mut words);
    out
}

fn unescape(s: &str) -> String {
    let (mut out, mut chars) = (String::new(), s.chars());
    while let Some(c) = chars.next() { out.push(if c == '\\' { chars.next().unwrap_or(c) } else { c }); }
    out
}

fn decode(p: &Place, raw: &str) -> String {
    let Some(inner) = quoted(raw) else { return raw.into() };
    match p.format {
        Format::Ini if !p.unreal => inner.into(),
        Format::Ini | Format::UeStruct | Format::Toml => unescape(inner),
        // `\xc3\xa4` sind einzelne Bytes von UTF-8
        Format::Sii => {
            let (mut out, mut i, b) = (Vec::new(), 0, inner.as_bytes());
            while i < b.len() {
                let hex = b[i..].strip_prefix(b"\\x").and_then(|h| std::str::from_utf8(h.get(..2)?).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(n) => { out.push(n); i += 4; }
                    None => { if b[i] == b'\\' && i + 1 < b.len() { i += 1; } out.push(b[i]); i += 1; }
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        }
        Format::Space => raw.into(),
        _ => inner.into(),
    }
}

/// `old`: was bisher dasteht, dessen Schreibweise bleibt möglichst.
fn encode(p: &Place, old: Option<&str>, v: &str) -> Result<String> {
    let was_quoted = old.map_or(p.text, |o| o.starts_with('"'));
    let no_quotes = || if v.contains('"') { Err(forbidden("Ein Anführungszeichen")) } else { Ok(()) };
    let no_tail = || if v.ends_with('\\') { Err(forbidden("Ein \\ am Ende")) } else { Ok(()) };
    let no_edge = || if v.trim() != v { Err(forbidden("Ein Leerzeichen am Anfang oder Ende")) } else { Ok(()) };
    Ok(match p.format {
        Format::Ini => {
            let special = p.unreal && (v.contains(['\\', '|', '{', '}', '"']) || v.contains("//"));
            if old.is_some_and(|o| quoted(o).is_some()) || special {
                no_quotes()?;
                if !p.unreal { no_tail()?; }
                format!("\"{}\"", if p.unreal { v.replace('\\', "\\\\") } else { v.into() })
            } else {
                (no_edge()?, no_tail()?);
                if v.starts_with('"') { no_quotes()?; }
                v.into()
            }
        }
        Format::Toml => {
            if !p.text && !old.is_some_and(|o| o.starts_with('"')) {
                return if simple(v) { Ok(v.into()) } else { Err(forbidden("Dieser Wert")) };
            }
            format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
        }
        Format::Space => { (no_edge()?, no_tail()?); v.into() }
        Format::UeStruct => {
            if !was_quoted && simple(v) { return Ok(v.into()); }
            no_quotes()?;
            format!("\"{}\"", v.replace('\\', "\\\\"))
        }
        Format::Sii => {
            if !was_quoted && simple(v) { return Ok(v.into()); }
            let mut out = String::from("\"");
            for b in v.bytes() {
                match b { b'"' | b'\\' => { out.push('\\'); out.push(b as char); } 0x20..0x7f => out.push(b as char), _ => out.push_str(&format!("\\x{b:02x}")) }
            }
            out + "\""
        }
        _ => {
            if old.is_some_and(|o| !o.is_empty() && !o.starts_with('"')) && simple(v) { return Ok(v.into()); }
            (no_quotes()?, no_tail()?); // Source kennt keine Maskierung
            format!("\"{v}\"")
        }
    })
}

/// Teile von `(A=1,B="x",C=(X,Y))`: Name und Bereich des Werts. `at` ist die Stelle der Klammer im Text.
fn members(text: &str, at: Range<usize>) -> Result<Vec<(&str, Range<usize>)>> {
    let s = &text[at.clone()];
    if !s.starts_with('(') || !s.ends_with(')') || s.len() < 2 { return Err(broken()); }
    let (mut out, mut depth, mut quote, mut escaped, mut start) = (Vec::new(), 0, false, false, at.start + 1);
    for (i, c) in s.char_indices() {
        let i = at.start + i;
        if quote { quote = c != '"' || escaped; escaped = c == '\\' && !escaped; continue; }
        match c { '"' => quote = true, '(' => depth += 1, ')' => depth -= 1, _ => {} }
        let last = depth == 0;
        if last && i + 1 != at.end { return Err(broken()); }
        if last || depth == 1 && c == ',' {
            if let Some((name, _)) = text[start..i].split_once('=') { out.push((name.trim(), trim(text, start + name.len() + 1..i))); }
            start = i + 1;
        }
    }
    if quote || depth != 0 { return Err(broken()); }
    Ok(out)
}

fn split(name: &str) -> Result<(&str, &str)> { name.split_once('.').ok_or_else(broken) }

pub fn get(p: &Place, text: &str) -> Result<Option<String>> {
    if p.format == Format::UeStruct {
        let (key, member) = split(p.name)?;
        let Some(hit) = find(p, text, key).pop() else { return Ok(None) };
        return Ok(members(text, hit.value)?.into_iter().rfind(|m| m.0.eq_ignore_ascii_case(member)).map(|m| decode(p, &text[m.1])));
    }
    Ok(find(p, text, p.name).pop().map(|h| decode(p, &text[h.value])))
}

pub fn set(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    if p.format == Format::UeStruct { return set_member(p, text, value); }
    let hits = find(p, text, p.name);
    let Some(v) = value else {
        // Mehrere Befehle in einer Zeile: nicht herausschneiden, der Aufrufer nimmt den Standardwert
        if hits.iter().any(|h| !h.alone) { return Err(forbidden("Entfernen")); }
        return Ok(splice(text, hits.into_iter().map(|h| (h.line, String::new())).collect()));
    };
    if hits.is_empty() { return insert(p, text, &encode(p, None, v)?); }
    let edits = hits.into_iter().map(|h| {
        let new = encode(p, Some(&text[h.value.clone()]), v)?;
        // Name ohne Wert: Es fehlt noch der Abstand
        let gap = h.value.is_empty() && !matches!(p.format, Format::Ini | Format::Toml) && !text[..h.value.start].ends_with([' ', '\t']);
        Ok((h.value, if gap { format!(" {new}") } else { new }))
    }).collect::<Result<_>>()?;
    Ok(splice(text, edits))
}

fn set_member(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    let (key, member) = split(p.name)?;
    let hits = find(p, text, key);
    if hits.is_empty() { return match value { Some(v) => insert(&Place { name: key, ..*p }, text, &format!("({member}={})", encode(p, None, v)?)), None => Ok(text.into()) }; }
    let mut edits = Vec::new();
    for hit in hits {
        let all = members(text, hit.value.clone())?;
        let found: Vec<_> = all.iter().filter(|m| m.0.eq_ignore_ascii_case(member)).collect();
        match value {
            Some(v) if found.is_empty() => {
                let end = hit.value.end - 1;
                edits.push((end..end, format!("{}{member}={}", if all.is_empty() { "" } else { "," }, encode(p, None, v)?)));
            }
            Some(v) => for m in found { edits.push((m.1.clone(), encode(p, Some(&text[m.1.clone()]), v)?)); },
            None if found.is_empty() => {}
            None => {
                let keep: Vec<_> = all.iter().filter(|m| !m.0.eq_ignore_ascii_case(member)).map(|m| format!("{}={}", m.0, &text[m.1.clone()])).collect();
                edits.push((hit.value, format!("({})", keep.join(","))));
            }
        }
    }
    Ok(splice(text, edits))
}

/// Neue Zeile an der passenden Stelle.
fn insert(p: &Place, text: &str, value: &str) -> Result<String> {
    let nl = newline(text);
    let row = |after: &Range<usize>, row: String| {
        let gap = if after.end > 0 && !text[..after.end].ends_with('\n') { nl } else { "" };
        splice(text, vec![(after.end..after.end, format!("{gap}{row}{nl}"))])
    };
    let everything = 0..text.len();
    Ok(match p.format {
        Format::Ini | Format::UeStruct | Format::Toml => {
            // Hinter die letzte belegte Zeile des Abschnitts
            let (mut at, mut inside) = (p.section.is_none().then_some(0..0), p.section.is_none());
            for (line, end) in lines(text) {
                let s = &text[line.start..end];
                if let Some(found) = section(s) { inside = p.section.is_some_and(|want| want.eq_ignore_ascii_case(found)); }
                if inside && !s.trim().is_empty() { at = Some(line); }
            }
            let entry = format!("{}{}{value}", p.name, if p.format == Format::Toml { " = " } else { "=" });
            match (at, p.section) {
                (Some(at), _) => row(&at, entry),
                (None, Some(s)) => row(&everything, format!("{}[{s}]{nl}{entry}", if text.trim().is_empty() || text.ends_with("\n\n") || text.ends_with("\n\r\n") { "" } else { nl })),
                (None, None) => row(&(0..0), entry),
            }
        }
        Format::Sii => {
            let last = lines(text).filter(|(l, end)| { let s = text[l.start..*end].trim(); !s.starts_with('#') && !s.starts_with("//") && !s.ends_with('{') && s.contains(':') }).last();
            let Some((line, end)) = last else { return Err(super::not_yet()) };
            let s = &text[line.start..end];
            row(&line, format!("{}{}: {value}", &s[..s.len() - s.trim_start().len()], p.name))
        }
        _ => row(&everything, format!("{} {value}", p.name)),
    })
}
