//! JSON und Lua-Tabellen. Beide werden zu demselben Baum mit den Stellen im Text gelesen. Kommentare und ein Komma hinter
//! dem letzten Eintrag sind auch bei JSON erlaubt, manche Spiele schreiben beides.
use super::format::{Format, Place, broken, composed, newline, splice};
use crate::error::{Error, Result};
use std::ops::Range;

const MAX_DEPTH: usize = 100;

struct Node { span: Range<usize>, body: Body }
enum Body { Table { entries: Vec<Entry>, list: bool }, Text(String), /** Zahl, true, null … */ Bare, /** Aufruf oder Rechnung in Lua (`Vector3( 1, 2 )`), bleibt unangetastet */ Other }
struct Entry { key: String, start: usize, node: Node }

struct Parser<'a> { text: &'a str, i: usize, lua: bool }

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str { &self.text[self.i..] }
    fn peek(&self) -> Option<u8> { self.text.as_bytes().get(self.i).copied() }
    fn eat(&mut self, s: &str) -> bool { let ok = self.rest().starts_with(s); if ok { self.i += s.len(); } ok }
    fn need(&mut self, s: &str) -> Result<()> { self.space()?; if self.eat(s) { Ok(()) } else { Err(broken()) } }
    /// Bis hinter `end` springen.
    fn skip_to(&mut self, end: &str) -> Result<()> { self.i += self.rest().find(end).ok_or_else(broken)? + end.len(); Ok(()) }

    /// Leerraum und Kommentare.
    fn space(&mut self) -> Result<()> {
        loop {
            let rest = self.rest();
            self.i += rest.len() - rest.trim_start().len();
            if self.lua && self.eat("--") {
                if let Some(end) = self.long_open() { self.skip_to(&end)?; continue; }
            } else if self.lua || !self.eat("//") {
                if !self.lua && self.eat("/*") { self.skip_to("*/")?; continue; }
                return Ok(());
            }
            self.i += self.rest().find('\n').unwrap_or(self.rest().len());
        }
    }

    /// `[[` oder `[==[`: liefert das passende Ende.
    fn long_open(&mut self) -> Option<String> {
        let rest = self.rest().strip_prefix('[')?;
        let level = rest.bytes().take_while(|b| *b == b'=').count();
        rest[level..].strip_prefix('[')?;
        self.i += level + 2;
        Some(format!("]{}]", "=".repeat(level)))
    }

    fn string(&mut self) -> Result<String> {
        let (start, quote) = (self.i, self.peek().ok_or_else(broken)?);
        let b = self.text.as_bytes();
        self.i += 1;
        while *b.get(self.i).ok_or_else(broken)? != quote {
            if b[self.i] == b'\n' { return Err(broken()); }
            self.i += if b[self.i] == b'\\' { 2 } else { 1 };
        }
        self.i += 1;
        let raw = &self.text[start..self.i];
        if self.lua { Ok(lua_unescape(&raw[1..raw.len() - 1])) } else { serde_json::from_str(raw).map_err(|_| broken()) }
    }

    /// Name aus Buchstaben, Ziffern und `_`, bei Anweisungen auch mit Punkten.
    fn name(&mut self, dots: bool) -> Option<String> {
        let rest = self.rest();
        let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || dots && c == '.')).unwrap_or(rest.len());
        if len == 0 || rest.starts_with(|c: char| c.is_ascii_digit()) { return None; }
        self.i += len;
        Some(rest[..len].into())
    }

    fn value(&mut self, depth: usize) -> Result<Node> {
        self.space()?;
        let start = self.i;
        let body = match self.peek().ok_or_else(broken)? {
            b'{' => self.table(depth)?,
            b'[' if !self.lua => self.list(depth)?,
            _ if self.lua => self.expression()?,
            b'"' => Body::Text(self.string()?),
            _ => {
                let rest = self.rest();
                let mut len = rest.find([',', ';', '}', ']', '\n', '\r', ':', '"', '{', '(']).unwrap_or(rest.len());
                if rest[len..].starts_with(['"', '{', '(', ':']) { return Err(broken()); }
                len = rest[..len].find('/').unwrap_or(len);
                let word = rest[..len].trim_end();
                if word.is_empty() || word.contains(char::is_whitespace) { return Err(broken()); }
                self.i += word.len();
                Body::Bare
            }
        };
        Ok(Node { span: start..self.i, body })
    }

    /// Lua-Ausdruck. Er endet wie in Lua dort, wo hinter einem Wert nichts mehr kommt, was dazugehören kann. Einstellbar
    /// sind nur einzelne Texte, Zahlen, `true`, `false` und `nil`, der Rest wird nur überlesen.
    fn expression(&mut self) -> Result<Body> {
        let start = self.i;
        // Offene Klammern und Blöcke; `value`: zuletzt kam ein Wert, kein Rechenzeichen
        let (mut open, mut value, mut tokens, mut end) = (Vec::<&str>::new(), false, 0, start);
        let mut single = Body::Other;
        loop {
            self.space()?;
            let (at, rest) = (self.i, self.rest());
            let Some(c) = rest.chars().next() else { break };
            let (inside, next) = (!open.is_empty(), rest[c.len_utf8()..].chars().next());
            if c == '"' || c == '\'' {
                if value && !inside && !matches!(single, Body::Other) { break; }
                single = Body::Text(self.string()?);
                value = true;
            } else if let Some(close) = self.long_open() {
                let from = self.i;
                self.skip_to(&close)?;
                single = Body::Text(self.text[from..self.i - close.len()].into());
                value = true;
            } else if c.is_ascii_digit() || c == '.' && next.is_some_and(|n| n.is_ascii_digit()) {
                if value && !inside { break; }
                let b = rest.as_bytes();
                let hex = rest.starts_with("0x") || rest.starts_with("0X");
                self.i += (0..b.len()).find(|&i| !(b[i].is_ascii_alphanumeric() || b[i] == b'.' || i > 0 && matches!(b[i], b'+' | b'-') && if hex { matches!(b[i - 1], b'p' | b'P') } else { matches!(b[i - 1], b'e' | b'E') })).unwrap_or(b.len());
                // Ein Minus davor gehört zur Zahl
                if tokens == 1 && &self.text[start..end] == "-" { tokens = 0; }
                single = Body::Bare;
                value = true;
            } else if c.is_ascii_alphabetic() || c == '_' {
                let word = self.name(false).ok_or_else(broken)?;
                match word.as_str() {
                    "and" | "or" => { if !value && !inside { return Err(broken()); } value = false; }
                    _ if value && !inside => { self.i = at; break; }
                    "not" => {}
                    "function" => { open.push("end"); value = false; }
                    "if" | "do" if inside => open.push("end"),
                    "repeat" if inside => open.push("until"),
                    "end" | "until" => { if open.pop() != Some(word.as_str()) { return Err(broken()); } value = true; }
                    "true" | "false" | "nil" => { single = Body::Bare; value = true; }
                    _ => { single = Body::Other; value = true; }
                }
            } else if let Some(close) = match c { '(' => Some(")"), '[' => Some("]"), '{' => Some("}"), _ => None } {
                if c == '[' && !value && !inside { return Err(broken()); }
                open.push(close);
                self.i += 1;
                value = false;
            } else if matches!(c, ')' | ']' | '}') {
                if !inside { break; }
                if !open.pop().is_some_and(|o| o.starts_with(c)) { return Err(broken()); }
                self.i += 1;
                value = true;
            } else if inside && matches!(c, ',' | ';' | '=') || matches!(c, '.' | ':' | '+' | '-' | '*' | '/' | '%' | '^' | '#' | '&' | '|' | '<' | '>' | '~') || rest.starts_with("==") {
                self.i += if rest.starts_with("...") { 3 } else if matches!(rest.get(..2), Some("==" | "~=" | "<=" | ">=" | ".." | "//" | "<<" | ">>")) { 2 } else { 1 };
                value = rest.starts_with("...");
            } else if inside { return Err(broken()); } else { break; }
            tokens += 1;
            end = self.i;
        }
        if !open.is_empty() || !value { return Err(broken()); }
        self.i = end;
        Ok(if tokens == 1 { single } else { Body::Other })
    }

    fn list(&mut self, depth: usize) -> Result<Body> {
        if depth == MAX_DEPTH { return Err(broken()); }
        self.i += 1;
        let mut entries = Vec::new();
        loop {
            self.space()?;
            if self.eat("]") { return Ok(Body::Table { entries, list: true }); }
            let start = self.i;
            let node = self.value(depth + 1)?;
            entries.push(Entry { key: entries.len().to_string(), start, node });
            self.space()?;
            if !self.eat(",") && self.peek() != Some(b']') { return Err(broken()); }
        }
    }

    fn table(&mut self, depth: usize) -> Result<Body> {
        if depth == MAX_DEPTH { return Err(broken()); }
        self.i += 1;
        let (mut entries, mut count) = (Vec::new(), 0);
        loop {
            self.space()?;
            if self.eat("}") { return Ok(Body::Table { list: self.lua && count > 0 && count == entries.len(), entries }); }
            let start = self.i;
            let key = if !self.lua {
                if self.peek() != Some(b'"') { return Err(broken()); }
                let key = self.string()?;
                self.need(":")?;
                key
            } else if self.rest().starts_with('[') && !self.rest().starts_with("[[") && !self.rest().starts_with("[=") {
                self.i += 1;
                let node = self.value(depth + 1)?;
                self.need("]")?;
                self.need("=")?;
                match node.body { Body::Text(t) => t, _ => self.text[node.span].into() }
            } else {
                let name = self.name(false);
                self.space()?;
                match name {
                    Some(name) if !self.rest().starts_with("==") && self.eat("=") => name,
                    _ => { self.i = start; count += 1; count.to_string() }
                }
            };
            let node = self.value(depth + 1)?;
            entries.push(Entry { key, start, node });
            self.space()?;
            if !self.eat(",") && !(self.lua && self.eat(";")) && self.peek() != Some(b'}') { return Err(broken()); }
        }
    }

    /// Ganze Lua-Datei: Zuweisungen, oder `return { … }`, dann ist diese Tabelle die Wurzel.
    fn file(&mut self) -> Result<Node> {
        let mut entries = Vec::new();
        loop {
            self.space()?;
            if self.eat(";") { continue; }
            if self.rest().is_empty() { return Ok(Node { span: 0..self.text.len(), body: Body::Table { entries, list: false } }); }
            let start = self.i;
            let mut key = self.name(true).ok_or_else(broken)?;
            if key == "return" {
                let node = self.value(0)?;
                self.space()?;
                self.eat(";");
                self.space()?;
                return if matches!(node.body, Body::Table { .. }) && self.rest().is_empty() { Ok(node) } else { Err(broken()) };
            }
            if key == "local" { self.space()?; key = self.name(false).ok_or_else(broken)?; }
            self.need("=")?;
            let node = self.value(0)?;
            entries.push(Entry { key, start, node });
        }
    }
}

