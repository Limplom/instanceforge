//! Einstellungen eines Steam-Servers aus seinen Config-Dateien und dem Startbefehl.
//!
//! Viele Spiele überschreiben ihre Datei beim Beenden. Änderungen am laufenden Server werden deshalb wie bei Minecraft
//! vorgemerkt und direkt vor dem nächsten Start eingetragen. Wer hier schreibt, hält `live.files`.
//!
//! Werte gehen hier immer in der Form der Schnittstelle um: `true`/`false` bei bool, leer heißt „nicht festgelegt“.
use super::{File, Game, NeedsMods, Setting, Type, cmd, format::{self, Text, is_control}, resolve_port};
use crate::{error::{Error, Result}, files::ServerDir, minecraft::properties::{Props, pending, set_pending}, model::ServerSpec};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, path::Path};

const MAX_FILE: u64 = 1 << 20;
/// So lang dürfen Texte sein, wenn die Einstellung nichts anderes sagt.
const MAX_TEXT: usize = 300;

/// Ein Feld der Einstellungen, wie es die Oberfläche erwartet.
#[derive(Debug, Serialize)]
pub struct Shown<'a> {
    pub key: &'a str,
    label: &'a str,
    group: &'a str,
    #[serde(rename = "type")]
    kind: Type,
    options: Value,
    custom: bool,
    /// `null`: nicht eingetragen.
    pub value: Option<String>,
    pub default: Option<String>,
    hint: &'a str,
    pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    mods: Option<NeedsMods>,
}

/// Fehler mit einem Hinweis davor, worum es geht.
fn about(what: &str) -> impl Fn(Error) -> Error { move |e| match e { Error::User(code, msg) => Error::User(code, format!("{what}: {msg}")), e => e } }

impl File {
    /// Jetziger Inhalt, sonst der, mit dem die Datei anfängt.
    fn content(&self, dir: &ServerDir) -> Result<(Option<Vec<u8>>, Option<Text>)> {
        let read = || {
            let old = dir.read_opt(&self.path, MAX_FILE)?;
            let first = match (&old, &self.create, &self.create_from) {
                (Some(_), ..) => None,
                (None, Some(text), _) => Some(text.clone().into_bytes()),
                (None, None, Some(from)) => dir.read_opt(from, MAX_FILE)?,
                _ => None,
            };
            let text = old.as_ref().or(first.as_ref()).map(|d| Text::decode(d)).transpose()?;
            Ok((old, text))
        };
        read().map_err(about(&self.path))
    }
    fn write(&self, dir: &ServerDir, data: &[u8]) -> Result<()> {
        let write = || {
            if let Some((parent, _)) = self.path.rsplit_once('/') { dir.create_dir(parent)?; }
            dir.write(dir.resolve(&self.path)?, data)
        };
        write().map_err(about(&self.path))
    }
}

impl Setting {
    /// Heißt dieser Wert „nicht festgelegt“? Ein leerer Text ist ein Wert (kein Passwort), außer im Startbefehl.
    fn unset(&self, v: &str) -> bool { v.is_empty() && !self.listed("") && (self.arg().is_some() || !matches!(self.kind, Type::Text | Type::Password)) }

    /// Schreibweise des Spiels in die der Schnittstelle übersetzen.
    pub fn show(&self, raw: &str) -> Option<String> {
        let number = || raw.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        Some(match self.kind {
            Type::Bool => {
                let is = |own: &Option<String>, usual: &[&str]| own.as_ref().is_some_and(|o| o.eq_ignore_ascii_case(raw)) || self.on.is_none() && self.off.is_none() && usual.iter().any(|u| u.eq_ignore_ascii_case(raw));
                if is(&self.on, &["true", "1", "yes", "on"]) { "true".into() } else if is(&self.off, &["false", "0", "no", "off"]) { "false".into() } else { return None }
            }
            Type::Int => number().filter(|n| n.fract() == 0.0 && n.abs() < 1e15).map_or_else(|| raw.into(), |n| format!("{n:.0}")),
            Type::Float => number().map_or_else(|| raw.into(), |n| n.to_string()),
            Type::Select => self.options.iter().find(|o| o.0 == raw).or_else(|| self.options.iter().find(|o| o.0.eq_ignore_ascii_case(raw))).map_or(raw, |o| &o.0).into(),
            _ => raw.into(),
        })
    }

