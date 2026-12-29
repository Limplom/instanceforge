use crate::{config::Config, db::Db, runtime::Runtime, servers::Manager};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);
pub struct Inner {
    pub config: Config,
    pub db: Db,
    pub http: reqwest::Client,
    pub runtime: Arc<dyn Runtime>,
    pub servers: Manager,
    pub pace: crate::auth::Pace,
    /// Neuestes Release bei GitHub, siehe `updates`.
    pub release: std::sync::Mutex<Option<[u32; 3]>>,
}
impl std::ops::Deref for AppState { type Target = Inner; fn deref(&self) -> &Inner { &self.0 } }

impl AppState {
    pub fn new(config: Config, runtime: Arc<dyn Runtime>) -> Result<Self, Box<dyn std::error::Error>> {
        let db = Db::open(&config.data.join("panel.db"))?;
        let http = reqwest::Client::builder().user_agent("instanceforge/1.0 (selfhosted)").build()?;
        Ok(Self(Arc::new(Inner { config, db, http, runtime, servers: Manager::default(), pace: Default::default(), release: Default::default() })))
    }
}
