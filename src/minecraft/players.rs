//! Whitelist und Blacklist. Ein laufender Server verwaltet die Listen selbst und überschriebe Änderungen an
//! den Dateien; dann geht es nur über die Konsole.
use super::{gateway, properties};
use crate::{error::{Error, Result}, files::ServerDir};
use axum::http::StatusCode;
use md5::Digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, time::{Duration, SystemTime, UNIX_EPOCH}};

const MOJANG: &str = "https://api.mojang.com/users/profiles/minecraft/";
const MAX: u64 = 8 << 20;

#[derive(Clone, Copy, Debug, PartialEq)]
enum List { Whitelist, Banned }
impl List {
    fn file(self) -> &'static str { match self { Self::Whitelist => "whitelist.json", Self::Banned => "banned-players.json" } }
}

#[derive(Debug, Serialize)]
pub struct Player { pub name: String, pub reason: String }
/// Antwort für die Oberfläche. `enabled` ist `None`, solange der Server `white-list` noch nie geschrieben hat.
#[derive(Debug, Serialize)]
pub struct Players { pub enabled: Option<bool>, pub whitelist: Vec<Player>, pub banned: Vec<Player> }

/// Anfrage der Oberfläche.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Request { pub list: String, pub name: String, pub remove: bool, pub reason: Option<String> }

/// Geprüfte Änderung an einer Liste.
#[derive(Debug)]
pub struct Change { list: List, name: String, remove: bool, reason: String }

/// Alle Einträge der Datei. Unlesbarer Inhalt ist `None`.
fn read(dir: &ServerDir, list: List) -> Result<Option<Vec<Value>>> {
    let Some(data) = dir.read_opt(list.file(), MAX)? else { return Ok(Some(Vec::new())) };
    // Minecraft legt die Datei beim ersten Start teils leer an
    if data.trim_ascii().is_empty() { return Ok(Some(Vec::new())); }
    Ok(serde_json::from_slice(&data).ok())
}
fn name(entry: &Value) -> Option<&str> { entry["name"].as_str().filter(|n| !n.is_empty()) }

/// Beide Listen und ob die Whitelist an ist.
pub fn players(dir: &ServerDir, store: &Path) -> Result<Players> {
    let get = |list| -> Result<Vec<Player>> {
        let all = read(dir, list)?.unwrap_or_default();
        Ok(all.iter().filter_map(|x| Some(Player { name: name(x)?.into(), reason: x["reason"].as_str().unwrap_or_default().into() })).collect())
    };
    Ok(Players {
        enabled: properties::current(dir, store, "white-list")?.map(|v| v == "true"),
        whitelist: get(List::Whitelist)?,
        banned: get(List::Banned)?,
    })
}

impl Change {
    /// Anfrage prüfen: 400 bei falschen Angaben, 409 wenn der Spieler schon bzw. nicht auf der Liste steht.
    pub fn new(dir: &ServerDir, r: &Request) -> Result<Self> {
        let list = match r.list.as_str() { "whitelist" => List::Whitelist, "banned" => List::Banned, _ => return Err(Error::bad("Unbekannte Liste")) };
        let name = r.name.trim().to_owned();
        if !valid_name(&name) { return Err(Error::bad("Spielername: 1 bis 16 Zeichen, nur Buchstaben, Zahlen und _")); }
        // Der Grund landet in einer Konsolenzeile
        let reason: String = r.reason.as_deref().unwrap_or_default().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let c = Self { list, name, remove: r.remove, reason: reason.trim().chars().take(200).collect() };
        if c.applied(dir)? { return Err(Error::conflict(format!("{} steht {} auf der Liste", c.name, if c.remove { "nicht" } else { "schon" }))); }
        Ok(c)
    }

    /// Laufender Server: Zeile für die Konsole. Danach bis zu 6 Sekunden auf `applied` warten, sonst `not_applied` melden.
    pub fn command(&self) -> String {
        let cmd = match (self.list, self.remove) {
            (List::Whitelist, false) => "whitelist add",
            (List::Whitelist, true) => "whitelist remove",
            (List::Banned, false) => "ban",
            (List::Banned, true) => "pardon",
        };
        let reason = if self.list == List::Banned && !self.remove { &self.reason } else { "" };
        format!("{cmd} {} {reason}", self.name).trim_end().to_owned()
    }

    /// Steht die Änderung in der Datei?
    pub fn applied(&self, dir: &ServerDir) -> Result<bool> {
        let listed = read(dir, self.list)?.unwrap_or_default().iter().any(|x| self.is(x));
        Ok(listed != self.remove)
    }

    pub fn not_applied() -> Error { gateway("Der Server hat die Änderung nicht übernommen. Gibt es den Spieler? Details stehen in der Konsole.") }

    /// Gestoppter Server: Datei ändern. Fragt beim Hinzufügen Mojang; der Aufrufer muss den Start solange sperren.
    pub async fn save(&self, http: &reqwest::Client, dir: &ServerDir, store: &Path) -> Result<()> { self.save_with(http, MOJANG, dir, store).await }

