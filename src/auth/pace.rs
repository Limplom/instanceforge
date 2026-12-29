//! Bremse für Aktionen je Benutzer. Ohne sie ließe sich das Protokoll in Minuten durchspülen. Wer nacheinander arbeitet, wird
//! nur langsamer und nie abgewiesen. Reines Ansehen zählt nicht.
use super::Error;
use axum::http::StatusCode;
use std::{collections::HashMap, sync::Mutex, time::{Duration, Instant}};

/// Auf Dauer fünf Aktionen je Sekunde …
const STEP: Duration = Duration::from_millis(200);
/// … davor tausend auf einmal.
const FREE: Duration = Duration::from_secs(200);
/// Länger wartet niemand, sonst sammeln sich offene Anfragen an.
const PATIENCE: Duration = Duration::from_secs(10);
/// So oft steht im Protokoll, dass gebremst wird.
const NOTE: Duration = Duration::from_secs(600);

/// Je Benutzer: bis wann seine Aktionen reichen und wann zuletzt ein Hinweis kam.
#[derive(Default)]
pub struct Pace(Mutex<HashMap<String, (Instant, Option<Instant>)>>);

impl Pace {
    /// Wie lange diese Aktion warten muss (`None`: abweisen) und ob das jetzt ins Protokoll gehört.
    pub(super) fn next(&self, user: &str, now: Instant) -> (Option<Duration>, bool) {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if all.len() > 1000 { all.retain(|_, x| x.0 > now); }
        let (until, noted) = all.entry(user.to_owned()).or_insert((now, None));
        *until = (*until).max(now);
        let wait = (*until - now).saturating_sub(FREE);
        let note = !wait.is_zero() && noted.is_none_or(|t| now.duration_since(t) >= NOTE);
        if note { *noted = Some(now); }
        if wait > PATIENCE { return (None, note); }
        *until += STEP;
        (Some(wait), note)
    }
}

pub(super) fn too_many() -> Error { Error::User(StatusCode::TOO_MANY_REQUESTS, "Zu viele Aktionen auf einmal. Bitte kurz warten".into()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_floods_are_slowed_down() {
        let (p, start) = (Pace::default(), Instant::now());
        for i in 0..=1000 { assert_eq!(p.next("eva", start), (Some(Duration::ZERO), false), "{i}"); }
        assert_eq!(p.next("eva", start), (Some(STEP), true));
        assert_eq!(p.next("eva", start), (Some(STEP * 2), false), "ein Hinweis genügt");
        assert_eq!(p.next("anna", start), (Some(Duration::ZERO), false), "andere merken nichts");
        let refused = (0..100).filter(|_| p.next("eva", start).0.is_none()).count();
        assert_eq!(refused, 52, "höchstens zehn Sekunden warten");
        // Nacheinander: nie abgewiesen
        let mut now = start + PATIENCE;
        for _ in 0..2000 { now += p.next("eva", now).0.unwrap(); }
        assert!((398..=402).contains(&(now - start - PATIENCE).as_secs()));
        assert_eq!(p.next("eva", now + Duration::from_secs(400)), (Some(Duration::ZERO), false), "nach einer Pause wieder frei");
    }
}