    /// Und zurück. `old`: was bisher dasteht; ohne eigene Angabe bleibt dessen Art (`True`, `1`).
    pub fn store(&self, v: &str, old: Option<&str>) -> String {
        if self.kind != Type::Bool { return v.into(); }
        let on = v == "true";
        if let Some(own) = if on { &self.on } else { &self.off } { return own.clone(); }
        match old { Some("True" | "False") => if on { "True" } else { "False" }, Some("1" | "0") => if on { "1" } else { "0" }, _ => v }.into()
    }

    pub fn check(&self, v: &Value) -> Result<String> {
        let v = match v { Value::String(s) => s.clone(), v => v.to_string() };
        let v = if self.kind == Type::Password { v } else { v.trim().to_owned() };
        let range = |n: f64| self.min.is_none_or(|m| n >= m) && self.max.is_none_or(|m| n <= m);
        let digits = |s: &str| (1..=15).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
        let unsigned = v.strip_prefix('-').unwrap_or(&v);
        let most = self.max.filter(|_| self.kind == Type::Text).map_or(MAX_TEXT, |m| m as usize);
        let text = v.chars().count() <= most && !v.contains(is_control);
        if self.kind != Type::Bool && self.unset(&v) { return Ok(v); }
        let ok = match self.kind {
            Type::Bool => (v == "true" || v == "false").then(|| v.clone()),
            Type::Int => v.parse::<i64>().ok().filter(|n| digits(unsigned) && range(*n as f64)).map(|n| n.to_string()),
            Type::Float => {
                let (whole, part) = unsigned.split_once('.').unwrap_or((unsigned, "0"));
                v.parse::<f64>().ok().filter(|n| digits(whole) && digits(part) && range(*n)).map(|n| n.to_string())
            }
            Type::Select => (self.listed(&v) || self.custom && text).then(|| v.clone()),
            Type::Text => text.then(|| v.clone()),
            Type::Password => {
                if v.trim() != v { return Err(Error::bad(format!("{}: kein Leerzeichen am Anfang oder Ende", self.label))); }
                text.then(|| v.clone())
            }
        };
        ok.ok_or_else(|| Error::bad(match (self.kind, self.min, self.max) {
            (Type::Int | Type::Float, min, max) => {
                let kind = if self.kind == Type::Int { "ganze Zahl" } else { "Zahl (mit Punkt)" };
                let range = match (min, max) { (Some(a), Some(b)) => format!(" von {a} bis {b}"), (Some(a), None) => format!(" ab {a}"), (None, Some(b)) => format!(" bis {b}"), _ => String::new() };
                format!("{}: {kind}{range}", self.label)
            }
            (Type::Text | Type::Password, ..) => format!("{}: höchstens {most} Zeichen, ohne Zeilenumbruch", self.label),
            _ => format!("{}: ungültiger Wert", self.label),
        }))
    }

    /// Verlangt dieser geprüfte Wert das Recht `mods`?
    pub fn needs_mods(&self, v: &str) -> bool {
        match self.mods {
            None => false,
            Some(NeedsMods::Always) => true,
            Some(NeedsMods::Own) => !self.unset(v) && !self.listed(v),
            // TF2 nimmt auch `cp_name.ugc123`, Pavlov `UGC123`
            Some(NeedsMods::Workshop) => { let v = v.to_lowercase(); v.contains("workshop") || v.contains("ugc") }
        }
    }

    pub fn read_cmd(&self, arg: &str, cmd: &str) -> Result<Option<String>> {
        if self.is_flag() { return Ok(Some(cmd::has_flag(cmd, arg)?.to_string())); }
        Ok(cmd::get(cmd, arg)?.and_then(|raw| self.show(&raw)))
    }
    fn read_file(&self, file: &File, text: &Text) -> Result<Option<String>> { Ok(format::get(&self.at(file), &text.text)?.and_then(|raw| self.show(&raw))) }

