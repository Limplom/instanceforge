//! Auslastung des ganzen Rechners.
use crate::{auth::User, error::{Error, Result}, state::AppState};
use axum::{Json, extract::State};
use serde_json::{Value, json};
use std::sync::Mutex;

pub fn cores() -> u32 { std::thread::available_parallelism().map_or(1, |n| n.get() as u32) }

/// (benutzt, gesamt) in Bytes.
pub fn memory() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.split_whitespace().next()?.parse::<u64>().ok()).map(|kb| kb * 1024);
    let total = get("MemTotal:")?;
    Some((total.saturating_sub(get("MemAvailable:")?), total))
}

/// CPU-Last in Prozent seit dem letzten Aufruf.
fn cpu() -> Option<f64> {
    static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let v: Vec<u64> = text.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    let (total, idle) = (v.iter().sum::<u64>(), v.get(3)? + v.get(4)?);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (dt, di) = (total.saturating_sub(last.0), idle.saturating_sub(last.1));
    *last = (total, idle);
    (dt > 0).then(|| (100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0))
}

/// Nur für Admins. Alle anderen sehen CPU und RAM der Server, die für sie freigegeben sind.
pub async fn stats(State(state): State<AppState>, user: User) -> Result<Json<Value>> {
    user.require_admin()?;
    let d = rustix::fs::statvfs(&state.config.data).map_err(|e| Error::internal(std::io::Error::from(e)))?;
    let (ram, total) = memory().unwrap_or_default();
    Ok(Json(json!({
        "cpu": cpu().unwrap_or(0.0), "cores": cores(), "ram": [ram, total],
        "disk": [(d.f_blocks - d.f_bfree) * d.f_frsize, d.f_blocks * d.f_frsize],
    })))
}
