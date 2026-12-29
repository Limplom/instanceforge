//! Verzeichnis eines Modpacks lesen: Modrinth, CurseForge, Prism Launcher, MultiMC und fertige Server-Packs. Alles darin ist fremder Inhalt.
use crate::{archive::{Archive, Limits}, error::{Error, Result}, fetch::Sum, minecraft::{label, versions::{neoforge_game, valid_version}}, model::Kind};
use serde_json::Value;
use std::collections::BTreeMap;

/// Mehr als jedes echte Pack hat.
const MAX_FILES: usize = 10_000;
const MAX_INDEX: u64 = 16 << 20;
const LIMITS: Limits = Limits { entries: 100_000, bytes: 16 << 30 };

#[derive(Debug)]
pub struct Index {
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub game: String,
    pub loader: String,
    pub files: Files,
    /// Ordner im Archiv, deren Inhalt in den Serverordner gehört. Spätere haben Vorrang.
    pub dirs: Vec<String>,
    /// Modrinth kennzeichnet, was auf Server gehört. Bei anderen Formaten muss das Panel selbst aussortieren.
    pub sorted: bool,
    /// Fertiger Serverordner. Den Loader richtet das Panel trotzdem selbst ein.
    pub server: bool,
}
#[derive(Debug)]
pub enum Files {
    Direct(Vec<PackFile>),
    /// Projekt und Datei, müssen erst nachgeschlagen werden.
    CurseForge(Vec<(u64, u64)>),
}
#[derive(Debug)]
pub struct PackFile { pub path: String, pub url: String, pub sum: Sum }

fn damaged() -> Error { Error::bad("Die Modpack-Datei ist beschädigt") }

/// Pfad einer Datei im Serverordner. Er darf nicht hinausführen; `\` gilt als Trenner.
pub fn clean_path(raw: &str) -> Result<String> {
    let path = raw.replace('\\', "/");
    let bad = path.len() > 500 || path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') || path.chars().any(char::is_control)
        || path.split('/').any(|p| matches!(p, "" | "." | ".."));
    if bad { Err(Error::bad(format!("Ungültiger Pfad im Modpack: {}", raw.chars().take(100).collect::<String>().escape_debug()))) } else { Ok(path) }
}

/// Modpack öffnen und prüfen, ob das Panel es ausführen kann. Blockiert.
pub fn open(file: std::fs::File) -> Result<(Archive, Index)> {
    let mut zip = Archive::open(file, LIMITS)?;
    let index = read(&mut zip)?;
    Ok((zip, index))
}

fn read(zip: &mut Archive) -> Result<Index> {
    let has = |zip: &Archive, name: &str| zip.names().any(|n| n == name);
    let mmc = zip.names().find(|n| n.rsplit('/').next() == Some("mmc-pack.json") && n.matches('/').count() < 2).map(str::to_owned);
    let root = root(zip);
    let at = |name: &str| format!("{root}{name}");
    let nested = |mut index: Index| { for d in &mut index.dirs { d.insert_str(0, &root); } index };
    if has(zip, &at("modrinth.index.json")) { return modrinth(&json(zip, &at("modrinth.index.json"))?).map(nested); }
    // Fertige Server liegen offen im Archiv, manche mit dem Verzeichnis für Spieler dabei
    let mods = zip.names().any(|n| n.strip_prefix(&root).is_some_and(|n| n.starts_with("mods/") && n.ends_with(".jar")));
    if has(zip, &at("manifest.json")) {
        let found = json(zip, &at("manifest.json")).and_then(|j| j["minecraft"].is_object().then(|| curseforge(&j)).transpose());
        let packed = |i: &Index| i.dirs.iter().any(|d| zip.names().any(|n| n.starts_with(&at(d))));
        match found {
            Ok(Some(index)) if mods && !packed(&index) => return Ok(index.into_server(root)),
            Ok(Some(index)) => return Ok(nested(index)),
            Err(e) if !mods => return Err(e),
            _ => {}
        }
    }
    if let Some(mmc) = mmc { return instance(zip, &mmc); }
    let script = |n: &str| [".sh", ".bat", ".ps1"].iter().any(|e| n.ends_with(e));
    let config = zip.names().any(|n| n.strip_prefix(&root).is_some_and(|n| n.starts_with("config/")));
    if mods || config && zip.names().any(|n| n.strip_prefix(&root).is_some_and(|n| !n.contains('/') && script(n))) { return server(zip, root, mods); }
    Err(Error::bad(if has(zip, "bin/modpack.jar") || has(zip, "bin/version.json") {
        "Das ist ein Technic-Modpack. Die sind fast immer für sehr alte Minecraft-Versionen, das Panel unterstützt erst ab 1.18"
    } else if ["fabric.mod.json", "META-INF/mods.toml", "META-INF/neoforge.mods.toml"].iter().any(|n| has(zip, n)) {
        "Das ist ein einzelner Mod, kein Modpack. Lade ihn beim Server unter „Dateien“ in den Ordner mods hoch"
    } else if has(zip, &at("level.dat")) {
        "Das ist eine Welt, kein Modpack"
    } else if has(zip, &at("pack.mcmeta")) {
        "Das ist ein Ressourcen- oder Datenpaket, kein Modpack"
    } else {
        "Unbekanntes Format. Unterstützt werden Modrinth (.mrpack), CurseForge (ZIP), Server-Packs (ZIP) und Exporte aus Prism Launcher oder MultiMC (ZIP)"
    }))
}