    /// Wert über `set` eintragen, das bei `None` entfernt. Geht Entfernen nicht, gilt der Standardwert.
    fn put(&self, v: &str, old: Option<String>, set: impl Fn(Option<&str>) -> Result<String>) -> Result<String> {
        if !self.unset(v) { return set(Some(&self.store(v, old.as_deref()))); }
        set(None).or_else(|e| match &self.default { Some(d) => set(Some(d)), None => { tracing::debug!("{}: {e}", self.key); Err(Error::bad("lässt sich nicht leeren, bitte einen Wert angeben")) } })
    }
}

/// Jetzige Werte aller Einstellungen, ohne Vormerkungen.
fn read<'a>(dir: &ServerDir, spec: &ServerSpec, game: &'a Game) -> Result<BTreeMap<&'a str, Option<String>>> {
    let mut texts = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in game.settings.iter().filter(|s| s.port.is_none()) {
        if let Some(arg) = s.arg() {
            // Ein Startbefehl, den das Panel nicht versteht, lässt sich hier nur nicht ändern
            if let Ok(v) = s.read_cmd(arg, spec.cmd.as_deref().unwrap_or_default()) { out.insert(s.key.as_str(), v); }
            continue;
        }
        let Some(file) = game.files.get(&s.place) else { continue };
        if !texts.contains_key(&s.place) { texts.insert(&s.place, file.content(dir)?.1); }
        let value = match &texts[&s.place] { Some(t) => s.read_file(file, t).map_err(about(&file.path))?, None => None };
        out.insert(s.key.as_str(), value);
    }
    Ok(out)
}

/// Einstellungen für die Oberfläche.
pub fn config<'a>(dir: &ServerDir, store: &Path, spec: &ServerSpec, game: &'a Game) -> Result<Vec<Shown<'a>>> {
    let (now, wait) = (read(dir, spec, game)?, pending(store)?);
    Ok(game.settings.iter().filter_map(|s| {
        let current = now.get(s.key.as_str())?;
        let limit = |n: Option<f64>| n.map_or(Value::Null, |n| if n.fract() == 0.0 { json!(n as i64) } else { json!(n) });
        let options = match s.kind {
            Type::Select => json!(s.options),
            Type::Int | Type::Float => json!([limit(s.min), limit(s.max)]),
            Type::Text if s.max.is_some() => json!([null, limit(s.max)]),
            kind => json!(kind),
        };
        let value = match wait.get(&s.key) { Some(v) => Some(v.clone()).filter(|v| !s.unset(v)), None => current.clone() };
        Some(Shown {
            key: &s.key, label: &s.label, group: &s.group, kind: s.kind, options, custom: s.custom, value,
            default: s.default.as_deref().and_then(|d| s.show(d)), hint: &s.hint, pending: wait.contains_key(&s.key), mods: s.mods,
        })
    }).collect())
}

/// Eingaben prüfen, ohne etwas zu ändern. Was schon so dasteht, fällt weg, auch wenn es heute nicht mehr erlaubt wäre.
/// `mods`: Der Benutzer hat das Recht dazu. Ohne lehnt ein einziger Wert, der es verlangt, die ganze Anfrage ab.
pub fn check(dir: &ServerDir, store: &Path, spec: &ServerSpec, game: Option<&Game>, input: &Map<String, Value>, mods: bool) -> Result<Props> {
    let shown = game.map(|g| config(dir, store, spec, g)).transpose()?.unwrap_or_default();
    let mut out = Props::new();
    for (key, v) in input {
        let now = shown.iter().find(|s| s.key == key).ok_or_else(|| Error::bad(format!("Unbekannte Einstellung: {key}")))?;
        let s = game.and_then(|g| g.setting(key)).ok_or_else(|| Error::bad(format!("Unbekannte Einstellung: {key}")))?;
        if v.as_str().is_some_and(|v| now.value.as_deref() == Some(v) || now.value.is_none() && s.unset(v)) { continue; }
        let v = s.check(v)?;
        if !mods && s.needs_mods(&v) { return Err(Error::forbidden(format!("{}: Dafür brauchst du das Recht „Mods und Plugins installieren“. Gespeichert wurde nichts", s.label))); }
        out.insert(key.clone(), v);
    }
    Ok(out)
}

