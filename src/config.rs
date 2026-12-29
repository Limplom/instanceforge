use std::{net::SocketAddr, os::unix::fs::PermissionsExt, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    /// Ordner für Datenbank, Serverdateien und Backups.
    pub data: PathBuf,
    pub listen: SocketAddr,
    /// Stand des Hilfsdienstes `https.sh`. Nur da, wenn `install.sh` das Panel eingerichtet hat.
    pub https: Option<PathBuf>,
    /// Ebenso der von `netguard.sh`.
    pub netguard: Option<PathBuf>,
}

pub fn data_dir() -> PathBuf { std::env::var("INSTANCEFORGE_DATA").unwrap_or_else(|_| "data".into()).into() }

impl Config {
    /// Kennung dieses Panels für seine Container. Einmal gewürfelt, damit sich zwei Panels auf einem Rechner nie in die Quere kommen.
    pub fn instance(&self) -> std::io::Result<String> {
        let path = self.data.join("instance");
        match std::fs::read_to_string(&path) {
            Ok(id) => Ok(id.trim().to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let id = format!("instanceforge-{:08x}", rand::random::<u32>());
                std::fs::write(&path, &id)?;
                Ok(id)
            }
            Err(e) => Err(e),
        }
    }

    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let data = data_dir();
        std::fs::create_dir_all(&data)?;
        // Enthält Passwort-Hashes und Zugangsdaten: nur für den Benutzer des Panels lesbar
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))?;
        Ok(Self {
            data: data.canonicalize()?,
            listen: std::env::var("INSTANCEFORGE_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into()).parse()?,
            https: std::env::var_os("INSTANCEFORGE_HTTPS").map(Into::into),
            netguard: std::env::var_os("INSTANCEFORGE_NETGUARD").map(Into::into),
        })
    }
}
