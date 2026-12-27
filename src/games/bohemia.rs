//! Config von Arma und DayZ: `name = wert;`, `name[] = { … };` und verschachtelte `class Name { … };`.
//! Namen gelten ohne Rücksicht auf Groß- und Kleinschreibung. Listen und Zusammengesetztes bleiben stehen, wie sie sind.
use super::{format::{Place, broken, composed, forbidden, newline, splice}, tree::literal};
use crate::error::Result;
use std::ops::Range;

const MAX_DEPTH: usize = 100;

/// `span` reicht vom Namen bis hinter das Semikolon.
struct Entry { name: String, span: Range<usize>, body: Body }
enum Body {
    /// In Anführungszeichen, die gehören zur Stelle dazu.
    Text(Range<usize>),
    /// Zahl oder Text ohne Anführungszeichen.
    Bare(Range<usize>),
    /// Liste oder Zusammengesetztes, nicht einstellbar.
    Other,
    /// `inner`: zwischen den Klammern.
    Class { inner: Range<usize>, entries: Vec<Entry> },
}

struct Parser<'a> { text: &'a str, i: usize }

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str { &self.text[self.i..] }
    fn eat(&mut self, s: &str) -> bool { let ok = self.rest().starts_with(s); if ok { self.i += s.len(); } ok }
    fn line_end(&self) -> usize { self.i + self.rest().find('\n').unwrap_or(self.rest().len()) }

    /// Leerraum und Kommentare, mit `lines` auch über das Zeilenende hinweg.
    fn space(&mut self, lines: bool) -> Result<()> {
        loop {
            let rest = self.rest();
            self.i += rest.len() - rest.trim_start_matches(|c: char| c.is_whitespace() && (lines || c != '\n')).len();
            if self.rest().starts_with("//") { self.i = self.line_end(); }
            else if self.eat("/*") { self.i += self.rest().find("*/").ok_or_else(broken)? + 2; }
            else { return Ok(()); }
        }
    }

    fn name(&mut self) -> Result<&'a str> {
        let rest = self.rest();
        let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        self.i += len;
        if len == 0 { Err(broken()) } else { Ok(&rest[..len]) }
    }

    /// Text in Anführungszeichen, darin steht `""` für eines. Ein `\` hat keine Bedeutung.
    fn string(&mut self) -> Result<()> {
        self.i += 1;
        loop {
            self.i += self.rest().find(['"', '\n']).ok_or_else(broken)?;
            if !self.eat("\"") { return Err(broken()); }
            if !self.eat("\"") { return Ok(()); }
        }
    }

    /// `{ … }` mit beliebigem Inhalt.
    fn braces(&mut self) -> Result<()> {
        let mut depth = 0usize;
        loop {
            self.space(true)?;
            match self.rest().chars().next().ok_or_else(broken)? {
                '"' => { self.string()?; continue; }
                '{' => depth += 1,
                '}' => depth = depth.checked_sub(1).ok_or_else(broken)?,
                c => { if depth == 0 { return Err(broken()); } self.i += c.len_utf8(); continue; }
            }
            self.i += 1;
            if depth == 0 { return Ok(()); }
        }
    }

    /// Einfacher Wert. Er endet am Semikolon, sonst mit der Zeile oder der Klasse.
    fn value(&mut self) -> Result<Body> {
        self.space(false)?;
        let start = self.i;
        let (mut end, mut strings, mut plain) = (start, 0, false);
        loop {
            self.space(false)?;
            match self.rest().chars().next() {
                None | Some(';' | '\n' | '}') => break,
                Some('{') => return Err(broken()),
                Some('"') => { self.string()?; strings += 1; }
                Some(c) => { self.i += c.len_utf8(); plain = true; }
            }
            end = self.i;
        }
        Ok(match (strings, plain) { (0, _) => Body::Bare(start..end), (1, false) => Body::Text(start..end), _ => Body::Other })
    }

    /// Einträge bis zum Ende der Datei oder der Klasse.
    fn entries(&mut self, depth: usize) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        loop {
            self.space(true)?;
            if self.eat(";") { continue; }
            if self.rest().is_empty() || self.rest().starts_with('}') { return Ok(out); }
            if self.eat("#") {
                // Anweisung an den Präprozessor, geht hinter `\` in der nächsten Zeile weiter
                loop { let end = self.line_end(); let more = self.rest()[..end - self.i].trim_end().ends_with('\\'); self.i = (end + 1).min(self.text.len()); if !more || self.rest().is_empty() { break; } }
                continue;
            }
            let start = self.i;
            let mut name = self.name()?;
            self.space(true)?;
            let class = name.eq_ignore_ascii_case("class");
            let body = if class {
                name = self.name()?;
                self.space(true)?;
                if self.eat(":") { self.space(true)?; self.name()?; self.space(true)?; }
                if self.eat(";") { continue; }
                if depth == MAX_DEPTH || !self.eat("{") { return Err(broken()); }
                let from = self.i;
                let entries = self.entries(depth + 1)?;
                let to = self.i;
                if !self.eat("}") { return Err(broken()); }
                Body::Class { inner: from..to, entries }
            } else if self.eat("[") {
                self.space(true)?;
                if !self.eat("]") { return Err(broken()); }
                self.space(true)?;
                if !self.eat("+=") && !self.eat("=") { return Err(broken()); }
                self.space(true)?;
                self.braces()?;
                Body::Other
            } else {
                if !self.eat("=") { return Err(broken()); }
                self.value()?
            };
            let end = self.i;
            self.space(false)?;
            if !self.eat(";") { self.i = end; }
            out.push(Entry { name: name.into(), span: start..self.i, body });
        }
    }
}

