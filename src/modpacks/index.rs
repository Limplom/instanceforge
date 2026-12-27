//! Verzeichnis eines Modpacks lesen: Modrinth, CurseForge, Prism Launcher und MultiMC. Alles darin ist fremder Inhalt.
use crate::{archive::{Archive, Limits}, error::{Error, Result}, fetch::Sum, minecraft::{label, versions::valid_version}, model::Kind};
use serde_json::Value;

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
    if has(zip, "modrinth.index.json") { return modrinth(&json(zip, "modrinth.index.json")?); }
    if has(zip, "manifest.json") {
        let j = json(zip, "manifest.json")?;
        if j["minecraft"].is_object() { return curseforge(&j); }
    }
    if let Some(mmc) = mmc { return instance(zip, &mmc); }
    Err(Error::bad(if has(zip, "bin/modpack.jar") || has(zip, "bin/version.json") {
        "Das ist ein Technic-Modpack. Die sind fast immer für sehr alte Minecraft-Versionen, das Panel unterstützt erst ab 1.18"
    } else {
        "Unbekanntes Format. Unterstützt werden Modrinth (.mrpack), CurseForge (ZIP) und Exporte aus Prism Launcher oder MultiMC (ZIP)"
    }))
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
        Ok(Self { name, version: text(version, 40), kind, game, loader, files, dirs, sorted })
    }

    pub fn needs(&self) -> String { format!("{} für Minecraft {}", label(self.kind), self.game) }
}
