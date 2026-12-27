//! Verzeichnis aller Pakete einer Community. Thunderstore liefert es nur am Stück (entpackt rund 190 MB), deshalb liegt
//! es gepackt im Datenordner und wird als Datenstrom gelesen. Im Speicher bleibt nur, was Suche und Einbau brauchen.
use super::{newer, valid_id, valid_version};
use crate::{error::{Error, Result}, fetch::{Fetch, Hosts, gateway}, files::ServerDir, state::AppState};
use flate2::bufread::GzDecoder;
use serde::{Deserialize, Deserializer, de::{SeqAccess, Visitor}};
use std::{
    collections::HashMap,
    fmt,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::watch;

const MAX_AGE: Duration = Duration::from_secs(3600);
/// Nach einer Störung so lange nicht neu versuchen, solange es eine alte Fassung gibt.
const RETRY: Duration = Duration::from_secs(300);
const MAX_DOWNLOAD: u64 = 512 << 20;
const MAX_JSON: u64 = 1 << 30;

#[derive(Debug, Deserialize)]
#[serde(from = "Raw")]
pub struct Package {
    /// `Autor-Name`
    pub id: Box<str>,
    /// Neueste Fassung, auf sie beziehen sich auch die übrigen Angaben.
    pub version: Box<str>,
    pub icon: Box<str>,
    pub desc: Box<str>,
    /// Kennungen mit Fassung, durch Leerzeichen getrennt: Bei 280.000 Stück spart das viel gegenüber einer Liste.
    needs: Box<str>,
    /// Alle Fassungen zusammen.
    pub downloads: u64,
    pub size: u64,
    pub hidden: bool,
    /// Kennzeichnung durch den Autor.
    pub client: bool,
    pub server: bool,
}

impl Package {
    pub fn needs(&self) -> impl Iterator<Item = &str> { self.needs.split(' ').filter_map(|n| n.rsplit_once('-')).map(|n| n.0).filter(|id| valid_id(id)) }
}

#[derive(Deserialize)]
struct Raw {
    full_name: String,
    #[serde(default)]
    is_deprecated: bool,
    #[serde(default)]
    has_nsfw_content: bool,
    #[serde(default)]
    categories: Vec<String>,
    versions: Versions,
}
#[derive(Default, Deserialize)]
struct Version {
    version_number: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    file_size: u64,
}
#[derive(Deserialize)]
struct Older { #[serde(default)] downloads: u64 }

/// Von allen Fassungen nur die erste (neueste) ganz, von den übrigen die Downloads.
struct Versions { newest: Version, downloads: u64 }
impl<'de> Deserialize<'de> for Versions {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = Versions;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str("Liste der Fassungen") }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Versions, A::Error> {
                let newest: Version = seq.next_element()?.unwrap_or_default();
                let mut downloads = newest.downloads;
                while let Some(v) = seq.next_element::<Older>()? { downloads = downloads.saturating_add(v.downloads); }
                Ok(Versions { newest, downloads })
            }
        }
        d.deserialize_seq(List)
    }
}

impl From<Raw> for Package {
    fn from(r: Raw) -> Self {
        let (v, has) = (r.versions.newest, |c: &str| r.categories.iter().any(|x| x == c));
        Self {
            hidden: r.is_deprecated || r.has_nsfw_content,
            client: has("Client-side"),
            server: has("Server-side"),
            icon: if v.icon.starts_with("https://") { v.icon.into() } else { "".into() },
            id: r.full_name.into(), version: v.version_number.into(), desc: v.description.into(),
            needs: v.dependencies.join(" ").into(), downloads: r.versions.downloads, size: v.file_size,
        }
    }
}

pub struct Index {
    /// Meiste Downloads zuerst.
    pub all: Vec<Package>,
    by_id: HashMap<Box<str>, u32>,
    from: SystemTime,
}

impl Index {
    pub fn get(&self, id: &str) -> Option<&Package> { self.by_id.get(id).map(|i| &self.all[*i as usize]) }
    /// Gibt es etwas Neueres als `version`?
    pub fn update(&self, id: &str, version: &str) -> bool { self.get(id).is_some_and(|p| newer(&p.version, version)) }
    fn old(&self) -> bool { self.from.elapsed().map_or(true, |age| age >= MAX_AGE) }

    pub(super) fn read(from: impl Read, time: SystemTime) -> Result<Self> {
        let mut from = BufReader::with_capacity(256 << 10, from);
        let packed = from.fill_buf()?.starts_with(&[0x1f, 0x8b]);
        let json: Box<dyn Read> = if packed { Box::new(GzDecoder::new(from)) } else { Box::new(from) };
        let mut all: Vec<Package> = serde_json::from_reader(BufReader::with_capacity(256 << 10, json.take(MAX_JSON))).map_err(|e| {
            tracing::warn!("Verzeichnis von Thunderstore: {e}");
            gateway("Das Verzeichnis von Thunderstore ist nicht lesbar")
        })?;
        all.retain(|p| valid_id(&p.id) && valid_version(&p.version));
        all.sort_by_key(|p| std::cmp::Reverse(p.downloads));
        all.shrink_to_fit();
        let by_id = all.iter().zip(0..).map(|(p, i)| (p.id.clone(), i)).collect();
        Ok(Self { all, by_id, from: time })
    }
}