fn parse(text: &str) -> Result<Vec<Entry>> {
    let mut p = Parser { text, i: 0 };
    let entries = p.entries(0)?;
    if p.rest().is_empty() { Ok(entries) } else { Err(broken()) }
}

/// Alle Einträge zu einem Pfad. Doppelte sind im Spiel nicht vorgesehen, sie bekommen denselben Wert.
fn find<'a>(entries: &'a [Entry], path: &str, out: &mut Vec<&'a Entry>) {
    let (first, rest) = path.split_once('.').map_or((path, None), |(a, b)| (a, Some(b)));
    for e in entries.iter().filter(|e| e.name.eq_ignore_ascii_case(first)) {
        match (rest, &e.body) {
            (None, _) => out.push(e),
            (Some(rest), Body::Class { entries, .. }) => find(entries, rest, out),
            _ => {}
        }
    }
}

pub fn get(p: &Place, text: &str) -> Result<Option<String>> {
    let (root, mut all) = (parse(text)?, Vec::new());
    find(&root, p.name, &mut all);
    Ok(match all.last().map(|e| &e.body) {
        None | Some(Body::Other) => None,
        Some(Body::Text(at)) => Some(text[at.start + 1..at.end - 1].replace("\"\"", "\"")),
        Some(Body::Bare(at)) => Some(text[at.clone()].into()),
        Some(Body::Class { .. }) => return Err(broken()),
    })
}

fn quote(v: &str) -> String { format!("\"{}\"", v.replace('"', "\"\"")) }

/// Bis zum Zeilenende steht nur noch Leerraum oder ein Kommentar: Stelle des Zeilenendes.
fn free_until(text: &str, at: usize) -> Option<usize> {
    let p = Parser { text, i: at };
    let end = p.line_end();
    let rest = text[at..end].trim();
    (rest.is_empty() || rest.starts_with("//")).then(|| at + text[at..end].trim_end().len())
}
/// Einrückung, wenn vor der Stelle nichts anderes in der Zeile steht.
fn indent(text: &str, at: usize) -> Option<&str> { Some(&text[text[..at].rfind('\n').map_or(0, |i| i + 1)..at]).filter(|l| l.trim().is_empty()) }

pub fn set(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    let (root, mut all) = (parse(text)?, Vec::new());
    find(&root, p.name, &mut all);
    if all.iter().any(|e| matches!(e.body, Body::Other | Body::Class { .. })) { return Err(composed()); }
    let Some(v) = value else {
        return Ok(splice(text, all.iter().map(|e| (match (indent(text, e.span.start), free_until(text, e.span.end)) {
            // Allein in der Zeile: mitsamt Kommentar dahinter
            (Some(tab), Some(end)) => e.span.start - tab.len()..text[end..].find('\n').map_or(text.len(), |i| end + i + 1),
            _ => e.span.clone(),
        }, String::new())).collect()));
    };
    let bare = |v: &str| if literal(v) { v.to_owned() } else { quote(v) };
    if !all.is_empty() {
        return Ok(splice(text, all.iter().filter_map(|e| match &e.body {
            Body::Text(at) => Some((at.clone(), quote(v))),
            Body::Bare(at) => Some((at.clone(), bare(v))),
            _ => None,
        }).collect()));
    }

    // So weit in die Klassen hinein, wie es sie gibt, den Rest anlegen
    let (mut at, mut inner, mut start, mut rest) = (&root, None, 0, p.name);
    while let Some((first, more)) = rest.split_once('.') {
        let Some(e) = at.iter().rev().find(|e| e.name.eq_ignore_ascii_case(first)) else { break };
        let Body::Class { inner: i, entries } = &e.body else { return Err(broken()) };
        (at, inner, start, rest) = (entries, Some(i.clone()), e.span.start, more);
    }
    let nl = newline(text);
    // Einzelne Werte hinter den letzten einzelnen Wert, nicht hinter die Klassen
    let near = at.iter().rev().find(|e| !matches!(e.body, Body::Class { .. })).filter(|_| !rest.contains('.')).or(at.last());
    let tab = match (near, &inner) {
        (Some(e), _) => indent(text, e.span.start).unwrap_or_default().to_owned(),
        (None, Some(_)) => format!("{}    ", indent(text, start).unwrap_or_default()),
        (None, None) => String::new(),
    };
    let names: Vec<&str> = rest.split('.').collect();
    let (name, classes) = names.split_last().ok_or_else(broken)?;
    if names.iter().any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) { return Err(forbidden("Dieser Name")); }
    let mut item = format!("{tab}{}{name} = {};", "    ".repeat(classes.len()), if p.text { quote(v) } else { bare(v) });
    for (i, c) in classes.iter().enumerate().rev() {
        let t = format!("{tab}{}", "    ".repeat(i));
        item = format!("{t}class {c}{nl}{t}{{{nl}{item}{nl}{t}}};");
    }
    if let Some(e) = near {
        let after = free_until(text, e.span.end);
        let stop = if after.is_some() { "" } else { nl };
        let at = after.unwrap_or(e.span.end);
        return Ok(splice(text, vec![(at..at, format!("{nl}{item}{}", if at == text.len() { nl } else { stop }))]));
    }
    let Some(inner) = inner else {
        let gap = if text.is_empty() || text.ends_with('\n') { "" } else { nl };
        return Ok(format!("{text}{gap}{item}{nl}"));
    };
    let stop = if text[inner.start..].trim_start_matches([' ', '\t', '\r']).starts_with('\n') { String::new() } else { format!("{nl}{}", indent(text, start).unwrap_or_default()) };
    Ok(splice(text, vec![(inner.start..inner.start, format!("{nl}{item}{stop}"))]))
}