/// Oberordner, wenn das ganze Archiv in einem einzigen steckt, z. B. `Server-Files-1.1.0/`.
fn root(zip: &Archive) -> String {
    let mut tops = zip.names().map(|n| n.split_once('/').map(|n| n.0));
    match tops.next() {
        Some(Some(top)) if !["mods", "config", "overrides"].contains(&top) && tops.all(|t| t == Some(top)) => format!("{top}/"),
        _ => String::new(),
    }
}

fn json(zip: &mut Archive, name: &str) -> Result<Value> {
    serde_json::from_slice(&zip.read(name, MAX_INDEX)?.ok_or_else(damaged)?).map_err(|_| damaged())
}

fn modrinth(j: &Value) -> Result<Index> {
    let deps = &j["dependencies"];
    let files = j["files"].as_array().ok_or_else(damaged)?;
    if files.len() > MAX_FILES { return Err(Error::bad("Das Modpack hat zu viele Dateien")); }
    let files = files.iter().filter(|f| f["env"]["server"] != "unsupported").map(|f| Ok(PackFile {
        path: clean_path(f["path"].as_str().ok_or_else(damaged)?)?,
        url: f["downloads"][0].as_str().ok_or_else(damaged)?.to_owned(),
        sum: Sum::from_hashes(&f["hashes"])?,
    })).collect::<Result<_>>()?;
    let found = [("fabric", &deps["fabric-loader"]), ("forge", &deps["forge"]), ("neoforge", &deps["neoforge"]), ("quilt", &deps["quilt-loader"])];
    Index::new(&j["name"], &j["versionId"], &deps["minecraft"], find(&found), Files::Direct(files), vec!["overrides/".into(), "server-overrides/".into()], true)
}

fn curseforge(j: &Value) -> Result<Index> {
    let files = j["files"].as_array().ok_or_else(damaged)?;
    if files.len() > MAX_FILES { return Err(Error::bad("Das Modpack hat zu viele Dateien")); }
    let files = files.iter().filter(|f| f["required"] != false)
        .map(|f| f["projectID"].as_u64().zip(f["fileID"].as_u64()).ok_or_else(damaged)).collect::<Result<_>>()?;
    let loaders = j["minecraft"]["modLoaders"].as_array().ok_or_else(damaged)?;
    // z. B. `forge-47.2.0`
    let found = loaders.iter().find(|l| l["primary"] == true).or(loaders.first()).and_then(|l| l["id"].as_str()?.split_once('-'));
    let overrides = j["overrides"].as_str().map(|o| o.trim_matches('/')).filter(|o| !o.is_empty()).unwrap_or("overrides");
    Index::new(&j["name"], &j["version"], &j["minecraft"]["version"], found, Files::CurseForge(files), vec![format!("{overrides}/")], false)
}

