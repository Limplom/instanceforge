//! Wählbare Minecraft-Versionen je Serverart, ab 1.18, neueste zuerst.
use super::{get_json, numbers};
use crate::{error::{Error, Result}, model::Kind};
use serde_json::Value;
use std::{collections::{BTreeSet, HashMap}, sync::Mutex, time::{Duration, Instant}};

pub(super) const PAPER: &str = "https://fill.papermc.io/v3/projects/paper";
pub(super) const FABRIC: &str = "https://meta.fabricmc.net/v2/versions";
pub(super) const MOJANG: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub(super) const FORGE_PROMOS: &str = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
pub(super) const NEOFORGE: &str = "https://maven.neoforged.net";
const KEEP: Duration = Duration::from_secs(600);

type Cache = Vec<(Kind, Instant, Vec<String>)>;
static CACHE: Mutex<Cache> = Mutex::new(Vec::new());

/// Versionsliste, zehn Minuten zwischengespeichert.
pub async fn versions(http: &reqwest::Client, kind: Kind) -> Result<Vec<String>> {
    let cache = || CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, v)) = cache().iter().find(|(k, at, _)| *k == kind && at.elapsed() < KEEP) { return Ok(v.clone()); }
    let list = if matches!(kind, Kind::Bedrock | Kind::Pumpkin) { super::native::versions(http, kind).await? } else { sorted(match kind {
        Kind::Paper => paper(&get_json(http, PAPER).await?),
        Kind::Fabric => fabric(&get_json(http, &format!("{FABRIC}/game")).await?),
        Kind::Vanilla => vanilla(&get_json(http, MOJANG).await?),
        Kind::Forge => forge(&get_json(http, FORGE_PROMOS).await?),
        Kind::Neoforge => neoforge_builds(http).await?.into_keys().collect(),
        _ => return Err(Error::not_found("Für diese Serverart gibt es keine Versionsliste")),
    }) };
    // Eine leere Liste heißt, dass die Quelle ihr Format geändert hat
    if list.is_empty() { return Err(super::gateway("Die Versionsliste ist gerade nicht lesbar")); }
    let mut c = cache();
    c.retain(|(k, ..)| *k != kind);
    c.push((kind, Instant::now(), list.clone()));
    Ok(list)
}

/// Nur Ziffern und Punkte: Versionen landen in Adressen und Pfaden.
pub fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 20 && v.split('.').all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
}

fn sorted(all: Vec<String>) -> Vec<String> {
    let known: BTreeSet<_> = all.into_iter().filter(|v| valid_version(v)).map(|v| (numbers(&v), v)).filter(|(n, _)| *n >= vec![1, 18]).collect();
    known.into_iter().rev().map(|(_, v)| v).collect()
}

/// Texte unter `key` aus einer Liste von Objekten.
fn pick(list: &Value, key: &str, want: impl Fn(&Value) -> bool) -> Vec<String> {
    list.as_array().into_iter().flatten().filter(|x| want(x)).filter_map(|x| Some(x[key].as_str()?.to_owned())).collect()
}
fn paper(j: &Value) -> Vec<String> {
    j["versions"].as_object().into_iter().flat_map(|o| o.values()).flat_map(|g| g.as_array()).flatten().filter_map(|x| Some(x.as_str()?.to_owned())).collect()
}
fn fabric(j: &Value) -> Vec<String> { pick(j, "version", |x| x["stable"] == true) }
fn vanilla(j: &Value) -> Vec<String> { pick(&j["versions"], "id", |x| x["type"] == "release") }
fn forge(j: &Value) -> Vec<String> {
    j["promos"].as_object().into_iter().flat_map(|o| o.keys()).filter_map(|k| Some(k.rsplit_once('-')?.0.to_owned())).collect()
}

/// NeoForge-Fassungen je Minecraft-Version, neueste zuletzt.
pub(super) async fn neoforge_builds(http: &reqwest::Client) -> Result<HashMap<String, Vec<String>>> {
    Ok(neoforge(&get_json(http, &format!("{NEOFORGE}/api/maven/versions/releases/net/neoforged/neoforge")).await?))
}

