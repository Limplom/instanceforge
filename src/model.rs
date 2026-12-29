use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role { Admin, User }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind { Paper, Vanilla, Fabric, Forge, Neoforge, Manual, Steam, Bedrock, Pumpkin }
impl Kind {
    /// Java Edition: `server.properties`, Spielerlisten und Konsole von Minecraft. Alle anderen beschreibt `games/*.json`.
    pub fn java(self) -> bool { !matches!(self, Self::Steam | Self::Bedrock | Self::Pumpkin) }
}

/// Zustand, wie ihn die Oberfläche kennt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State { Stopped, Starting, Running, Stopping, Restarting, Installing, Updating, Backup, Restoring }

/// Dauerhafte Einstellungen eines Servers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerSpec {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Schlüssel im Spielekatalog der Oberfläche, bestimmt das Bild.
    pub game: String,
    #[serde(default)]
    pub version: String,
    pub port: u16,
    /// Arbeitsspeicher in GB: Java-Heap bei Minecraft, sonst Obergrenze des Containers. None = unbegrenzt.
    pub ram: Option<u32>,
    pub cores: Option<u32>,
    /// So viele GB darf der Serverordner belegen. None = keine eigene Grenze.
    #[serde(default)]
    pub disk: Option<u32>,
    /// Loader-Version oder Paper-Build, der installiert ist.
    #[serde(default)]
    pub installed: Option<String>,
    /// Von einem Modpack festgelegte Loader-Version. None = die neueste passende.
    #[serde(default)]
    pub loader: Option<String>,
    /// Eigener Startbefehl (`Manual` und `Steam`), `{PORT}` wird ersetzt. Läuft wie alles andere nur im Container.
    #[serde(default)]
    pub cmd: Option<String>,
    /// Gewählte Java-Hauptversion (nur `Manual`), sonst nach der Minecraft-Version.
    #[serde(default)]
    pub java: Option<u32>,
    /// Weitere Ports, mit Komma getrennt: `27016` fest, `+1` neben dem Hauptport. Geprüft durch `extra_ports`.
    #[serde(default)]
    pub ports: String,
    /// Lief der Server, bevor der Rechner aus war, danach wieder starten. None = ja.
    #[serde(default)]
    pub autostart: Option<bool>,
    /// Nur bei `Steam` belegt.
    #[serde(flatten)]
    pub steam: SteamSpec,
}

/// Was einen Steam-Server ausmacht. Jedes Feld darf fehlen.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamSpec {
    pub appid: Option<u32>,
    /// Spiel innerhalb von App 90 (Half-Life-Server).
    #[serde(rename = "mod")]
    pub mod_: Option<String>,
    /// Beta-Zweig.
    pub beta: Option<String>,
    /// Beim Start nach Updates suchen. None = ja.
    pub autoupdate: Option<bool>,
    /// Profil, mit dessen Steam-Konto geladen wird. None = ohne Konto. `-`: Das Profil gibt es nicht mehr.
    pub account: Option<String>,
}

impl ServerSpec {
    /// Alle Ports, die von außen erreichbar sind. Die festen des Spiels gehören immer dazu.
    pub fn all_ports(&self) -> Vec<u16> {
        let mut all: Vec<u16> = Some(self.port).filter(|p| *p > 0).into_iter().chain(extra_ports(&self.ports, self.port).unwrap_or_default()).chain(crate::games::fixed_ports(self)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
}

/// `None`, wenn die Angabe ungültig ist.
pub fn extra_ports(text: &str, port: u16) -> Option<Vec<u16>> {
    let parts: Vec<&str> = text.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() > 20 { return None; }
    parts.into_iter().map(|p| match p.strip_prefix('+') {
        Some(n) if port > 0 && n.starts_with(|c: char| c.is_ascii_digit()) => port.checked_add(n.parse().ok()?),
        Some(_) => None,
        None => p.parse().ok().filter(|n| *n > 0),
    }).collect()
}

#[cfg(test)]
#[test]
fn ports() {
    assert_eq!(extra_ports("27016, +1 ,", 2456), Some(vec![27016, 2457]));
    assert_eq!(extra_ports("", 0), Some(vec![]));
    for bad in ["0", "65536", "a", "+", "++1", "-1", "1 2", "+65000", &"1,".repeat(21)] { assert_eq!(extra_ports(bad, 2456), None, "{bad}"); }
    assert_eq!(extra_ports("+1", 0), None);
}

/// Servernamen werden zu Ordner- und Containernamen.
pub fn valid_server_name(n: &str) -> bool {
    (1..=32).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
