//! Spielbeschreibungen (`games/*.json`, Format in docs/GAMES.md): Einstellungen, Listen, Befehle und Spielerzahl der
//! Steam-Server. Spiele ohne Beschreibung laufen ohne all das.
pub mod api;
mod bohemia;
mod cmd;
mod format;
mod lines;
mod lists;
pub mod query;
mod settings;
mod tree;
mod xml;
#[cfg(test)]
mod tests;

pub use cmd::set_flag;
pub use settings::{before_start, config};

use crate::{error::Error, model::{Kind, ServerSpec, extra_ports}};
use format::{Format, Place};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;
use std::{collections::{BTreeMap, HashMap}, sync::LazyLock};

/// Vom Bau eingebettet: (Schlüssel, Inhalt).
const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/games.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checked { Real, Docs }

/// Inhalt einer Beschreibung. Erst nach `load` sind `extends` und `remove` abgearbeitet.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Game {
    extends: Option<String>,
    remove: Vec<String>,
    pub checked: Option<Checked>,
    sources: Vec<String>,
    files: BTreeMap<String, File>,
    settings: Vec<Setting>,
    query: Option<Query>,
    pub ports: Option<String>,
    pub saves: Option<String>,
    pub stop: Option<String>,
    /// Liest Befehle nur von einem Terminal.
    #[serde(default)]
    pub terminal: bool,
    /// Steam führt den Server nur als Windows-Paket, der Linux-Server steckt darin.
    #[serde(default)]
    pub windows_package: bool,
    /// Shell-Befehl direkt vor dem Start, für Reparaturen an den Spieldateien.
    pub prepare: Option<String>,
    pub mods: Option<Mods>,
    pub commands: Vec<Command>,
    lists: Vec<List>,
    pub notes: Vec<String>,
}

/// Woher das Panel Mods für dieses Spiel holt.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
pub enum Mods {
    /// `app`: App-ID des Spiels, zu der die Einträge gehören (nicht die des Servers).
    Workshop { app: u32, layout: Layout },
    Thunderstore { community: String },
    /// Plugins für Rust, geladen von Oxide.
    Umod,
}
/// Was mit geladenen Workshop-Einträgen passiert, damit der Server sie benutzt.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout { Gmod, Zomboid, Ark, Arma3, Dayz }
impl Layout {
    /// Steam gibt die Einträge nur einem Konto, dem das Spiel gehört.
    pub fn needs_account(self) -> bool { matches!(self, Self::Arma3 | Self::Dayz) }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File { path: String, format: Format, create: Option<String>, create_from: Option<String> }

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    port: String,
    #[serde(default)]
    kind: Protocol,
}
/// Womit der Server Auskunft gibt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protocol { #[default] A2s, Unreal2, Assetto, /** Minecraft Java */ Java, /** Minecraft Bedrock */ Nethernet }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command { label: String, cmd: String }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Id { Steamid64, Steamid, Name }

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    key: String, label: String, file: String, id: Id,
    /// Befehl, mit dem ein laufender Server die Liste neu liest.
    reload: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Type { Text, Password, Int, Float, Bool, Select }

/// Welche Werte einer Einstellung fremde Inhalte laden oder bestimmen, welche Mods laufen. Sie zu setzen verlangt zusätzlich
/// das Recht `mods`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NeedsMods {
    /// Jeder, auch leeren.
    Always,
    /// Alles, was nicht in `options` steht.
    Own,
    /// Verweise in den Workshop, z. B. `+map workshop/123`. Karten, die schon auf dem Server liegen, sind frei.
    Workshop,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    key: String,
    /// Fehlt bei Einstellungen mit `port`, die sieht niemand.
    #[serde(default)]
    label: String,
    #[serde(default = "general")]
    group: String,
    #[serde(rename = "type")]
    kind: Type,
    #[serde(rename = "in")]
    place: String,
    name: Option<String>,
    section: Option<String>,
    arg: Option<String>,
    #[serde(default, deserialize_with = "scalar")]
    default: Option<String>,
    #[serde(default)]
    hint: String,
    min: Option<f64>,
    max: Option<f64>,
    #[serde(default, deserialize_with = "pairs")]
    options: Vec<(String, String)>,
    #[serde(default)]
    custom: bool,
    #[serde(rename = "true", default, deserialize_with = "scalar")]
    on: Option<String>,
    #[serde(rename = "false", default, deserialize_with = "scalar")]
    off: Option<String>,
    /// `true` steht als `+0` da.
    #[serde(default, deserialize_with = "port")]
    port: Option<String>,
    /// Steht vor dem Port, z. B. `0.0.0.0:`.
    #[serde(default)]
    before: String,
    /// Solange hier niemand etwas anderes angibt, trägt das Panel die Adresse des Rechners ein.
    #[serde(default)]
    address: bool,
    mods: Option<NeedsMods>,
}