/// Minecraft-Version zu einer Fassung von NeoForge: 21.1.77 gehört zu 1.21.1, 26.4.1.5 zu 26.4.1.
pub fn neoforge_game(build: &str) -> Option<String> {
    let plain = build.strip_suffix("-beta").unwrap_or(build);
    if !valid_version(plain) { return None; }
    let part = |x: u32| if x == 0 { String::new() } else { format!(".{x}") };
    match numbers(plain)[..] {
        [a, b, _] => Some(format!("1.{a}{}", part(b))),
        [a, b, c, _] => Some(format!("{a}.{b}{}", part(c))),
        _ => None,
    }
}

/// Fertige Fassungen gelten als neuer als Betas.
fn neoforge(j: &Value) -> HashMap<String, Vec<String>> {
    let mut found: HashMap<String, Vec<(bool, Vec<u32>, String)>> = HashMap::new();
    for v in j["versions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let plain = v.strip_suffix("-beta").unwrap_or(v);
        let Some(game) = neoforge_game(v) else { continue };
        found.entry(game).or_default().push((plain == v, numbers(plain), v.to_owned()));
    }
    found.into_iter().map(|(g, mut l)| { l.sort(); (g, l.into_iter().map(|x| x.2).collect()) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists() {
        let p = json!({"versions": {"1.21": ["1.21.10", "1.21.9", "1.21.9-rc1", "1.21"], "26.4": ["26.4.1", "26.4", "26.4-rc-2"], "1.17": ["1.17.1"], "1.18": ["1.18"]}});
        assert_eq!(sorted(paper(&p)), ["26.4.1", "26.4", "1.21.10", "1.21.9", "1.21", "1.18"]);
        let f = json!([{"version": "26.4.1", "stable": true}, {"version": "26w01a", "stable": false}, {"version": "1.20.1", "stable": true}]);
        assert_eq!(sorted(fabric(&f)), ["26.4.1", "1.20.1"]);
        let v = json!({"versions": [{"id": "1.21", "type": "release"}, {"id": "1.21.1", "type": "snapshot"}, {"id": "b1.7", "type": "old_beta"}]});
        assert_eq!(sorted(vanilla(&v)), ["1.21"]);
        let o = json!({"promos": {"1.20.1-latest": "47.4.0", "1.20.1-recommended": "47.2.0", "1.7.10_pre4-latest": "1", "1.12.2-latest": "2", "26.4.1-latest": "68.0.2"}});
        assert_eq!(sorted(forge(&o)), ["26.4.1", "1.20.1"]);
        assert!(sorted(paper(&json!([]))).is_empty());
    }

    #[test]
    fn neoforge_versions() {
        let b = neoforge(&json!({"versions": ["0.25w14craftmine.3-beta", "21.1.9", "21.1.77", "21.1.100-beta", "21.0.5", "26.4.1.5-beta", "26.4.0.30-beta", "26.4.0.4-beta", "x"]}));
        assert_eq!(b["1.21.1"], ["21.1.100-beta", "21.1.9", "21.1.77"]);
        assert_eq!(b["1.21"], ["21.0.5"]);
        assert_eq!(b["26.4.1"], ["26.4.1.5-beta"]);
        assert_eq!(b["26.4"], ["26.4.0.4-beta", "26.4.0.30-beta"]);
        assert_eq!(b.len(), 4);
    }

    #[test]
    fn version_names() {
        assert!(valid_version("1.21.1") && valid_version("26.4"));
        for v in ["", ".", "1..2", "../1", "1.21-rc1", "1.21/", "1.21."] { assert!(!valid_version(v), "{v}"); }
    }

    #[tokio::test]
    #[ignore = "braucht Internet"]
    async fn live_versions() {
        let http = reqwest::Client::builder().user_agent("instanceforge/1.0 (selfhosted)").build().unwrap();
        for kind in [Kind::Paper, Kind::Vanilla, Kind::Fabric, Kind::Forge, Kind::Neoforge] {
            let v = versions(&http, kind).await.unwrap();
            println!("{kind:?}: {} Versionen, {} bis {}", v.len(), v[0], v[v.len() - 1]);
            assert!(v.contains(&"1.21.1".to_owned()) && v.len() > 10);
        }
        assert!(versions(&http, Kind::Steam).await.is_err());
    }
}
