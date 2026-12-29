//! Serverdateien laden und Startbefehle. Forge- und NeoForge-Installer führen fremden Code aus und laufen
//! deshalb im Container: `prepare` lädt sie nur und gibt den Befehl zurück, `finish` prüft das Ergebnis.
use super::{gateway, get, get_json, label, native, numbers, unreachable, versions::{self, valid_version}};
use crate::{error::{Error, Result}, files::{Room, ServerDir, explain}, model::{Kind, ServerSpec}};
use futures_util::StreamExt;
use serde_json::Value;
use sha2::Digest;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const FORGE: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const INSTALLER: &str = ".installer.jar";
const MAX_DOWNLOAD: u64 = 1 << 30;

#[derive(Debug, PartialEq)]
pub enum Prepared {
    /// Fertig. `installed` ist der Paper-Build oder die Fabric-Version und gehört in `ServerSpec::installed`.
    Done { installed: Option<String> },
    /// `command` muss noch im Container mit Java `java` laufen (Arbeitsordner = Serverordner), danach `finish`.
    Run { command: Vec<String>, java: u32, loader: String },
}

/// Benötigte Java-Hauptversion. Mods für ältere Versionen laufen oft nur mit Java 17.
pub fn java_version(spec: &ServerSpec) -> u32 {
    if let Some(java) = spec.java { return java; }
    let n = numbers(if spec.version.is_empty() { "1.21" } else { &spec.version });
    let modded = matches!(spec.kind, Kind::Fabric | Kind::Forge | Kind::Neoforge);
    if n.first() != Some(&1) { 25 } else if modded && n < vec![1, 20, 5] { 17 } else { 21 }
}

/// Startbefehl für den Container, Arbeitsordner ist der Serverordner.
pub fn start_command(dir: &ServerDir, spec: &ServerSpec) -> Result<Vec<String>> {
    if !spec.kind.java() { return Err(Error::bad("Nur für Minecraft-Server")); }
    let ram = spec.ram.filter(|r| *r > 0).ok_or_else(|| Error::bad("Minecraft braucht eine RAM-Angabe"))?;
    let missing = || Error::bad("Serverdateien fehlen. Bitte unter Einstellungen „Serverdateien neu laden“ anklicken");
    let mut cmd = vec!["java".to_owned()];
    if matches!(spec.kind, Kind::Forge | Kind::Neoforge) {
        let args = spec.installed.as_deref().and_then(|l| installed_args(dir, spec, l)).ok_or_else(missing)?;
        if dir.is_file("user_jvm_args.txt") { cmd.push("@user_jvm_args.txt".into()); }
        cmd.extend([format!("-Xmx{ram}G"), format!("@{args}")]);
    } else {
        if !dir.is_file("server.jar") {
            return Err(if spec.kind == Kind::Manual { Error::bad("server.jar fehlt. Datei hochladen oder Startbefehl angeben") } else { missing() });
        }
        cmd.extend([format!("-Xmx{ram}G"), "-jar".into(), "server.jar".into()]);
    }
    cmd.push("nogui".into());
    Ok(cmd)
}

/// Argumentdatei, die der Installer angelegt hat.
fn installed_args(dir: &ServerDir, spec: &ServerSpec, loader: &str) -> Option<String> {
    let g = &spec.version;
    let paths = match spec.kind {
        Kind::Forge => vec![format!("libraries/net/minecraftforge/forge/{g}-{loader}/unix_args.txt")],
        // Für 1.20.1 hieß das Paket noch "forge"
        _ => vec![format!("libraries/net/neoforged/neoforge/{loader}/unix_args.txt"), format!("libraries/net/neoforged/forge/{g}-{loader}/unix_args.txt")],
    };
    paths.into_iter().find(|p| dir.is_file(p))
}