/// Neue Inhalte der betroffenen Dateien und der neue Startbefehl. Geschrieben wird hier noch nichts.
fn plan<'a>(dir: &ServerDir, spec: &ServerSpec, game: &'a Game, values: &Props) -> Result<(Vec<(&'a File, Vec<u8>)>, String)> {
    let mut files = BTreeMap::new();
    let mut command = spec.cmd.clone().unwrap_or_default();
    for (key, v) in values {
        let Some(s) = game.setting(key) else { continue };
        let what = if s.label.is_empty() { &s.key } else { &s.label };
        if let Some(arg) = s.arg() {
            command = if s.is_flag() { cmd::set_flag(&command, arg, v == "true") } else {
                let old = cmd::get(&command, arg).map_err(about(what))?;
                s.put(v, old, |v| cmd::set(&command, arg, v, v.is_some_and(|v| s.listed(v))))
            }.map_err(about(what))?;
            continue;
        }
        let Some(file) = game.files.get(&s.place) else { continue };
        // Mehrere Einträge können dieselbe Datei meinen, dann gelten alle Änderungen demselben Text
        if !files.contains_key(&file.path) {
            let (old, text) = file.content(dir)?;
            if text.is_none() && file.create_from.is_some() { return Err(Error::bad("Die Spieldateien sind noch nicht geladen. Bitte zuerst installieren")); }
            files.insert(&file.path, (file, old, match text { Some(t) => t, None => Text::decode(b"")? }));
        }
        let Some((_, _, text)) = files.get_mut(&file.path) else { continue };
        let at = s.at(file);
        let old = format::get(&at, &text.text).map_err(about(&file.path))?;
        // Gleichwertig (`1.000000` und `1`): die Schreibweise der Datei bleibt
        if !s.unset(v) && old.as_deref().and_then(|o| s.show(o)).as_deref() == Some(v) { continue; }
        text.text = s.put(v, old, |v| format::set(&at, &text.text, v)).map_err(about(what))?;
    }
    let mut ready = Vec::new();
    for (file, old, text) in files.into_values() {
        let data = text.encode().map_err(about(&file.path))?;
        if old.as_ref() != Some(&data) { ready.push((file, data)); }
    }
    Ok((ready, command))
}

/// Alles oder nichts eintragen. Ändert auch `spec.cmd`, das speichert der Aufrufer.
fn apply(dir: &ServerDir, spec: &mut ServerSpec, game: &Game, values: &Props) -> Result<()> {
    let (files, command) = plan(dir, spec, game, values)?;
    for (file, data) in files { file.write(dir, &data)?; }
    if spec.cmd.is_some() { spec.cmd = Some(command); }
    Ok(())
}

/// Gestoppter Server: Änderungen samt älterer Vormerkungen sofort eintragen.
pub fn save(dir: &ServerDir, spec: &mut ServerSpec, game: &Game, store: &Path, new: &Props) -> Result<()> {
    let mut all = pending(store)?;
    all.extend(new.clone());
    apply(dir, spec, game, &all)
}
/// Nach `save`, sobald auch der Startbefehl gespeichert ist.
pub fn saved(store: &Path) -> Result<()> { set_pending(store, &Props::new()) }

/// Server läuft oder arbeitet: für den nächsten Start vormerken. Rückgabe: Ist dafür ein Neustart nötig?
/// `loading`: Die Spieldateien kommen gerade erst. Was in eine noch fehlende Datei gehört, prüft dann erst der Start.
pub fn defer(dir: &ServerDir, store: &Path, spec: &ServerSpec, game: &Game, new: &Props, loading: bool) -> Result<bool> {
    let there = |k: &String| match game.setting(k).filter(|s| s.arg().is_none()).and_then(|s| game.files.get(&s.place)) {
        Some(file) => Ok::<_, Error>(file.content(dir)?.1.is_some()),
        None => Ok(true),
    };
    let mut known = new.clone();
    if loading { for k in new.keys() { if !there(k)? { known.remove(k); } } }
    // Was nicht geht, soll jetzt gemeldet werden, nicht erst beim Start
    plan(dir, spec, game, &known)?;
    let (now, mut wait) = (read(dir, spec, game)?, pending(store)?);
    wait.extend(new.clone());
    wait.retain(|k, v| now.get(k.as_str()).is_some_and(|now| match now { Some(now) => now != v, None => !game.setting(k).is_some_and(|s| s.unset(v)) }));
    set_pending(store, &wait)?;
    Ok(new.keys().any(|k| wait.contains_key(k)))
}

/// Hier merkt sich das Panel, welche Adresse es zuletzt selbst eingetragen hat.
const ADDRESS: &str = "adresse";
/// Adresse, mit der dieser Rechner nach außen spricht. Verbinden heißt bei UDP nur, den Weg nachzuschlagen: Es wird nichts gesendet.
fn own_address() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified()).map(|ip| ip.to_string())
}