    async fn save_with(&self, http: &reqwest::Client, mojang: &str, dir: &ServerDir, store: &Path) -> Result<()> {
        let mut entry = None;
        if !self.remove {
            let offline = properties::current(dir, store, "online-mode")?.as_deref() == Some("false");
            let (name, uuid) = if offline { (self.name.clone(), offline_uuid(&self.name)) } else { lookup(http, mojang, &self.name).await? };
            let mut e = json!({"uuid": uuid, "name": name});
            if self.list == List::Banned {
                e["created"] = timestamp(SystemTime::now()).into();
                e["source"] = "InstanceForge".into();
                e["expires"] = "forever".into();
                e["reason"] = if self.reason.is_empty() { "Banned by an operator." } else { &self.reason }.into();
            }
            entry = Some(e);
        }
        // Eine kaputte Liste nicht stillschweigend durch eine leere ersetzen
        let mut all = read(dir, self.list)?.ok_or_else(|| Error::conflict(format!("{} ist beschädigt, bitte im Dateimanager prüfen", self.list.file())))?;
        all.retain(|x| !self.is(x));
        all.extend(entry);
        dir.write(self.list.file(), &serde_json::to_vec_pretty(&all).map_err(Error::internal)?)
    }

    fn is(&self, entry: &Value) -> bool { name(entry).is_some_and(|n| n.eq_ignore_ascii_case(&self.name)) }
}