fn lua_unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        if b[i] != b'\\' || i + 1 == b.len() { out.push(b[i]); i += 1; continue; }
        i += 1;
        let digits = b[i..].iter().take(3).take_while(|c| c.is_ascii_digit()).count();
        if let Some(n) = (digits > 0).then(|| s[i..i + digits].parse::<u8>().ok()).flatten() { out.push(n); i += digits; continue; }
        out.push(match b[i] { b'n' => b'\n', b't' => b'\t', b'r' => b'\r', c => c });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse(p: &Place, text: &str) -> Result<Node> {
    let mut x = Parser { text, i: 0, lua: p.format == Format::Lua };
    if x.lua { return x.file(); }
    x.space()?;
    let node = x.value(0)?;
    x.space()?;
    if x.rest().is_empty() && matches!(node.body, Body::Table { .. }) { Ok(node) } else { Err(broken()) }
}

/// Weg zum Wert (Wurzel zuerst, zu jeder Tabelle der Platz des Eintrags), oder wie weit er führt und was davon fehlt.
enum Found<'a> { Value(Vec<(&'a Node, usize)>), Missing(&'a Node, &'a str) }

fn find<'a>(node: &'a Node, path: &'a str, mut way: Vec<(&'a Node, usize)>) -> Result<Found<'a>> {
    let Body::Table { entries, .. } = &node.body else { return Err(broken()) };
    // Ein Name darf selbst Punkte enthalten, deshalb zuerst der ganze Rest. Bei doppelten gilt der letzte
    if let Some(i) = entries.iter().rposition(|e| e.key == path) { way.push((node, i)); return Ok(Found::Value(way)); }
    let inner = entries.iter().enumerate().rev().find_map(|(i, e)| Some((i, e, path.strip_prefix(&e.key)?.strip_prefix('.')?)));
    let Some((i, e, rest)) = inner else { return Ok(Found::Missing(node, path)) };
    way.push((node, i));
    // Was ein Aufruf ergibt, weiß nur das Spiel
    if matches!(e.node.body, Body::Other) { return Ok(Found::Value(way)); }
    find(&e.node, rest, way)
}