/// Direkt vor jedem Start: fehlende Dateien anlegen, Ports und Vormerkungen eintragen. Klappt etwas nicht, startet der
/// Server trotzdem; Rückgabe sind die Meldungen dazu für die Konsole.
pub fn before_start(dir: &ServerDir, store: &Path, spec: &mut ServerSpec, game: &Game) -> Vec<String> {
    let mut trouble = Vec::new();
    for file in game.files.values().filter(|f| f.create.is_some() || f.create_from.is_some()) {
        let make = || match file.content(dir)? { (None, Some(text)) => file.write(dir, &text.encode()?), _ => Ok(()) };
        if let Err(e) = make() { trouble.push(crate::servers::public(&e)); }
    }
    let wait = pending(store).unwrap_or_default();
    let ports = game.settings.iter().filter_map(|s| Some((s.key.clone(), format!("{}{}", s.before, resolve_port(s.port.as_ref()?, spec.port)?))));
    let mut all: Props = wait.iter().map(|(k, v)| (k.clone(), v.clone())).chain(ports).collect();
    if game.settings.iter().any(|s| s.address) && let Some(ip) = own_address() {
        let (now, last) = (read(dir, spec, game).unwrap_or_default(), std::fs::read_to_string(store.join(ADDRESS)).unwrap_or_default());
        for s in game.settings.iter().filter(|s| s.address) {
            let now = all.get(&s.key).cloned().or_else(|| now.get(s.key.as_str()).cloned().flatten()).unwrap_or_default();
            if now.is_empty() || now == last { all.insert(s.key.clone(), ip.clone()); }
        }
        if ip != last && let Err(e) = std::fs::create_dir_all(store).and_then(|()| std::fs::write(store.join(ADDRESS), &ip)) { tracing::warn!("{e}"); }
    }
    let mut left = Props::new();
    if apply(dir, spec, game, &all).is_err() {
        // Einzeln, damit nur wegfällt, was wirklich nicht geht
        for (k, v) in all {
            if let Err(e) = apply(dir, spec, game, &[(k.clone(), v.clone())].into()) {
                trouble.push(crate::servers::public(&e));
                if wait.contains_key(&k) { left.insert(k, v); }
            }
        }
    }
    if left != wait && let Err(e) = set_pending(store, &left) { trouble.push(crate::servers::public(&e)); }
    trouble
}

/// Protokolltext zu einer Änderung. Passwörter und Unbekanntes erscheinen ohne Wert.
pub fn describe(game: Option<&Game>, now: &[Shown], input: &Map<String, Value>) -> String {
    let show = |s: &str| if s.is_empty() { "–".to_owned() } else { s.chars().take(MAX_TEXT).collect() };
    let parts: Vec<String> = input.iter().filter_map(|(key, v)| {
        let Some(s) = game.and_then(|g| g.setting(key)) else { return Some(format!("{}: unbekannt", show(key))) };
        if s.kind == Type::Password { return Some(format!("{key}: Passwort geändert")); }
        let old = now.iter().find(|n| n.key == key).and_then(|n| n.value.clone()).unwrap_or_default();
        let new = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        (old != new).then(|| format!("{key}: {} → {}", show(&old), show(&new)))
    }).collect();
    format!("Config geändert: {}", if parts.is_empty() { "nichts geändert".into() } else { parts.join(", ") })
}
