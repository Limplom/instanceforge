//! Container-Laufzeit. Der Rest des Panels kennt nur diese Schnittstelle, nie Docker oder Podman selbst.
pub mod docker;

use crate::error::Result;
use async_trait::async_trait;
use futures_util::stream::BoxStream;
use std::{net::SocketAddr, path::PathBuf};
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct ContainerSpec {
    /// Servername; die Laufzeit macht daraus den Containernamen und ein Label.
    pub server: String,
    pub image: String,
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Einziger beschreibbarer Ordner: Serverdateien, im Container unter /server.
    pub files: PathBuf,
    /// Ordner mit der Steam-Anmeldung eines Profils, im Container unter /account und zugleich HOME. Nur für Aufträge,
    /// die ausschließlich eigene Programme ausführen; `start` lehnt ihn ab. Der Arbeitsordner ist dann `/`, weil
    /// SteamCMD Bibliotheken auch im Arbeitsordner sucht und der Spielserver in /server welche ablegen kann.
    pub account: Option<PathBuf>,
    /// Port, der als TCP und UDP nach außen geht.
    pub ports: Vec<u16>,
    pub memory_bytes: Option<u64>,
    pub cores: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    /// Seit dem Start auf die Platte geschrieben. 0, wo die Laufzeit es nicht weiß.
    pub written_bytes: u64,
}

#[async_trait]
pub trait Runtime: Send + Sync {
    /// Container anlegen und starten. Ein alter, beendeter Container gleichen Namens wird ersetzt.
    async fn start(&self, spec: &ContainerSpec) -> Result<()>;
    /// Einmaligen Auftrag (z. B. Installation) ausführen; `line` erhält die Ausgabe. Rückgabe: Exit-Code.
    async fn run(&self, spec: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64>;
    /// Auftrag mit Terminal, für Rückfragen: `output` erhält die Ausgabe roh und sofort, was in `input` ankommt, geht
    /// an die Standardeingabe. Die Ausgabe wird nirgends aufgezeichnet. Verwerfen bricht ab, `remove` wartet das ab.
    async fn talk(&self, spec: &ContainerSpec, input: mpsc::Receiver<String>, output: mpsc::Sender<Vec<u8>>) -> Result<i64>;
    /// Zeile an die Standardeingabe senden.
    async fn input(&self, server: &str, text: &str) -> Result<()>;
    /// Ausgabe ab jetzt, mit den letzten `tail` Zeilen davor. Endet mit dem Container.
    async fn output(&self, server: &str, tail: usize) -> Result<BoxStream<'static, String>>;
    async fn is_running(&self, server: &str) -> Result<bool>;
    /// Auf das Ende warten. Rückgabe: Exit-Code.
    async fn wait(&self, server: &str) -> Result<i64>;
    /// Hat der Kernel im beendeten Container etwas abgebrochen, weil der RAM nicht reichte?
    async fn out_of_memory(&self, server: &str) -> Result<bool>;
    /// Strg-C: sauberes Ende für Server ohne Konsolenbefehl dafür (Steam).
    async fn interrupt(&self, server: &str) -> Result<()>;
    async fn kill(&self, server: &str) -> Result<()>;
    /// Container samt Ausgabe entfernen, auch wenn er läuft. Für das Löschen eines Servers.
    async fn remove(&self, server: &str) -> Result<()>;
    async fn usage(&self, server: &str) -> Result<Option<Usage>>;
    /// Unter welchen Adressen der Rechner einen Port des laufenden Servers erreicht, die beste zuerst. Leer: gar nicht.
    /// `published`: Der Port ist nach außen freigegeben.
    async fn reach(&self, server: &str, port: u16, published: bool) -> Result<Vec<SocketAddr>>;
    /// Namen aller laufenden Server, damit das Panel sie nach einem Neustart wiederfindet.
    async fn running(&self) -> Result<Vec<String>>;
}
