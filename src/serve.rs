//! Verbindungen annehmen. `axum::serve` kennt weder Zeitgrenzen noch Höchstzahlen: Wer ohne Konto viele Verbindungen
//! öffnet und nichts oder nur halbe Anfragen schickt, nähme dem Panel sonst alle Dateideskriptoren.
use axum::{Router, extract::ConnectInfo};
use hyper::{body::Incoming, server::conn::http1, service::{Service, service_fn}};
use hyper_util::{rt::{TokioIo, TokioTimer}, service::TowerToHyperService};
use rustix::process::{Resource, getrlimit};
use std::{collections::HashMap, net::{IpAddr, SocketAddr}, sync::{Arc, Mutex, MutexGuard}, time::Duration};
use tokio::net::TcpListener;

/// So lange darf der Kopf einer Anfrage brauchen, und so lange bleibt eine unbenutzte Verbindung offen.
const HEAD: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 30_000 });
const TOTAL: usize = 2000;
/// Je Adresse, bei IPv6 je Anschluss. Der Reverse-Proxy auf diesem Rechner spricht für viele.
const PER_ADDRESS: usize = 200;

#[derive(Default)]
struct Open { total: usize, by: HashMap<IpAddr, usize> }

/// Platz für eine Verbindung, bis zum Verwerfen.
struct Slot { open: Arc<Mutex<Open>>, from: IpAddr }

/// Bei IPv6 gehört einem Anschluss ein ganzes /64.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() { IpAddr::V6(a) => IpAddr::V6((u128::from(a) >> 64 << 64).into()), v4 => v4 }
}

fn lock(open: &Mutex<Open>) -> MutexGuard<'_, Open> { open.lock().unwrap_or_else(|e| e.into_inner()) }

impl Slot {
    /// `own`: kommt vom selben Rechner, also vielleicht vom Reverse-Proxy.
    fn take(open: &Arc<Mutex<Open>>, from: IpAddr, own: bool, total: usize) -> Option<Self> {
        let from = network(from);
        let mut o = lock(open);
        let mine = o.by.get(&from).copied().unwrap_or(0);
        if o.total >= total || mine >= PER_ADDRESS && !own { return None; }
        o.total += 1;
        o.by.insert(from, mine + 1);
        Some(Self { open: open.clone(), from })
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        let mut o = lock(&self.open);
        o.total -= 1;
        if let Some(n) = o.by.get_mut(&self.from) {
            *n -= 1;
            if *n == 0 { o.by.remove(&self.from); }
        }
    }
}

/// So viele Verbindungen passen. Die Hälfte der Dateideskriptoren bleibt für Datenbank, Serverdateien und Docker.
fn room() -> usize { TOTAL.min(getrlimit(Resource::Nofile).current.map_or(TOTAL, |n| usize::try_from(n / 2).unwrap_or(TOTAL))) }

pub async fn run(listener: TcpListener, app: Router) {
    let (open, total) = (Arc::<Mutex<Open>>::default(), room());
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            // Meist hat nur die Gegenseite aufgegeben. Fehlen Dateideskriptoren, hilft kurzes Warten
            Err(e) => { tracing::debug!("Verbindung nicht angenommen: {e}"); tokio::time::sleep(Duration::from_millis(100)).await; continue }
        };
        let own = peer.ip().is_loopback() || stream.local_addr().is_ok_and(|a| a.ip() == peer.ip());
        let Some(slot) = Slot::take(&open, peer.ip(), own, total) else { continue };
        tokio::spawn(connection(stream, peer, app.clone(), slot));
    }
}

async fn connection(stream: tokio::net::TcpStream, peer: SocketAddr, app: Router, _slot: Slot) {
    let app = TowerToHyperService::new(app);
    let service = service_fn(move |mut request: hyper::Request<Incoming>| {
        request.extensions_mut().insert(ConnectInfo(peer));
        app.call(request)
    });
    let served = http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(HEAD).serve_connection(TokioIo::new(stream), service).await;
    if let Err(e) = served { tracing::debug!("{peer}: {e}"); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, time::{sleep, timeout}};

    #[tokio::test]
    async fn half_requests_and_idle_connections_end() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        let app = Router::new().route("/", get(async |ConnectInfo(a): ConnectInfo<SocketAddr>| a.ip().to_string()))
            // Eine lange Antwort zählt nicht als untätig
            .route("/lang", get(async || { sleep(HEAD * 2).await; "fertig" }));
        tokio::spawn(run(l, app));
        let talk = async |send: &str| {
            let mut s = TcpStream::connect(at).await.unwrap();
            s.write_all(send.as_bytes()).await.unwrap();
            let mut got = String::new();
            timeout(HEAD * 10, s.read_to_string(&mut got)).await.expect("Verbindung bleibt offen").unwrap();
            got
        };
        assert!(!talk("").await.contains("200"));
        assert!(!talk("GET / HTTP/1.1\r\nHost: x\r\n").await.contains("200"));
        assert!(talk("GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.ends_with("127.0.0.1"));
        assert!(talk("GET /lang HTTP/1.1\r\nHost: x\r\n\r\n").await.ends_with("fertig"));
    }

    #[test]
    fn places_are_limited_and_come_back() {
        let open = Arc::default();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mut held: Vec<_> = (0..PER_ADDRESS).map(|_| Slot::take(&open, ip("192.0.2.1"), false, 1000).unwrap()).collect();
        assert!(Slot::take(&open, ip("192.0.2.1"), false, 1000).is_none());
        assert!(Slot::take(&open, ip("192.0.2.2"), false, 1000).is_some(), "andere Adressen kommen durch");
        held.pop();
        assert!(Slot::take(&open, ip("192.0.2.1"), false, 1000).is_some());
        held.extend((0..=PER_ADDRESS).map(|_| Slot::take(&open, ip("127.0.0.1"), true, 1000).expect("Reverse-Proxy")));
        assert!(Slot::take(&open, ip("192.0.2.2"), false, held.len()).is_none(), "insgesamt voll");
        held.clear();
        let o = lock(&open);
        assert_eq!((o.total, o.by.len()), (0, 0));
    }
}