fn entry<'a>(way: &[(&'a Node, usize)]) -> Option<(&'a [Entry], usize)> {
    let (node, i) = *way.last()?;
    if let Body::Table { entries, .. } = &node.body { Some((entries, i)) } else { None }
}

pub fn get(p: &Place, text: &str) -> Result<Option<String>> {
    if text.trim().is_empty() { return Ok(None); }
    let root = parse(p, text)?;
    let Found::Value(way) = find(&root, p.name, Vec::new())? else { return Ok(None) };
    let Some((entries, i)) = entry(&way) else { return Ok(None) };
    let node = &entries[i].node;
    Ok(match &node.body {
        Body::Text(t) => Some(t.clone()),
        Body::Bare => Some(text[node.span.clone()].to_owned()).filter(|v| v != "null" && v != "nil"),
        Body::Other => None,
        Body::Table { .. } => return Err(broken()),
    })
}

/// Zahl nach den Regeln von JSON, `true` oder `false`.
pub fn literal(v: &str) -> bool { matches!(v, "true" | "false") || serde_json::from_str::<serde_json::Number>(v).is_ok() }

/// Mehr gleichnamige Einträge entfernt `set` nicht. Jeder kostet einen ganzen Durchgang.
const MAX_DOUBLE: usize = 100;