/// Export einer ganzen Instanz: Die Mods liegen schon im Archiv.
fn instance(zip: &mut Archive, mmc: &str) -> Result<Index> {
    let root = mmc.trim_end_matches("mmc-pack.json").to_owned();
    let j = json(zip, mmc)?;
    let parts = j["components"].as_array().ok_or_else(damaged)?;
    let part = |uid: &str| parts.iter().find(|p| p["uid"] == uid).map_or(&Value::Null, |p| if p["version"].is_string() { &p["version"] } else { &p["cachedVersion"] });
    let found = [("fabric", part("net.fabricmc.fabric-loader")), ("forge", part("net.minecraftforge")), ("neoforge", part("net.neoforged")), ("quilt", part("org.quiltmc.quilt-loader"))];
    let config = zip.read(&format!("{root}instance.cfg"), 1 << 20)?.unwrap_or_default();
    let name = String::from_utf8_lossy(&config).lines().find_map(|l| l.strip_prefix("name=").map(|n| n.trim().to_owned())).unwrap_or_else(|| root.trim_matches('/').to_owned());
    let dirs = [".minecraft/", "minecraft/"].map(|d| format!("{root}{d}")).into_iter().filter(|d| zip.names().any(|n| n.starts_with(d))).collect();
    Index::new(&name.into(), &Value::Null, part("net.minecraft"), find(&found), Files::Direct(Vec::new()), dirs, false)
}

/// Fertiger Server. Ein Verzeichnis gibt es nicht, Minecraft und Loader stehen nur in Startskripten und Dateinamen.
fn server(zip: &mut Archive, root: String, mods: bool) -> Result<Index> {
    if !mods { return Err(Error::bad("Dieses Server-Pack enthält seine Mods nicht, es würde sie erst beim Start laden. Nimm stattdessen die normale Datei des Modpacks")); }
    let inside: Vec<String> = zip.names().filter_map(|n| n.strip_prefix(&root)).filter(|n| !n.contains('/') || n.starts_with("libraries/net/")).map(str::to_owned).collect();
    let mut text = String::new();
    for name in inside.iter().filter(|n| !n.contains('/') && [".sh", ".bat", ".ps1", ".txt", ".env", ".cfg"].iter().any(|e| n.ends_with(e))).take(40) {
        if let Ok(Some(data)) = zip.read(&format!("{root}{name}"), 128 << 10) { text += &String::from_utf8_lossy(&data); text.push('\n'); }
    }
    let Some((loader, version, game)) = guess(&inside.join("\n"), &text) else {
        return Err(Error::bad("In diesem Server-Pack steht nicht, welche Minecraft-Version und welchen Mod-Loader es braucht. Nimm stattdessen die normale Datei des Modpacks"));
    };
    let name = root.trim_end_matches('/').to_owned();
    Ok(Index::new(&name.into(), &Value::Null, &game.into(), Some((loader, &version)), Files::Direct(Vec::new()), Vec::new(), true)?.into_server(root))
}