/// Serverdateien für genau `spec.version` laden. `loader` legt die Fabric-, Forge- oder NeoForge-Version fest
/// (Modpacks), sonst wird die neueste passende genommen. Der Server muss gestoppt sein.
pub async fn prepare(http: &reqwest::Client, dir: &ServerDir, spec: &ServerSpec, loader: Option<&str>) -> Result<Prepared> {
    let v = &spec.version;
    if spec.kind == Kind::Manual { return Ok(Prepared::Done { installed: None }); }
    if !valid_version(v) { return Err(Error::bad("Version z. B. 1.21.1")); }
    if let Some(l) = loader { check_loader(l)?; }
    match spec.kind {
        Kind::Paper => {
            let (url, sum, build) = paper_build(&get_json(http, &format!("{}/versions/{v}/builds/latest", versions::PAPER)).await?)?;
            download(http, &url, dir, "server.jar", Some(sum)).await?;
            Ok(Prepared::Done { installed: Some(build) })
        }
        Kind::Vanilla => {
            let url = vanilla_version(&get_json(http, versions::MOJANG).await?, v)?;
            let (url, sum) = vanilla_server(&get_json(http, &url).await?)?;
            download(http, &url, dir, "server.jar", Some(sum)).await?;
            Ok(Prepared::Done { installed: None })
        }
        Kind::Fabric => {
            let loader = match loader { Some(l) => l.to_owned(), None => fabric_stable(http, "loader").await? };
            let installer = fabric_stable(http, "installer").await?;
            // Fabric baut diese Datei je Anfrage und nennt keine Prüfsumme
            download(http, &format!("{}/loader/{v}/{loader}/{installer}/server/jar", versions::FABRIC), dir, "server.jar", None).await?;
            Ok(Prepared::Done { installed: Some(loader) })
        }
        Kind::Forge | Kind::Neoforge => {
            let loader = match loader {
                Some(l) => l.to_owned(),
                None if spec.kind == Kind::Forge => forge_latest(&get_json(http, versions::FORGE_PROMOS).await?, v)?,
                None => versions::neoforge_builds(http).await?.remove(v).and_then(|mut b| b.pop()).ok_or_else(unavailable)?,
            };
            check_loader(&loader)?;
            let url = installer_url(spec.kind, v, &loader);
            let sum = match get(http, &format!("{url}.sha256")).await? {
                Some(s) => Some(Sum::Sha256(String::from_utf8_lossy(&s).trim().to_owned())),
                None => None,
            };
            download(http, &url, dir, INSTALLER, sum).await?;
            let command = ["java", "-jar", INSTALLER, "--installServer"].map(String::from).to_vec();
            Ok(Prepared::Run { command, java: java_version(spec), loader })
        }
        Kind::Bedrock | Kind::Pumpkin => native::prepare(http, dir, spec).await,
        Kind::Manual | Kind::Steam => Err(Error::bad("Nur für Minecraft-Server")),
    }
}

/// Nach dem Installer aufräumen und das Ergebnis prüfen, auch wenn der Container gar nicht lief (`exit` = -1).
/// Rückgabe: Wert für `ServerSpec::installed`.
pub fn finish(dir: &ServerDir, spec: &ServerSpec, loader: &str, exit: i64) -> Result<String> {
    for f in [INSTALLER, ".installer.jar.log"] {
        match dir.remove(f) { Ok(()) | Err(Error::User(..)) => {} Err(e) => return Err(e) }
    }
    if exit != 0 || installed_args(dir, spec, loader).is_none() { return Err(gateway(format!("{}-Installation fehlgeschlagen", label(spec.kind)))); }
    Ok(loader.to_owned())
}

pub(super) fn unavailable() -> Error { Error::bad("Version nicht verfügbar") }
pub(super) fn unreadable() -> Error { gateway("Die Antwort der Downloadquelle ist nicht lesbar") }

/// Loader-Versionen landen in Adressen und Pfaden und können aus Modpacks stammen.
fn check_loader(l: &str) -> Result<()> {
    let ok = (1..=64).contains(&l.len()) && !l.contains("..") && l.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    if ok { Ok(()) } else { Err(Error::bad("Ungültige Loader-Version")) }
}