/// Eine Community. `loading` legt gleichzeitige Abrufe zusammen und merkt sich die letzte Störung.
pub struct Directory {
    dir: PathBuf,
    community: String,
    now: watch::Sender<Option<Arc<Index>>>,
    loading: tokio::sync::Mutex<Option<Instant>>,
}

/// Gilt für das ganze Panel. Der Schlüssel ist der Pfad, damit sich Tests nicht in die Quere kommen.
static ALL: LazyLock<Mutex<HashMap<PathBuf, Arc<Directory>>>> = LazyLock::new(Default::default);

/// Wie nach einem Neustart des Panels.
#[cfg(test)]
pub fn forget(state: &AppState) { ALL.lock().unwrap().remove(&state.config.data.join("thunderstore/valheim")); }

pub fn of(state: &AppState, community: &str) -> Arc<Directory> {
    let dir = state.config.data.join("thunderstore");
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.entry(dir.join(community)).or_insert_with(|| Arc::new(Directory { dir, community: community.into(), now: watch::Sender::new(None), loading: Default::default() })).clone()
}

impl Directory {
    fn now(&self) -> Option<Arc<Index>> { self.now.borrow().clone() }

    /// Höchstens eine Stunde alt, bei einer Störung auch älter.
    pub async fn fresh(self: &Arc<Self>) -> Result<Arc<Index>> {
        if let Some(i) = self.now().filter(|i| !i.old()) { return Ok(i); }
        // Läuft zu Ende, auch wenn der Browser die Anfrage abbricht
        let me = self.clone();
        tokio::spawn(async move { me.load().await }).await.map_err(Error::internal)?
    }

    async fn load(&self) -> Result<Arc<Index>> {
        let mut failed = self.loading.lock().await;
        if self.now().is_none() && let Ok(Some(i)) = self.stored().await { self.now.send_replace(Some(Arc::new(i))); }
        let old = self.now();
        if let Some(i) = &old && (!i.old() || failed.is_some_and(|t| t.elapsed() < RETRY)) { return Ok(i.clone()); }
        match self.download().await {
            Ok(i) => {
                let i = Arc::new(i);
                self.now.send_replace(Some(i.clone()));
                *failed = None;
                Ok(i)
            }
            Err(e) => {
                *failed = Some(Instant::now());
                old.ok_or(e)
            }
        }
    }

    /// Was gerade da ist, auch wenn es alt ist. Erneuert wird im Hintergrund.
    pub fn quick(self: &Arc<Self>) -> Option<Arc<Index>> {
        let now = self.now();
        if now.as_ref().is_none_or(|i| i.old()) {
            let me = self.clone();
            tokio::spawn(async move { me.load().await.map(drop) });
        }
        now
    }

    /// Wie `quick`, wartet aber kurz auf die gespeicherte Fassung.
    pub async fn soon(self: &Arc<Self>) -> Option<Arc<Index>> {
        if let Some(i) = self.quick() { return Some(i); }
        let mut now = self.now.subscribe();
        tokio::time::timeout(Duration::from_secs(1), now.wait_for(Option::is_some)).await.ok()?.ok()?.clone()
    }

    fn file(&self) -> String { format!("{}.json.gz", self.community) }

    async fn stored(&self) -> Result<Option<Index>> {
        let path = self.dir.join(self.file());
        blocking(move || {
            let Ok(f) = std::fs::File::open(path) else { return Ok(None) };
            let time = f.metadata()?.modified()?;
            Index::read(f, time).map(Some)
        }).await
    }

    async fn download(&self) -> Result<Index> {
        std::fs::create_dir_all(&self.dir)?;
        let (dir, temp, name) = (ServerDir::open(&self.dir)?, format!("{}.new", self.community), self.file());
        let new = dir.create(&temp)?;
        let url = format!("https://thunderstore.io/c/{}/api/v1/package/", self.community);
        Fetch::gzipped()?.save(&url, Hosts::Only(super::HOSTS), None, MAX_DOWNLOAD, new.file()?).await?;
        blocking(move || {
            new.commit()?;
            let index = Index::read(dir.open_file(&temp)?, SystemTime::now()).and_then(|i| if i.all.is_empty() { Err(gateway("Das Verzeichnis von Thunderstore ist leer")) } else { Ok(i) });
            match index {
                Ok(i) => { dir.rename(&temp, &name)?; Ok(i) }
                Err(e) => { let _ = dir.remove(&temp); Err(e) }
            }
        }).await
    }
}

pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(Error::internal)?
}
