//! XML: `<property name="…" value="…"/>` und Werte an einem Pfad `A/B` oder `A/B@attribut`.
use super::format::{Format, Place, broken, newline, splice};
use crate::error::Result;
use std::ops::Range;

#[derive(Debug)]
struct Element {
    name: String,
    parent: Option<usize>,
    /// Öffnendes Element samt `<` und `>`.
    open: Range<usize>,
    /// `<A/>`
    empty: bool,
    /// Schließendes Element, bei `<A/>` leer am Ende.
    close: Range<usize>,
    /// Name und Stelle des Werts ohne Anführungszeichen.
    attrs: Vec<(String, Range<usize>)>,
    children: bool,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&Range<usize>> { self.attrs.iter().find(|a| a.0 == name).map(|a| &a.1) }
}

fn parse(text: &str) -> Result<Vec<Element>> {
    let (mut all, mut stack, mut i) = (Vec::<Element>::new(), Vec::<usize>::new(), 0);
    let name_end = |from: usize| text[from..].find(|c: char| c.is_whitespace() || matches!(c, '>' | '/' | '=' | '<' | '"' | '\'')).map(|n| from + n).filter(|end| *end > from).ok_or_else(broken);
    let skip = |from: usize, end: &str| text[from..].find(end).map(|n| from + n + end.len()).ok_or_else(broken);
    while let Some(n) = text[i..].find('<') {
        let start = i + n;
        let rest = &text[start..];
        if rest.starts_with("<!--") { i = skip(start + 4, "-->")?; continue; }
        if rest.starts_with("<![CDATA[") { i = skip(start, "]]>")?; continue; }
        if rest.starts_with("<?") { i = skip(start, "?>")?; continue; }
        if rest.starts_with("<!") {
            let end = skip(start, ">")?;
            i = if text[start..end].contains('[') { let inner = skip(start, "]")?; skip(inner, ">")? } else { end };
            continue;
        }
        if rest.starts_with("</") {
            let end = name_end(start + 2)?;
            let open = stack.pop().ok_or_else(broken)?;
            i = skip(end, ">")?;
            if all[open].name != text[start + 2..end] || !text[end..i - 1].trim().is_empty() { return Err(broken()); }
            all[open].close = start..i;
            continue;
        }
        let end = name_end(start + 1)?;
        let mut e = Element { name: text[start + 1..end].into(), parent: stack.last().copied(), open: start..end, empty: false, close: 0..0, attrs: Vec::new(), children: false };
        i = end;
        loop {
            i += text[i..].len() - text[i..].trim_start().len();
            if text[i..].starts_with('>') { i += 1; break; }
            if text[i..].starts_with("/>") { i += 2; e.empty = true; break; }
            let end = name_end(i)?;
            let after = text[end..].trim_start().strip_prefix('=').ok_or_else(broken)?.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\'')).ok_or_else(broken)?;
            let from = text.len() - after.len() + 1;
            let to = from + text[from..].find(quote).ok_or_else(broken)?;
            e.attrs.push((text[i..end].into(), from..to));
            i = to + 1;
        }
        (e.open, e.close) = (start..i, i..i);
        if let Some(p) = e.parent { all[p].children = true; }
        if !e.empty { stack.push(all.len()); }
        all.push(e);
    }
    if stack.is_empty() { Ok(all) } else { Err(broken()) }
}

fn decode(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let found = rest.find(';').filter(|e| *e < 12).and_then(|e| {
            let c = match &rest[1..e] {
                "lt" => '<', "gt" => '>', "amp" => '&', "quot" => '"', "apos" => '\'',
                n => { let n = n.strip_prefix('#')?; char::from_u32(match n.strip_prefix(['x', 'X']) { Some(h) => u32::from_str_radix(h, 16).ok()?, None => n.parse().ok()? })? }
            };
            Some((c, e + 1))
        });
        let (c, len) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out + rest
}

fn encode(v: &str) -> String { v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;") }

/// Text eines Elements ohne Unterelemente.
fn content(s: &str) -> Result<String> {
    let (mut out, mut rest) = (String::new(), s.trim());
    while let Some(i) = rest.find("<!") {
        out += &decode(&rest[..i]);
        let (open, end) = if rest[i..].starts_with("<!--") { (4, "-->") } else { (9, "]]>") };
        let inner = rest.get(i + open..).ok_or_else(broken)?;
        let len = inner.find(end).ok_or_else(broken)?;
        if open == 9 { out += &inner[..len]; }
        rest = &inner[len + 3..];
    }
    Ok(out + &decode(rest))
}

fn properties<'a>(all: &'a [Element], text: &'a str) -> impl Iterator<Item = (&'a Element, String)> {
    all.iter().filter(|e| e.name == "property").filter_map(|e| Some((e, decode(&text[e.attr("name")?.clone()]))))
}

/// Element am Pfad, oder das tiefste vorhandene und die fehlenden Teile.
fn walk<'a>(all: &'a [Element], path: &'a str) -> (Option<usize>, Vec<&'a str>) {
    let mut parts: Vec<&str> = path.split('/').collect();
    let mut at = None;
    while let Some(part) = parts.first() {
        let Some(next) = all.iter().position(|e| e.parent == at && e.name == *part) else { break };
        at = Some(next);
        parts.remove(0);
    }
    (at, parts)
}