fn general() -> String { "Allgemein".into() }
fn plain(v: Value) -> Option<String> {
    match v { Value::String(s) => Some(s), Value::Number(n) => Some(n.to_string()), Value::Bool(b) => Some(b.to_string()), _ => None }
}
/// Text, Zahl oder Wahrheitswert.
fn scalar<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    plain(Value::deserialize(d)?).map(Some).ok_or_else(|| de::Error::custom("Text, Zahl oder true/false erwartet"))
}
fn pairs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
    Vec::<(Value, Value)>::deserialize(d)?.into_iter().map(|(a, b)| Some((plain(a)?, plain(b)?))).collect::<Option<_>>().ok_or_else(|| de::Error::custom("options: [[\"wert\", \"Anzeige\"], …]"))
}
fn port<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Bool(true) => Ok(Some("+0".into())),
        Value::String(s) => Ok(Some(s)),
        _ => Err(de::Error::custom("port: true oder z. B. \"+1\"")),
    }
}

impl Setting {
    /// Argument des Startbefehls, wenn die Einstellung dort steht.
    fn arg(&self) -> Option<&str> { if self.place == "cmd" { self.arg.as_deref() } else { None } }
    /// Argument ohne Wert, das dasteht oder nicht.
    fn is_flag(&self) -> bool { self.kind == Type::Bool && self.on.is_none() && self.off.is_none() && self.arg().is_some_and(|a| !a.ends_with('=') && !a.starts_with('@')) }
    fn listed(&self, v: &str) -> bool { self.options.iter().any(|o| o.0 == v) }
    fn at<'a>(&'a self, file: &File) -> Place<'a> {
        Place {
            format: file.format,
            name: self.name.as_deref().unwrap_or(&self.key),
            section: self.section.as_deref(),
            unreal: file.path.contains("/Config/") || self.section.as_deref().is_some_and(|s| s.starts_with("/Script/")),
            text: match self.kind {
                Type::Text | Type::Password => true,
                Type::Select => !self.options.iter().all(|o| o.0.parse::<f64>().is_ok() || matches!(o.0.as_str(), "true" | "false")),
                _ => false,
            },
        }
    }
}

impl Game {
    fn setting(&self, key: &str) -> Option<&Setting> { self.settings.iter().find(|s| s.key == key) }

    /// Diese Beschreibung über die Vorlage `base` legen.
    fn over(self, mut base: Game) -> Game {
        base.settings.retain(|s| !self.remove.contains(&s.key));
        base.files.extend(self.files);
        merge(&mut base.settings, self.settings, |s| s.key.clone());
        merge(&mut base.commands, self.commands, |c| c.label.clone());
        merge(&mut base.lists, self.lists, |l| l.key.clone());
        base.notes.extend(self.notes);
        base.sources.extend(self.sources);
        Game {
            extends: None, remove: Vec::new(), checked: self.checked.or(base.checked), query: self.query.or(base.query), ports: self.ports.or(base.ports),
            saves: self.saves.or(base.saves), stop: self.stop.or(base.stop), terminal: self.terminal || base.terminal, windows_package: self.windows_package || base.windows_package, prepare: self.prepare.or(base.prepare), mods: self.mods.or(base.mods), ..base
        }
    }
}