/// Loader, seine Version und die von Minecraft aus Dateinamen und Skripten.
fn guess(names: &str, scripts: &str) -> Option<(&'static str, String, String)> {
    let word = |c: char| c.is_ascii_alphanumeric() || "_.+-".contains(c);
    // `FORGE_VERSION=47.4.0`, `set X=…`, `SET "X=…"`, `[string]$X = "…"`
    let mut vars = BTreeMap::new();
    for line in scripts.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.starts_with("::")) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim_end().rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
        let value: String = value.trim_start_matches([' ', '"', '\'']).chars().take_while(|c| word(*c)).take(40).collect();
        if (2..=40).contains(&key.len()) && !value.is_empty() && vars.len() < 200 { vars.entry(key).or_insert(value); }
    }
    let var = |all: &[&str]| all.iter().find_map(|k| vars.iter().find(|(n, _)| n.replace('_', "").eq_ignore_ascii_case(k)).map(|v| v.1.clone()));
    let game = || var(&["MINECRAFTVERSION", "MCVERSION"]).filter(|g| valid_version(g));
    let kind = |k: &str| ["fabric", "forge", "neoforge", "quilt"].into_iter().find(|l| k.eq_ignore_ascii_case(l));

    // So schreibt es ServerPackCreator, damit entstehen viele Server-Packs
    if let (Some(k), Some(v), Some(g)) = (var(&["MODLOADER"]).and_then(|k| kind(&k)), var(&["MODLOADERVERSION"]), game()) { return Some((k, v, g)); }

    // `%~dp0` ist der Ordner des Skripts
    let mut text = format!("{names}\n{scripts}").replace("%~dp0", " ");
    let mut keys: Vec<_> = vars.iter().filter(|(k, _)| { let k = k.to_ascii_uppercase(); k.contains("VER") || k.contains("MC") }).collect();
    keys.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    for (k, v) in keys { for form in [format!("${{{k}}}"), format!("%{k}%"), format!("${k}")] { if text.contains(&form) { text = text.replace(&form, v); } } }

    // `forge-1.20.1-47.4.0-installer.jar`, `libraries/net/minecraftforge/forge/1.20.1-47.4.0/`
    let after = |mark: &str| -> Vec<String> {
        text.match_indices(mark).filter(|(i, _)| !text[..*i].ends_with(word))
            .map(|(i, m)| text[i + m.len()..].chars().take_while(|c| word(*c)).take(100).collect()).collect()
    };
    let number = |v: &str| valid_version(v) && v.contains('.');
    for token in ["neoforge-", "neoforge/"].into_iter().flat_map(after) {
        let mut parts = token.split('-');
        let Some(v) = parts.next().filter(|v| number(v)) else { continue };
        let v = if parts.next().is_some_and(|p| p == "beta") { format!("{v}-beta") } else { v.to_owned() };
        if let Some(g) = neoforge_game(&v) { return Some(("neoforge", v, g)); }
    }
    for token in ["forge-", "forge/"].into_iter().flat_map(after) {
        let mut parts = token.split('-');
        if let (Some(g), Some(v)) = (parts.next().filter(|g| number(g)), parts.next().filter(|v| number(v))) { return Some(("forge", v.into(), g.into())); }
    }
    for token in after("fabric-server-mc.") {
        if let Some((g, v)) = token.split_once("-loader.").and_then(|(g, v)| Some((g, v.split('-').next()?))) && number(g) && number(v) { return Some(("fabric", v.into(), g.into())); }
    }
    if let Some(v) = var(&["NEOFORGEVERSION"]) && let Some(g) = neoforge_game(&v) { return Some(("neoforge", v, g)); }
    if let (Some(v), Some(g)) = (var(&["FORGEVERSION"]), game()) { return Some(("forge", v, g)); }
    if let (Some(v), Some(g)) = (var(&["FABRICLOADERVERSION", "FABRICVERSION"]), game()) { return Some(("fabric", v, g)); }
    None
}

fn find<'a>(all: &[(&'a str, &'a Value)]) -> Option<(&'a str, &'a str)> { all.iter().find_map(|(k, v)| Some((*k, v.as_str().filter(|v| !v.is_empty())?))) }

impl Index {
    fn new(name: &Value, version: &Value, game: &Value, loader: Option<(&str, &str)>, files: Files, dirs: Vec<String>, sorted: bool) -> Result<Self> {
        let kind = match loader.map_or("", |l| l.0) {
            "fabric" => Kind::Fabric,
            "forge" => Kind::Forge,
            "neoforge" => Kind::Neoforge,
            "quilt" => return Err(Error::bad("Dieses Modpack ist für Quilt, das unterstützt das Panel nicht")),
            _ => return Err(Error::bad("Dieses Modpack nutzt weder Fabric noch Forge oder NeoForge")),
        };
        let game = game.as_str().unwrap_or_default().to_owned();
        let numbers: Option<Vec<u32>> = game.split('.').map(|p| p.parse().ok()).collect();
        let numbers = numbers.filter(|n| n.len() > 1 && valid_version(&game)).ok_or_else(|| Error::bad("Dieses Modpack nutzt eine Vorabversion von Minecraft"))?;
        if numbers < vec![1, 18] { return Err(Error::bad(format!("Minecraft {game} ist zu alt, das Panel unterstützt ab 1.18"))); }
        let loader = loader.map_or("", |l| l.1);
        let loader = loader.strip_prefix(&format!("{game}-")).unwrap_or(loader).to_owned();
        // Landet in Adressen und Pfaden
        let ok = loader.len() <= 64 && loader.starts_with(|c: char| c.is_ascii_digit()) && !loader.contains("..") && loader.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b));
        if !ok { return Err(damaged()); }
        let text = |v: &Value, n: usize| v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(n).collect::<String>();
        let name = Some(text(name, 80)).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Eigenes Modpack".into());
        Ok(Self { name, version: text(version, 40), kind, game, loader, files, dirs, sorted, server: false })
    }

    /// Alles aus `root` gilt, wie es ist: Was auf einen Server gehört, hat der Autor schon ausgesucht.
    fn into_server(self, root: String) -> Self { Self { files: Files::Direct(Vec::new()), dirs: vec![root], sorted: true, server: true, ..self } }

    pub fn needs(&self) -> String { format!("{} für Minecraft {}", label(self.kind), self.game) }
}