fn split(name: &str) -> (&str, Option<&str>) { name.rsplit_once('@').map_or((name, None), |(p, a)| (p, Some(a))) }

pub fn get(p: &Place, text: &str) -> Result<Option<String>> {
    let all = parse(text)?;
    if p.format == Format::XmlProperty {
        return Ok(properties(&all, text).filter(|x| x.1 == p.name).last().and_then(|(e, _)| e.attr("value")).map(|v| decode(&text[v.clone()])));
    }
    let (path, attr) = split(p.name);
    let (Some(i), missing) = walk(&all, path) else { return Ok(None) };
    if !missing.is_empty() { return Ok(None); }
    let e = &all[i];
    if let Some(attr) = attr { return Ok(e.attr(attr).map(|v| decode(&text[v.clone()]))); }
    if e.children { return Err(broken()); }
    if e.empty { return Ok(Some(String::new())); }
    content(&text[e.open.end..e.close.start]).map(Some)
}

/// Neues Unterelement ans Ende von `parent`, eingerückt wie `like`.
fn append(text: &str, parent: &Element, like: Option<&Element>, item: &str) -> String {
    if parent.empty { return splice(text, vec![(parent.open.end - 2..parent.open.end, format!(">{item}</{}>", parent.name))]); }
    let indent = |at: usize| { let line = &text[text[..at].rfind('\n').map_or(0, |i| i + 1)..at]; line.trim().is_empty().then_some(line) };
    match (like.and_then(|l| indent(l.open.start)), indent(parent.close.start)) {
        (Some(own), Some(close)) => { let at = parent.close.start - close.len(); splice(text, vec![(at..at, format!("{own}{item}{}", newline(text)))]) }
        _ => splice(text, vec![(parent.close.start..parent.close.start, item.into())]),
    }
}

/// Element samt seiner Zeile entfernen, wenn es dort allein steht.
fn cut(text: &str, e: &Element) -> (Range<usize>, String) {
    let start = text[..e.open.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[e.close.end..].find('\n').map_or(text.len(), |i| e.close.end + i + 1);
    let alone = text[start..e.open.start].trim().is_empty() && text[e.close.end..end].trim().is_empty();
    (if alone { start..end } else { e.open.start..e.close.end }, String::new())
}

/// Attribut hinten in das öffnende Element.
fn add_attr(e: &Element, name: &str, v: &str) -> (Range<usize>, String) {
    let at = e.attrs.last().map_or(e.open.start + 1 + e.name.len(), |a| a.1.end + 1);
    (at..at, format!(" {name}=\"{v}\""))
}

pub fn set(p: &Place, text: &str, value: Option<&str>) -> Result<String> {
    let (all, v) = (parse(text)?, value.map(encode));
    if p.format == Format::XmlProperty {
        let mut hits = properties(&all, text).filter(|x| x.1 == p.name).map(|x| x.0).peekable();
        let Some(v) = v else { return Ok(splice(text, hits.map(|e| cut(text, e)).collect())) };
        if hits.peek().is_some() {
            return Ok(splice(text, hits.map(|e| e.attr("value").map_or_else(|| add_attr(e, "value", &v), |at| (at.clone(), v.clone()))).collect()));
        }
        let root = all.first().ok_or_else(super::not_yet)?;
        return Ok(append(text, root, properties(&all, text).next().map(|x| x.0), &format!("<property name=\"{}\" value=\"{v}\"/>", encode(p.name))));
    }
    let (path, attr) = split(p.name);
    let (at, missing) = walk(&all, path);
    let Some(v) = v else {
        let Some(e) = at.filter(|_| missing.is_empty()).map(|i| &all[i]) else { return Ok(text.into()) };
        return match attr.map(|a| e.attrs.iter().position(|x| x.0 == a)) {
            None => Ok(splice(text, vec![cut(text, e)])),
            Some(None) => Ok(text.into()),
            Some(Some(i)) => {
                let from = if i == 0 { e.open.start + 1 + e.name.len() } else { e.attrs[i - 1].1.end + 1 };
                Ok(splice(text, vec![(from..e.attrs[i].1.end + 1, String::new())]))
            }
        };
    };
    if let (Some(i), true) = (at, missing.is_empty()) {
        let e = &all[i];
        return Ok(splice(text, vec![match attr {
            Some(a) => e.attr(a).map_or_else(|| add_attr(e, a, &v), |at| (at.clone(), v.clone())),
            None if e.children => return Err(broken()),
            None if e.empty => (e.open.end - 2..e.open.end, format!(">{v}</{}>", e.name)),
            None => (e.open.end..e.close.start, v),
        }]));
    }
    let mut item = String::new();
    for (i, name) in missing.iter().rev().enumerate() {
        item = match attr { Some(a) if i == 0 => format!("<{name} {a}=\"{v}\"/>"), _ => format!("<{name}>{}</{name}>", if i == 0 { v.clone() } else { item }) };
    }
    match at {
        Some(i) => Ok(append(text, &all[i], all.iter().find(|e| e.parent == Some(i)), &item)),
        // Leere Datei: der Pfad beginnt mit der Wurzel
        None if all.is_empty() => { let nl = newline(text); Ok(if text.is_empty() { format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>{nl}{item}{nl}") } else { format!("{}{nl}{item}{nl}", text.trim_end()) }) }
        None => Err(broken()),
    }
}
