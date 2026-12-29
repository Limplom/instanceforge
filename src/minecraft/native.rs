//! Minecraft-Server ohne Java: Bedrock (von Mojang) und Pumpkin (freier Nachbau in Rust). Einstellungen, Listen und
//! Spielerzahl beschreiben `games/bedrock.json` und `games/pumpkin.json`, hier geht es um Laden und Starten.
use super::{get_json, install::{Prepared, Sum, download, unavailable, unreadable}, numbers, versions::valid_version};
use crate::{archive::{Archive, Limits}, error::{Error, Result}, files::ServerDir, model::{Kind, ServerSpec}};
use serde_json::Value;

const BEDROCK: &str = "https://net-secondary.web.minecraft-services.net/api/v1.0/download/links";
const BEDROCK_FILES: &str = "https://www.minecraft.net/bedrockdedicatedserver/bin-linux/bedrock-server-";
const PUMPKIN: &str = "https://api.github.com/repos/Pumpkin-MC/Pumpkin/releases?per_page=30";
const PUMPKIN_FILES: &str = "https://github.com/Pumpkin-MC/Pumpkin/releases/download/";
const ZIP: &str = ".bedrock.zip";
/// Gehören dem Benutzer. Ein Update bringt sie wieder mit und würde sie sonst zurücksetzen.
const KEEP: [&str; 3] = ["server.properties", "allowlist.json", "permissions.json"];

fn program(kind: Kind) -> &'static str { if kind == Kind::Bedrock { "bedrock_server" } else { "pumpkin" } }

/// Startbefehl für den Container.
pub fn start_command(dir: &ServerDir, spec: &ServerSpec) -> Result<Vec<String>> {
    let name = program(spec.kind);
    if !dir.is_file(name) { return Err(Error::bad("Serverdateien fehlen. Bitte unter Einstellungen „Serverdateien neu laden“ anklicken")); }
    // Farben machen die Konsole im Browser unlesbar
    Ok(vec!["bash".into(), "-c".into(), format!("chmod u+x {name} && exec env NO_COLOR=1 LD_LIBRARY_PATH=. ./{name}")])
}

/// Wählbare Versionen, neueste zuerst. Mojang nennt für Bedrock nur die jetzige.
pub async fn versions(http: &reqwest::Client, kind: Kind) -> Result<Vec<String>> {
    if kind == Kind::Bedrock { return Ok(bedrock(&get_json(http, BEDROCK).await?).into_iter().collect()); }
    let mut all: Vec<_> = releases(&get_json(http, PUMPKIN).await?).into_iter().map(|r| r.version).collect();
    all.sort_by_key(|v| std::cmp::Reverse(numbers(v)));
    all.dedup();
    Ok(all)
}

pub(super) async fn prepare(http: &reqwest::Client, dir: &ServerDir, spec: &ServerSpec) -> Result<Prepared> {
    if spec.kind == Kind::Pumpkin {
        let r = releases(&get_json(http, PUMPKIN).await?).into_iter().find(|r| r.version == spec.version).ok_or_else(unavailable)?;
        download(http, &r.url, dir, program(spec.kind), Some(Sum::Sha256(r.sha256))).await?;
        return Ok(Prepared::Done { installed: Some(r.game) });
    }
    // Mojang nennt keine Prüfsumme
    download(http, &format!("{BEDROCK_FILES}{}.zip", spec.version), dir, ZIP, None).await?;
    let (file, target) = (dir.open_file(ZIP), dir.try_clone()?);
    let result = match file {
        Ok(file) => tokio::task::spawn_blocking(move || unpack(file, &target)).await.map_err(Error::internal)?,
        Err(e) => Err(e),
    };
    dir.remove(ZIP)?;
    result.map(|()| Prepared::Done { installed: None })
}

fn unpack(file: std::fs::File, dir: &ServerDir) -> Result<()> {
    let mut zip = Archive::open(file, Limits { entries: 100_000, bytes: 4 << 30 })?;
    if !zip.names().any(|n| n == program(Kind::Bedrock)) { return Err(unreadable()); }
    let kept: Vec<&str> = KEEP.into_iter().filter(|n| dir.is_file(n)).collect();
    zip.unpack(dir, |n| (!kept.contains(&n)).then(|| n.into())).map(|_| ())
}

fn bedrock(j: &Value) -> Option<String> {
    let all = j["result"]["links"].as_array()?;
    let url = all.iter().find(|l| l["downloadType"] == "serverBedrockLinux")?["downloadUrl"].as_str()?;
    Some(url.strip_prefix(BEDROCK_FILES)?.strip_suffix(".zip")?.to_owned()).filter(|v| valid_version(v))
}