fn installer_url(kind: Kind, game: &str, loader: &str) -> String {
    match kind {
        Kind::Forge => format!("{FORGE}/{game}-{loader}/forge-{game}-{loader}-installer.jar"),
        _ if game == "1.20.1" => format!("{}/releases/net/neoforged/forge/{game}-{loader}/forge-{game}-{loader}-installer.jar", versions::NEOFORGE),
        _ => format!("{}/releases/net/neoforged/neoforge/{loader}/neoforge-{loader}-installer.jar", versions::NEOFORGE),
    }
}

fn paper_build(j: &Value) -> Result<(String, Sum, String)> {
    let d = &j["downloads"]["server:default"];
    let text = |v: &Value| v.as_str().map(str::to_owned).ok_or_else(unreadable);
    Ok((text(&d["url"])?, Sum::Sha256(text(&d["checksums"]["sha256"])?), j["id"].as_u64().ok_or_else(unreadable)?.to_string()))
}
fn vanilla_version(j: &Value, version: &str) -> Result<String> {
    let found = j["versions"].as_array().into_iter().flatten().find(|x| x["id"] == version).ok_or_else(unavailable)?;
    Ok(found["url"].as_str().ok_or_else(unreadable)?.to_owned())
}
fn vanilla_server(j: &Value) -> Result<(String, Sum)> {
    let s = &j["downloads"]["server"];
    match (s["url"].as_str(), s["sha1"].as_str()) { (Some(u), Some(h)) => Ok((u.into(), Sum::Sha1(h.into()))), _ => Err(unreadable()) }
}
fn forge_latest(j: &Value, version: &str) -> Result<String> {
    let promo = |k: &str| j["promos"][format!("{version}-{k}")].as_str();
    Ok(promo("recommended").or_else(|| promo("latest")).ok_or_else(unavailable)?.to_owned())
}
async fn fabric_stable(http: &reqwest::Client, what: &str) -> Result<String> {
    let j = get_json(http, &format!("{}/{what}", versions::FABRIC)).await?;
    let v = j.as_array().into_iter().flatten().find(|x| x["stable"] == true).and_then(|x| x["version"].as_str()).ok_or_else(unreadable)?;
    check_loader(v)?;
    Ok(v.to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Sum { Sha1(String), Sha256(String) }

/// Datei in den Serverordner laden. Unter ihrem Namen erscheint sie erst vollständig und geprüft.
pub(super) async fn download(http: &reqwest::Client, url: &str, dir: &ServerDir, name: &str, sum: Option<Sum>) -> Result<()> {
    // Keine Grenze für den ganzen Download, nur dafür, wie lange nichts ankommen darf
    let wait = Duration::from_secs(60);
    let stalled = |_| gateway("Der Download ist hängen geblieben, bitte erneut versuchen");
    let res = tokio::time::timeout(wait, http.get(url).send()).await.map_err(stalled)?.map_err(|e| unreachable(url, &e))?;
    if res.status() == 404 { return Err(unavailable()); }
    let mut body = res.error_for_status().map_err(|e| unreachable(url, &e))?.bytes_stream();
    let new = dir.create(name)?;
    let (mut out, mut room) = (tokio::fs::File::from_std(new.file()?), Room::new(new.file()?));
    let (mut sha1, mut sha256, mut size) = (sha1::Sha1::new(), sha2::Sha256::new(), 0);
    while let Some(part) = tokio::time::timeout(wait, body.next()).await.map_err(stalled)? {
        let part = part.map_err(|e| unreachable(url, &e))?;
        size += part.len() as u64;
        if size > MAX_DOWNLOAD { return Err(gateway("Die Datei ist unerwartet groß")); }
        match sum { Some(Sum::Sha1(_)) => sha1.update(&part), Some(Sum::Sha256(_)) => sha256.update(&part), None => {} }
        room.need(part.len()).map_err(explain)?;
        out.write_all(&part).await.map_err(explain)?;
    }
    out.flush().await.map_err(explain)?;
    let ok = match &sum {
        Some(Sum::Sha1(want)) => hex(&sha1.finalize()).eq_ignore_ascii_case(want),
        Some(Sum::Sha256(want)) => hex(&sha256.finalize()).eq_ignore_ascii_case(want),
        None => size > 0,
    };
    if !ok { return Err(gateway(format!("Prüfsumme stimmt nicht: {}", name.trim_start_matches('.')))); }
    new.commit()
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

#[cfg(test)]
pub(super) fn spec(kind: Kind, version: &str) -> ServerSpec {
    ServerSpec { name: "s".into(), kind, game: "mc".into(), version: version.into(), port: 25565, ram: Some(2), cores: None, disk: None, installed: None, loader: None, cmd: None, java: None, ports: String::new(), autostart: None, steam: Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TestDir;
    use serde_json::json;

    #[test]
    fn java() {
        for (kind, v, want) in [
            (Kind::Paper, "1.18.2", 21), (Kind::Paper, "1.21.1", 21), (Kind::Vanilla, "26.4", 25), (Kind::Forge, "1.20.1", 17),
            (Kind::Fabric, "1.20", 17), (Kind::Fabric, "1.20.5", 21), (Kind::Neoforge, "1.21.1", 21), (Kind::Neoforge, "26.4.1", 25), (Kind::Manual, "", 21),
        ] { assert_eq!(java_version(&spec(kind, v)), want, "{kind:?} {v}"); }
    }

    #[test]
    fn commands() {
        let t = TestDir::new();
        let d = t.dir();
        let run = |s: &ServerSpec| start_command(&d, s).map(|c| c.join(" ")).map_err(|e| e.to_string());
        let mut s = spec(Kind::Paper, "1.21.1");
        assert!(run(&s).unwrap_err().starts_with("Serverdateien fehlen"));
        assert!(run(&spec(Kind::Manual, "")).unwrap_err().starts_with("server.jar fehlt"));
        d.write("server.jar", b"x").unwrap();
        assert_eq!(run(&s).unwrap(), "java -Xmx2G -jar server.jar nogui");
        s.ram = None;
        assert_eq!(run(&s).unwrap_err(), "Minecraft braucht eine RAM-Angabe");

        let mut f = spec(Kind::Forge, "1.20.1");
        assert!(run(&f).is_err());
        d.create_dir("libraries/net/minecraftforge/forge/1.20.1-47.2.0").unwrap();
        d.write("libraries/net/minecraftforge/forge/1.20.1-47.2.0/unix_args.txt", b"").unwrap();
        d.write(".installer.jar", b"").unwrap();
        assert!(finish(&d, &f, "47.2.0", 1).is_err());
        assert!(!d.is_file(".installer.jar"));
        assert_eq!(finish(&d, &f, "47.9.9", 0).unwrap_err().to_string(), "Forge-Installation fehlgeschlagen");
        f.installed = Some(finish(&d, &f, "47.2.0", 0).unwrap());
        assert_eq!(run(&f).unwrap(), "java -Xmx2G @libraries/net/minecraftforge/forge/1.20.1-47.2.0/unix_args.txt nogui");

        let mut n = spec(Kind::Neoforge, "1.20.1");
        n.installed = Some("47.1.106".into());
        d.create_dir("libraries/net/neoforged/forge/1.20.1-47.1.106").unwrap();
        d.write("libraries/net/neoforged/forge/1.20.1-47.1.106/unix_args.txt", b"").unwrap();
        d.write("user_jvm_args.txt", b"").unwrap();
        assert_eq!(run(&n).unwrap(), "java @user_jvm_args.txt -Xmx2G @libraries/net/neoforged/forge/1.20.1-47.1.106/unix_args.txt nogui");
    }

    #[test]
    fn sources() {
        let p = json!({"id": 133, "downloads": {"server:default": {"checksums": {"sha256": "ab"}, "url": "https://x/p.jar"}}});
        assert_eq!(paper_build(&p).unwrap(), ("https://x/p.jar".into(), Sum::Sha256("ab".into()), "133".into()));
        assert!(paper_build(&json!({})).is_err());
        let m = json!({"versions": [{"id": "1.21", "url": "https://x/1.21.json"}]});
        assert_eq!(vanilla_version(&m, "1.21").unwrap(), "https://x/1.21.json");
        assert_eq!(vanilla_version(&m, "1.22").unwrap_err().to_string(), "Version nicht verfügbar");
        assert_eq!(vanilla_server(&json!({"downloads": {"server": {"sha1": "cd", "url": "u"}}})).unwrap(), ("u".into(), Sum::Sha1("cd".into())));
        let f = json!({"promos": {"1.20.1-latest": "47.4", "1.20.1-recommended": "47.2", "26.4-latest": "67.0"}});
        assert_eq!((forge_latest(&f, "1.20.1").unwrap(), forge_latest(&f, "26.4").unwrap()), ("47.2".into(), "67.0".into()));
        assert!(forge_latest(&f, "1.19").is_err());
        assert_eq!(installer_url(Kind::Neoforge, "1.20.1", "47.1.106"), "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar");
        assert_eq!(installer_url(Kind::Neoforge, "1.21.1", "21.1.77"), "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar");
        assert!(check_loader("21.1.77-beta").is_ok());
        for l in ["", "../x", "1/2", "1 2", "a\nb", "1..2"] { assert!(check_loader(l).is_err(), "{l}"); }
    }

    /// Gegen einen kleinen Webserver auf diesem Rechner.
    #[tokio::test]
    async fn downloads() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, axum::Router::new().route("/a", axum::routing::get(async || "abc"))).await });
        let t = TestDir::new();
        let (d, http) = (t.dir(), reqwest::Client::new());
        let get = |path: &str, sum| { let (url, http, d) = (format!("{base}{path}"), &http, &d); async move { download(http, &url, d, "server.jar", sum).await } };
        get("/a", Some(Sum::Sha1("a9993e364706816aba3e25717850c26c9cd0d89d".into()))).await.unwrap();
        get("/a", Some(Sum::Sha256("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".into()))).await.unwrap();
        d.write("server.jar", b"alt").unwrap();
        assert_eq!(get("/a", Some(Sum::Sha1("00".into()))).await.unwrap_err().to_string(), "Prüfsumme stimmt nicht: server.jar");
        assert!(get("/fehlt", None).await.is_err());
        assert_eq!(d.read("server.jar", 9).unwrap(), b"alt");
        assert_eq!(d.list("").unwrap().len(), 1);
    }

    #[tokio::test]
    #[ignore = "braucht Internet"]
    async fn live_install() {
        let http = reqwest::Client::builder().user_agent("instanceforge/1.0 (selfhosted)").build().unwrap();
        for (kind, v) in [(Kind::Paper, "1.21.1"), (Kind::Vanilla, "1.21.1"), (Kind::Fabric, "1.21.1"), (Kind::Forge, "1.20.1"), (Kind::Neoforge, "1.21.1")] {
            let t = TestDir::new();
            let d = t.dir();
            let r = prepare(&http, &d, &spec(kind, v), None).await.unwrap();
            println!("{kind:?}: {r:?} {:?}, Version in server.jar: {:?}", d.list("").unwrap(), super::super::version_text::jar_version(&d));
            assert!(d.is_file(if matches!(r, Prepared::Run { .. }) { INSTALLER } else { "server.jar" }));
            assert_eq!(d.list("").unwrap().len(), 1);
        }
        assert!(prepare(&http, &TestDir::new().dir(), &spec(Kind::Paper, "1.99.9"), None).await.is_err());
    }
}