fn valid_name(n: &str) -> bool { (1..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') }

/// Schreibweise und UUID, wie Minecraft sie selbst eintragen würde.
async fn lookup(http: &reqwest::Client, mojang: &str, name: &str) -> Result<(String, String)> {
    let offline = |e: reqwest::Error| { tracing::warn!("Mojang: {e}"); gateway("Mojang ist nicht erreichbar, Internetverbindung prüfen") };
    let res = http.get(format!("{mojang}{name}")).timeout(Duration::from_secs(20)).send().await.map_err(offline)?;
    match res.status() {
        StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => return Err(Error::not_found(format!("Es gibt keinen Minecraft-Spieler namens {name}"))),
        s if !s.is_success() => return Err(gateway(format!("Mojang antwortet gerade nicht (Fehler {}), bitte später erneut versuchen", s.as_u16()))),
        _ => {}
    }
    let j: Value = res.json().await.map_err(offline)?;
    match (j["name"].as_str(), j["id"].as_str()) {
        (Some(n), Some(id)) if valid_name(n) && id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) => Ok((n.into(), dashes(id))),
        _ => Err(gateway("Die Antwort von Mojang ist nicht lesbar")),
    }
}

fn offline_uuid(name: &str) -> String {
    let mut h: [u8; 16] = md5::Md5::digest(format!("OfflinePlayer:{name}")).into();
    h[6] = h[6] & 0x0f | 0x30;
    h[8] = h[8] & 0x3f | 0x80;
    dashes(&h.iter().map(|b| format!("{b:02x}")).collect::<String>())
}
fn dashes(h: &str) -> String { [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-") }

/// `2026-12-24 21:16:05 +0000`, das Format von Minecraft, immer in UTC.
fn timestamp(t: SystemTime) -> String {
    let s = t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let (mut day, mut year) = (s / 86400, 1970);
    let leap = |y: u64| y.is_multiple_of(4) && !y.is_multiple_of(100) || y.is_multiple_of(400);
    while day >= 365 + leap(year) as u64 { day -= 365 + leap(year) as u64; year += 1; }
    let mut month = 0;
    for len in [31, 28 + leap(year) as u64, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        month += 1;
        if day < len { break; }
        day -= len;
    }
    format!("{year}-{month:02}-{:02} {:02}:{:02}:{:02} +0000", day + 1, s / 3600 % 24, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TestDir;
    use axum::{Json, extract::Path as P, routing::get};

    fn req(list: &str, name: &str, remove: bool, reason: &str) -> Request { Request { list: list.into(), name: name.into(), remove, reason: Some(reason.into()) } }

    #[test]
    fn ids_and_times() {
        // Bekannter Wert für Notch im Offline-Modus
        assert_eq!(offline_uuid("Notch"), "b50ad385-829d-3141-a216-7e7d7539ba7f");
        for (s, want) in [(0, "1970-01-01 00:00:00 +0000"), (951782400, "2000-02-29 00:00:00 +0000"), (1798146965, "2026-12-24 21:16:05 +0000"), (1735689599, "2024-12-31 23:59:59 +0000")] {
            assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(s)), want);
        }
    }

    #[test]
    fn console() {
        let t = TestDir::new();
        let d = t.dir();
        d.write("banned-players.json", br#"[{"name": "Jeb_", "uuid": "x"}]"#).unwrap();
        let cmd = |r: Request| Change::new(&d, &r).map(|c| c.command()).map_err(|e| e.to_string());
        assert_eq!(cmd(req("whitelist", " Notch ", false, "x")).unwrap(), "whitelist add Notch");
        assert_eq!(cmd(req("banned", "Grumm", false, "böse\nop Grumm")).unwrap(), "ban Grumm böse op Grumm");
        assert_eq!(cmd(req("banned", "Grumm", false, "")).unwrap(), "ban Grumm");
        assert_eq!(cmd(req("banned", "jeb_", true, "x")).unwrap(), "pardon jeb_");
        assert_eq!(cmd(req("banned", "jeb_", false, "")).unwrap_err(), "jeb_ steht schon auf der Liste");
        assert_eq!(cmd(req("whitelist", "Notch", true, "")).unwrap_err(), "Notch steht nicht auf der Liste");
        assert_eq!(cmd(req("ops", "Notch", false, "")).unwrap_err(), "Unbekannte Liste");
        for n in ["", "a\nop b", "a b", "@a", "abcdefghijklmnopq", "ä"] { assert!(cmd(req("whitelist", n, false, "")).is_err(), "{n}"); }
        let c = Change::new(&d, &req("whitelist", "notch", false, "")).unwrap();
        assert!(!c.applied(&d).unwrap());
        d.write("whitelist.json", br#"[{"name": "Notch"}]"#).unwrap();
        assert!(c.applied(&d).unwrap());
    }

    #[tokio::test]
    async fn stopped_server() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", l.local_addr().unwrap());
        let app = axum::Router::new().route("/{n}", get(async |P(n): P<String>| match n.as_str() {
            "notch" => Ok(Json(json!({"id": "069a79f444e94726a5befca90e38aaf5", "name": "Notch"}))),
            "kaputt" => Err(StatusCode::TOO_MANY_REQUESTS),
            _ => Err(StatusCode::NOT_FOUND),
        }));
        tokio::spawn(async move { axum::serve(l, app).await });
        let t = TestDir::new();
        let (d, store, http) = (t.dir(), t.0.join("p"), reqwest::Client::new());
        let run = async |r: Request| -> Result<()> { Change::new(&d, &r)?.save_with(&http, &base, &d, &store).await };

        d.write("whitelist.json", br#"[{"uuid": "nur-uuid"}]"#).unwrap();
        run(req("whitelist", "notch", false, "")).await.unwrap();
        let file = |f: &str| serde_json::from_slice::<Value>(&d.read(f, MAX).unwrap()).unwrap();
        assert_eq!(file("whitelist.json"), json!([{"uuid": "nur-uuid"}, {"uuid": "069a79f4-44e9-4726-a5be-fca90e38aaf5", "name": "Notch"}]));
        assert!(matches!(run(req("whitelist", "gibtsnicht", false, "")).await, Err(Error::User(StatusCode::NOT_FOUND, _))));
        assert!(matches!(run(req("whitelist", "kaputt", false, "")).await, Err(Error::User(StatusCode::BAD_GATEWAY, _))));

        d.write("server.properties", b"online-mode=false\nwhite-list=true\n").unwrap();
        run(req("banned", "Grumm", false, "böse")).await.unwrap();
        run(req("banned", "Ohne", false, "")).await.unwrap();
        let b = file("banned-players.json");
        assert_eq!((b[0]["uuid"].as_str().unwrap(), &b[0]["reason"], &b[0]["expires"], &b[1]["reason"]), (offline_uuid("Grumm").as_str(), &json!("böse"), &json!("forever"), &json!("Banned by an operator.")));
        let p = serde_json::to_value(players(&d, &store).unwrap()).unwrap();
        assert_eq!(p, json!({"enabled": true, "whitelist": [{"name": "Notch", "reason": ""}], "banned": [{"name": "Grumm", "reason": "böse"}, {"name": "Ohne", "reason": "Banned by an operator."}]}));
        run(req("whitelist", "NOTCH", true, "")).await.unwrap();
        assert_eq!(file("whitelist.json"), json!([{"uuid": "nur-uuid"}]));

        d.write("whitelist.json", b"[{kaputt").unwrap();
        assert!(players(&d, &store).unwrap().whitelist.is_empty());
        assert!(run(req("whitelist", "Neu", false, "")).await.is_err());
        assert_eq!(d.read("whitelist.json", MAX).unwrap(), b"[{kaputt");
    }

    #[tokio::test]
    #[ignore = "braucht Internet"]
    async fn live_lookup() {
        let http = reqwest::Client::new();
        assert_eq!(lookup(&http, MOJANG, "notch").await.unwrap(), ("Notch".into(), "069a79f4-44e9-4726-a5be-fca90e38aaf5".into()));
        assert!(matches!(lookup(&http, MOJANG, "zzqqxx_nope1").await, Err(Error::User(StatusCode::NOT_FOUND, _))));
    }
}