struct Release { version: String, /** Minecraft-Version */ game: String, url: String, sha256: String }
/// Fertige Veröffentlichungen heißen `0.3.1+26.4.1-26.70`: eigene Version, Minecraft Java, Bedrock.
fn releases(j: &Value) -> Vec<Release> {
    j.as_array().into_iter().flatten().filter(|r| r["prerelease"] == false && r["draft"] != true).filter_map(|r| {
        let (version, rest) = r["tag_name"].as_str()?.split_once('+')?;
        let game = rest.split('-').next()?;
        if !valid_version(version) || !valid_version(game) { return None; }
        let file = r["assets"].as_array()?.iter().find(|a| a["name"] == "pumpkin-X64-Linux")?;
        let url = file["browser_download_url"].as_str().filter(|u| u.starts_with(PUMPKIN_FILES))?;
        Some(Release { version: version.into(), game: game.into(), url: url.into(), sha256: file["digest"].as_str()?.strip_prefix("sha256:")?.into() })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::{super::install::{prepare, spec}, *};
    use crate::files::TestDir;
    use serde_json::json;

    #[test]
    fn sources() {
        let link = |url: &str| json!({"result": {"links": [{"downloadType": "serverBedrockWindows", "downloadUrl": "x"}, {"downloadType": "serverBedrockLinux", "downloadUrl": url}]}});
        assert_eq!(bedrock(&link(&format!("{BEDROCK_FILES}1.26.71.1.zip"))).as_deref(), Some("1.26.71.1"));
        for bad in ["https://evil.example/bedrock-server-1.2.zip".to_owned(), format!("{BEDROCK_FILES}../x.zip"), String::new()] { assert_eq!(bedrock(&link(&bad)), None); }
        assert_eq!(bedrock(&json!({})), None);

        let asset = |url: &str| json!([{"name": "pumpkin-X64-Linux", "browser_download_url": url, "digest": "sha256:ab"}]);
        let ok = format!("{PUMPKIN_FILES}0.3.1/pumpkin-X64-Linux");
        let all = releases(&json!([
            {"tag_name": "nightly", "prerelease": true, "assets": asset(&ok)}, {"tag_name": "0.3.1+26.4.1-26.70", "prerelease": false, "assets": asset(&ok)},
            {"tag_name": "0.3.0+26.4-26.70", "prerelease": false, "assets": asset("https://evil.example/x")}, {"tag_name": "0.2.0+x", "prerelease": false, "assets": asset(&ok)}, {"tag_name": "0.1.0+1-1", "prerelease": false, "assets": []},
        ]));
        assert_eq!(all.iter().map(|r| (r.version.as_str(), r.game.as_str(), r.sha256.as_str())).collect::<Vec<_>>(), [("0.3.1", "26.4.1", "ab")]);
    }

    #[test]
    fn update_keeps_settings() {
        let t = TestDir::new();
        let d = t.dir();
        let zip = |files: &[(&str, &[u8])]| { d.write("a.zip", &crate::archive::tests::zip(files)).unwrap(); d.open_file("a.zip").unwrap() };
        assert!(unpack(zip(&[("x", b"1")]), &d).is_err());
        unpack(zip(&[("bedrock_server", b"1"), ("server.properties", b"alt"), ("data/x", b"1")]), &d).unwrap();
        d.write("server.properties", b"meins").unwrap();
        unpack(zip(&[("bedrock_server", b"2"), ("server.properties", b"neu"), ("allowlist.json", b"[]")]), &d).unwrap();
        for (f, want) in [("bedrock_server", "2"), ("server.properties", "meins"), ("allowlist.json", "[]"), ("data/x", "1")] { assert_eq!(d.read(f, 99).unwrap(), want.as_bytes(), "{f}"); }
    }

    #[test]
    fn commands() {
        let t = TestDir::new();
        let s = spec(Kind::Pumpkin, "0.3.1");
        assert!(start_command(&t.dir(), &s).is_err());
        t.dir().write("pumpkin", b"x").unwrap();
        assert_eq!(start_command(&t.dir(), &s).unwrap()[2], "chmod u+x pumpkin && exec env NO_COLOR=1 LD_LIBRARY_PATH=. ./pumpkin");
    }

    #[tokio::test]
    #[ignore = "braucht Internet"]
    async fn live_native() {
        let http = reqwest::Client::builder().user_agent("instanceforge/1.0 (selfhosted)").build().unwrap();
        for kind in [Kind::Bedrock, Kind::Pumpkin] {
            let v = versions(&http, kind).await.unwrap();
            println!("{kind:?}: {v:?}");
            let t = TestDir::new();
            prepare(&http, &t.dir(), &spec(kind, &v[0]), None).await.unwrap();
            assert!(t.dir().is_file(program(kind)) && !t.dir().is_file(ZIP));
        }
    }
}