pub fn set(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    let mut new = set_one(p, text, value)?;
    if value.is_some() { return Ok(new); }
    // Doppelte Einträge ebenfalls. Nicht rekursiv: Eine präparierte Datei brächte sonst den Stapel zum Überlaufen
    for _ in 0..MAX_DOUBLE {
        if get(p, &new)?.is_none() { return Ok(new); }
        new = set_one(p, &new, None)?;
    }
    Err(broken())
}

fn set_one(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    let lua = p.format == Format::Lua;
    let text = if text.trim().is_empty() && !lua { "{\n}\n" } else { text };
    let quote = |v: &str| if lua { format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")) } else { serde_json::Value::from(v).to_string() };
    let fresh = |v: &str| if p.text || !literal(v) { quote(v) } else { v.to_owned() };
    let root = parse(p, text)?;
    match (find(&root, p.name, Vec::new())?, value) {
        (Found::Value(way), Some(v)) => {
            let (entries, i) = entry(&way).ok_or_else(broken)?;
            let node = &entries[i].node;
            let new = match &node.body {
                Body::Text(_) => quote(v),
                Body::Bare if matches!(&text[node.span.clone()], "null" | "nil") => fresh(v),
                Body::Bare => if literal(v) { v.into() } else { quote(v) },
                Body::Other => return Err(composed()),
                Body::Table { .. } => return Err(broken()),
            };
            Ok(splice(text, vec![(node.span.clone(), new)]))
        }
        (Found::Value(way), None) => {
            let (entries, i) = entry(&way).ok_or_else(broken)?;
            let (table, _) = way[way.len() - 1];
            if matches!(table.body, Body::Table { list: true, .. }) { return Err(broken()); }
            // Mit dem Komma davor, beim ersten Eintrag mit dem dahinter. In einer Lua-Datei ohne Tabelle trennt nichts
            let (e, statement) = (&entries[i], lua && table.span == (0..text.len()));
            let next = entries.get(i + 1).map_or(e.node.span.end, |n| n.start);
            let cut = if statement || i == 0 { e.start..next } else { entries[i - 1].node.span.end..e.node.span.end };
            // Kommentare dazwischen sollen stehen bleiben
            if text[cut.clone()].contains(if lua { "--" } else { "/" }) && !text[e.start..e.node.span.end].contains(if lua { "--" } else { "/" }) {
                return Err(super::format::forbidden("Entfernen"));
            }
            Ok(splice(text, vec![(cut, String::new())]))
        }
        (Found::Missing(..), None) => Ok(text.into()),
        (Found::Missing(table, rest), Some(v)) => {
            let Body::Table { entries, list } = &table.body else { return Err(broken()) };
            if *list { return Err(Error::bad("Diesen Listenplatz gibt es in der Datei noch nicht")); }
            let mut item = fresh(v);
            for (i, key) in rest.rsplit('.').enumerate() {
                if i > 0 { item = format!("{{ {item} }}"); }
                let plain = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                item = match (lua, plain) { (false, _) => format!("{}: {item}", quote(key)), (true, true) => format!("{key} = {item}"), (true, false) => format!("[{}] = {item}", quote(key)) };
            }
            let nl = newline(text);
            if lua && table.span == (0..text.len()) {
                let gap = if text.is_empty() || text.ends_with('\n') { "" } else { nl };
                return Ok(format!("{text}{gap}{item}{nl}"));
            }
            let Some(last) = entries.last() else {
                let at = table.span.start + 1;
                return Ok(splice(text, vec![(at..at, format!("{nl}  {item}"))]));
            };
            // Einrückung wie beim letzten Eintrag, wenn der eine eigene Zeile hat
            let line = &text[text[..last.start].rfind('\n').map_or(0, |i| i + 1)..last.start];
            let gap = if line.trim().is_empty() && last.start > line.len() { format!("{nl}{line}") } else { " ".into() };
            let mut x = Parser { text, i: last.node.span.end, lua };
            x.space()?;
            let (at, item) = if x.eat(",") || lua && x.eat(";") { (x.i, format!("{gap}{item},")) } else { (last.node.span.end, format!(",{gap}{item}")) };
            Ok(splice(text, vec![(at..at, item)]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_double_entries() {
        let p = Place { format: Format::Json, name: "a", section: None, unreal: false, text: false };
        let file = |n: usize| format!("{{{}\"b\":2}}", "\"a\":1,".repeat(n));
        assert_eq!(set(&p, &file(50), None).unwrap(), "{\"b\":2}");
        assert!(set(&p, &file(500), None).is_err());
    }
}