/// Anhängen; gleicher Schlüssel ersetzt an seiner alten Stelle.
fn merge<T>(all: &mut Vec<T>, new: Vec<T>, key: impl Fn(&T) -> String) {
    for item in new {
        match all.iter_mut().find(|x| key(x) == key(&item)) { Some(old) => *old = item, None => all.push(item) }
    }
}

const GROUPS: [&str; 5] = ["Allgemein", "Spielregeln", "Welt", "Leistung", "Netzwerk"];

/// Beschreibungen lesen und Vorlagen auflösen. Eine fehlerhafte fällt samt allen, die auf ihr aufbauen, weg.
fn load(raw: &[(String, String)]) -> (HashMap<String, Game>, Vec<String>) {
    let (mut games, mut errors) = (HashMap::new(), Vec::new());
    let mut parsed = HashMap::new();
    for (key, text) in raw {
        match serde_json::from_str::<Game>(text) { Ok(g) => { parsed.insert(key.clone(), g); } Err(e) => errors.push(format!("{key}: {e}")) }
    }
    for (key, game) in &parsed {
        if key.starts_with('_') { continue; }
        let mut game = game.clone();
        for _ in 0..5 {
            let Some(base) = game.extends.as_ref().and_then(|b| parsed.get(b)) else { break };
            let next = base.extends.clone();
            game = game.over(base.clone());
            game.extends = next;
        }
        if let Some(base) = &game.extends { errors.push(format!("{key}: Vorlage {base} fehlt oder führt im Kreis")); continue; }
        // Einstellungen der Vorlage und des Spiels nach Überschriften zusammenfassen
        let mut own: Vec<String> = GROUPS.map(Into::into).into();
        for s in &game.settings { if !own.contains(&s.group) { own.push(s.group.clone()); } }
        game.settings.sort_by_key(|s| own.iter().position(|g| *g == s.group));
        games.insert(key.clone(), game);
    }
    (games, errors)
}

/// Eingebettete Beschreibungen, beim Entwickeln dazu die aus `INSTANCEFORGE_GAMES` (für tests/run.py).
fn sources() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = EMBEDDED.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
    #[cfg(test)]
    all.extend(tests::EXAMPLES.map(|(k, v)| (k.into(), v.into())));
    if cfg!(debug_assertions) && let Ok(dir) = std::env::var("INSTANCEFORGE_GAMES") {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if let (Some(key), Ok(text)) = (path.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&path)) { all.push((key.into(), text)); }
        }
    }
    all
}

static GAMES: LazyLock<HashMap<String, Game>> = LazyLock::new(|| {
    let (games, errors) = load(&sources());
    for e in errors { tracing::error!("Spielbeschreibung {e}"); }
    games
});

/// Beschreibung zum Spiel eines Servers. Die Java Edition von Minecraft braucht keine.
pub fn of(spec: &ServerSpec) -> Option<&'static Game> { 
    match spec.kind { Kind::Steam => GAMES.get(&spec.game), Kind::Bedrock => GAMES.get("bedrock"), Kind::Pumpkin => GAMES.get("pumpkin"), _ => None }
}

/// Ports neben dem Hauptport, die das Panel dem Spiel vorgibt. Sie sind immer offen, auch wenn unter „Weitere Ports“ etwas anderes steht.
pub fn fixed_ports(spec: &ServerSpec) -> Vec<u16> {
    let mut all: Vec<u16> = of(spec).iter().flat_map(|g| &g.settings).filter_map(|s| resolve_port(s.port.as_ref()?, spec.port)).filter(|p| *p != spec.port).collect();
    all.sort_unstable();
    all.dedup();
    all
}
/// `+1` neben dem Hauptport, `27015` fest. `None`, wenn es keinen Hauptport gibt.
fn resolve_port(text: &str, base: u16) -> Option<u16> { extra_ports(text, base)?.first().copied() }

fn not_yet() -> Error { Error::bad("Diese Datei legt das Spiel erst beim ersten Start an. Bitte den Server einmal starten und stoppen") }
