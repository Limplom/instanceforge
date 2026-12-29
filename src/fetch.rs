//! Abrufe aus dem Internet, deren Adresse aus Modpacks, von Mod-Plattformen oder vom Benutzer stammt. Nur https.
//! Weiterleitungen werden einzeln verfolgt und jede Station genauso geprüft wie die erste. Ins lokale Netz und auf
//! den eigenen Rechner führt kein Weg: Der Namensauflöser gibt nur öffentliche Adressen heraus, und genau mit denen
//! wird verbunden. Ein Proxy würde das umgehen und wird deshalb nicht benutzt.
use crate::{error::{Error, Result}, files::{Room, explain}};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header::{ACCEPT_ENCODING, LOCATION}};
use futures_util::StreamExt;
use reqwest::{RequestBuilder, Response, Url, dns::{Addrs, Name, Resolve, Resolving}, redirect::Policy};
use serde_json::Value;
use sha2::Digest;
use std::{io::Seek, net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket}, sync::{Arc, atomic::{AtomicU64, Ordering}}, time::Duration};
use tokio::io::AsyncWriteExt;

const REDIRECTS: usize = 5;
const MAX_JSON: usize = 32 << 20;
/// So lange darf nichts ankommen.
const WAIT: Duration = Duration::from_secs(60);
/// Grenze für eine ganze Datei, damit ein tröpfelnder Rechner den Server nicht ewig belegt.
const TOTAL: Duration = Duration::from_secs(3600);

/// Quellen, die das Modrinth-Format erlaubt, und die Server von CurseForge.
pub const PACK_HOSTS: &[&str] = &[
    "cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com",
    "edge.forgecdn.net", "mediafilez.forgecdn.net", "mediafiles.forgecdn.net",
    // Dorthin leitet github.com bei Dateien aus Releases weiter
    "release-assets.githubusercontent.com", "objects.githubusercontent.com",
];

#[derive(Clone, Copy)]
pub enum Hosts {
    /// Nur diese Rechner, auch nach Weiterleitungen.
    Only(&'static [&'static str]),
    /// Jeder Rechner im Internet: für Links, die ein Admin eingibt.
    Public,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sum { Sha1(String), Sha256(String), Sha512(String) }

impl Sum {
    /// Aus `{"sha1": …, "sha512": …}`. Ohne Prüfsumme wird nichts geladen.
    pub fn from_hashes(j: &Value) -> Result<Self> {
        let get = |k: &str| j[k].as_str().map(str::to_ascii_lowercase);
        get("sha512").map(Self::Sha512).or_else(|| get("sha1").map(Self::Sha1)).ok_or_else(|| Error::bad("Zu einer Datei fehlt die Prüfsumme"))
    }
}

pub fn gateway(msg: impl Into<String>) -> Error { Error::User(StatusCode::BAD_GATEWAY, msg.into()) }
fn local() -> Error { Error::bad("Adressen im lokalen Netz sind nicht erlaubt") }
pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

#[derive(Debug, thiserror::Error)]
#[error("Adresse liegt im lokalen Netz")]
struct Local;

struct PublicOnly;
impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| public(a.ip())).collect();
            if found.is_empty() { return Err(Local.into()); }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Adresse im Internet, also weder besonderer Bereich noch dieser Rechner oder sein eigenes Netz.
fn public(ip: IpAddr) -> bool {
    let ok = match ip {
        IpAddr::V4(a) => public_v4(a),
        IpAddr::V6(a) => public_v6(a),
    };
    ok && !own_network(ip)
}

fn public_v4(a: Ipv4Addr) -> bool {
    let [x, y, z, _] = a.octets();
    !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_documentation() || x == 0 || x >= 224
        || x == 100 && (64..128).contains(&y) || x == 192 && y == 0 && z == 0 || x == 198 && (18..20).contains(&y))
}

fn public_v6(a: Ipv6Addr) -> bool {
    let s = a.segments();
    // NAT64 enthält eine IPv4-Adresse
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [.., w, x, y, z] = a.octets();
        return public_v4(Ipv4Addr::new(w, x, y, z));
    }
    // Vergeben ist nur 2000::/3. Darin ausgenommen: 2001::/23 (Teredo u. a.), 6to4 und Dokumentation
    s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8) || s[0] == 0x2002 || s[0] == 0x3fff)
}

/// Auch öffentliche Adressen können diesem Rechner oder, bei IPv6, dem Heimnetz gehören. Der Kernel verrät, von
/// welcher eigenen Adresse aus er das Ziel anspräche; `connect` schickt bei UDP nichts.
fn own_network(ip: IpAddr) -> bool {
    let any: IpAddr = if ip.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let own = UdpSocket::bind((any, 0)).and_then(|s| { s.connect((ip, 443))?; s.local_addr() });
    match (own.map(|a| a.ip()), ip) {
        (Ok(IpAddr::V6(own)), IpAddr::V6(ip)) => own.segments()[..4] == ip.segments()[..4],
        (Ok(own), _) => own == ip,
        (Err(_), _) => false, // kein Weg dorthin, die Verbindung scheitert ohnehin
    }
}

fn check(url: &Url, hosts: Hosts) -> Result<()> {
    if url.scheme() != "https" { return Err(Error::bad("Nur Links mit https:// sind erlaubt")); }
    // Adressen in Zahlenform gehen am Namensauflöser vorbei. `Url` hat Schreibweisen wie 0x7f.1 schon aufgelöst.
    let host = url.host_str().unwrap_or_default();
    if let Ok(ip) = host.trim_matches(['[', ']']).parse() && !public(ip) { return Err(local()); }
    match hosts {
        Hosts::Only(list) if !list.contains(&host) || url.port().is_some() => Err(Error::bad(format!("Nicht erlaubte Download-Quelle: {host}"))),
        _ => Ok(()),
    }
}

/// Für die Dauer eines Vorgangs, hält Verbindungen offen.
#[derive(Clone)]
pub struct Fetch(reqwest::Client, Arc<AtomicU64>);

/// `Net`: Ein neuer Versuch kann helfen.
enum Fail { Net(Error), Final(Error) }
impl From<Error> for Fail { fn from(e: Error) -> Self { Self::Final(e) } }
impl From<std::io::Error> for Fail { fn from(e: std::io::Error) -> Self { Self::Final(e.into()) } }
impl From<Fail> for Error { fn from(f: Fail) -> Self { match f { Fail::Net(e) | Fail::Final(e) => e } } }

fn failed(host: &str, e: reqwest::Error) -> Fail {
    let mut cause: Option<&dyn std::error::Error> = Some(&e);
    while let Some(c) = cause {
        if c.is::<Local>() { return Fail::Final(local()); }
        cause = c.source();
    }
    // Ohne Adresse: Links können Zugangsdaten enthalten
    tracing::warn!("{host}: {}", e.without_url());
    Fail::Net(gateway(format!("{host} ist nicht erreichbar, Internetverbindung prüfen")))
}

impl Fetch {
    pub fn new() -> Result<Self> { Self::with(HeaderMap::new()) }
    /// Bittet den Rechner, gepackt zu senden. Entpackt wird hier nichts: `save` speichert dann in der Regel gzip.
    pub fn gzipped() -> Result<Self> { Self::with(HeaderMap::from_iter([(ACCEPT_ENCODING, HeaderValue::from_static("gzip"))])) }

    fn with(headers: HeaderMap) -> Result<Self> {
        let client = reqwest::Client::builder().user_agent("instanceforge/1.0 (selfhosted)").default_headers(headers).redirect(Policy::none());
        // Nur der Debug-Build achtet auf HTTPS_PROXY: Darüber leitet tests/run.py ins nachgebaute Internet um
        let client = if cfg!(debug_assertions) { client } else { client.no_proxy() };
        client.dns_resolver(PublicOnly).connect_timeout(Duration::from_secs(20)).read_timeout(WAIT).build().map(|c| Self(c, Arc::new(u64::MAX.into()))).map_err(Error::internal)
    }
    /// Alle Dateien zusammen dürfen höchstens `left` Bytes belegen, so viel hat der Server noch frei.
    pub fn within(self, left: u64) -> Self { self.1.store(left, Ordering::Relaxed); self }

    /// Anfrage an eine feste Schnittstelle. Weiterleitungen folgt `json` nicht, damit kein Schlüssel woanders landet.
    pub fn request(&self, method: Method, url: Url) -> RequestBuilder {
        #[cfg(test)]
        let url = testing::reroute(url);
        self.0.request(method, url)
    }

    /// Antwort einer Schnittstelle. Bei einem Fehlercode ist der Inhalt `Null`.
    pub async fn json(&self, host: &str, request: RequestBuilder) -> Result<(StatusCode, Value)> {
        let res = request.timeout(WAIT).send().await.map_err(|e| failed(host, e))?;
        let status = res.status();
        if !status.is_success() { return Ok((status, Value::Null)); }
        let (mut data, mut body) = (Vec::new(), res.bytes_stream());
        while let Some(part) = body.next().await {
            data.extend_from_slice(&part.map_err(|e| failed(host, e))?);
            if data.len() > MAX_JSON { return Err(gateway(format!("Die Antwort von {host} ist unerwartet groß"))); }
        }
        Ok((status, serde_json::from_slice(&data).map_err(|_| gateway(format!("Die Antwort von {host} ist nicht lesbar")))?))
    }

    async fn open(&self, url: &str, hosts: Hosts) -> std::result::Result<(String, Response), Fail> {
        let mut url = Url::parse(url).map_err(|_| Error::bad("Ungültige Adresse"))?;
        for _ in 0..=REDIRECTS {
            check(&url, hosts)?;
            let host = url.host_str().unwrap_or_default().to_owned();
            let res = self.request(Method::GET, url.clone()).timeout(TOTAL).send().await.map_err(|e| failed(&host, e))?;
            let status = res.status();
            if status.is_success() { return Ok((host, res)); }
            let target = if status.is_redirection() { res.headers().get(LOCATION).and_then(|l| l.to_str().ok()) } else { None };
            let Some(target) = target else {
                let e = gateway(format!("{host} antwortet mit Fehler {}", status.as_u16()));
                return Err(if status.is_server_error() || status == 429 { Fail::Net(e) } else { Fail::Final(e) });
            };
            url = url.join(target).map_err(|_| Error::bad("Ungültige Weiterleitung"))?;
        }
        Err(Fail::Final(gateway("Zu viele Weiterleitungen")))
    }

    /// Datei laden und prüfen, bei Störungen bis zu dreimal. Rückgabe: Größe. Der Aufrufer verwirft `file` bei einem Fehler.
    pub async fn save(&self, url: &str, hosts: Hosts, sum: Option<&Sum>, max: u64, file: std::fs::File) -> Result<u64> {
        for wait in [0, 1] {
            match self.save_once(url, hosts, sum, max, &file).await {
                Err(Fail::Net(_)) => tokio::time::sleep(Duration::from_secs(1 + wait)).await,
                r => return r.map_err(Into::into),
            }
        }
        self.save_once(url, hosts, sum, max, &file).await.map_err(Into::into)
    }

    async fn save_once(&self, url: &str, hosts: Hosts, sum: Option<&Sum>, max: u64, file: &std::fs::File) -> std::result::Result<u64, Fail> {
        let (host, res) = self.open(url, hosts).await?;
        let mut file = file.try_clone()?;
        file.set_len(0)?;
        file.rewind()?;
        let mut room = Room::within(file.try_clone()?, self.1.load(Ordering::Relaxed));
        let (mut out, mut body) = (tokio::fs::File::from_std(file), res.bytes_stream());
        let (mut sha1, mut sha256, mut sha512, mut size) = (sha1::Sha1::new(), sha2::Sha256::new(), sha2::Sha512::new(), 0);
        while let Some(part) = body.next().await {
            let part = part.map_err(|e| failed(&host, e))?;
            size += part.len() as u64;
            if size > max { return Err(Error::bad(format!("Die Datei ist größer als {} MB", max >> 20)).into()); }
            match sum { Some(Sum::Sha1(_)) => sha1.update(&part), Some(Sum::Sha256(_)) => sha256.update(&part), Some(Sum::Sha512(_)) => sha512.update(&part), None => {} }
            room.need(part.len()).map_err(explain)?;
            out.write_all(&part).await.map_err(explain)?;
        }
        out.flush().await.map_err(explain)?;
        let ok = match sum {
            Some(Sum::Sha1(want)) => hex(&sha1.finalize()) == *want,
            Some(Sum::Sha256(want)) => hex(&sha256.finalize()) == *want,
            Some(Sum::Sha512(want)) => hex(&sha512.finalize()) == *want,
            None => true,
        };
        let _ = self.1.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| Some(left.saturating_sub(size)));
        if ok { Ok(size) } else { Err(gateway("Prüfsumme stimmt nicht").into()) }
    }
}

/// Nachgebautes Internet: Nach allen Prüfungen gehen Anfragen an `https://rechner/pfad` stattdessen an
/// `http://127.0.0.1:…/rechner/pfad`. Gilt nur für den Thread des Tests.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::cell::Cell;
    thread_local!(static NET: Cell<Option<SocketAddr>> = const { Cell::new(None) });

    pub async fn internet(routes: axum::Router) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        NET.set(Some(l.local_addr().unwrap()));
        tokio::spawn(async move { axum::serve(l, routes).await });
    }
    pub(super) fn reroute(url: Url) -> Url {
        let Some(net) = NET.get() else { return url };
        let query = url.query().map_or(String::new(), |q| format!("?{q}"));
        Url::parse(&format!("http://{net}/{}{}{query}", url.host_str().unwrap(), url.path())).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, response::Redirect, routing::get};

    async fn save(url: &str, hosts: Hosts, sum: Option<Sum>, max: u64) -> std::result::Result<Vec<u8>, String> {
        let t = crate::files::TestDir::new();
        let path = t.0.join("x");
        let r = Fetch::new().unwrap().save(url, hosts, sum.as_ref(), max, std::fs::File::create(&path).unwrap()).await;
        r.map(|n| { let d = std::fs::read(&path).unwrap(); assert_eq!(d.len() as u64, n); d }).map_err(|e| e.to_string())
    }

    #[test]
    fn addresses() {
        for a in ["1.1.1.1", "151.101.1.1", "100.128.0.1", "2606:4700::1111", "64:ff9b::101:101"] { assert!(public(a.parse().unwrap()), "{a}"); }
        for a in ["127.0.0.1", "10.0.0.1", "192.168.1.1", "172.16.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255", "198.18.0.1", "192.0.0.1",
            "::1", "::", "fe80::1", "fd00::1", "::ffff:127.0.0.1", "::ffff:1.1.1.1", "64:ff9b::7f00:1", "2002:7f00:1::", "2001:0:1::", "2001:db8::1", "ff02::1"] {
            assert!(!public(a.parse().unwrap()), "{a}");
        }
        assert!(own_network("127.0.0.1".parse().unwrap()));
    }

    #[tokio::test]
    async fn never_into_the_local_network() {
        // Ohne nachgebautes Internet: Hier entscheiden allein die Prüfungen. Auch über DNS
        for url in ["https://127.0.0.1/", "https://127.1/", "https://0x7f000001/", "https://2130706433/", "https://[::1]/", "https://[::ffff:192.168.0.1]/", "https://192.168.0.1:8443/x", "https://169.254.169.254/latest",
            "https://localhost/", "https://localhost.:18080/", "https://user:pw@localhost/"] {
            assert_eq!(save(url, Hosts::Public, None, 9).await.unwrap_err(), local().to_string(), "{url}");
        }
        for url in ["http://example.org/", "file:///etc/passwd", "ftp://example.org/"] {
            assert_eq!(save(url, Hosts::Public, None, 9).await.unwrap_err(), "Nur Links mit https:// sind erlaubt", "{url}");
        }
    }

    #[tokio::test]
    async fn redirects_and_checks() {
        let to = |t: &'static str| get(move || async move { Redirect::temporary(t) });
        testing::internet(Router::new()
            .route("/cdn.modrinth.com/a", get(async || "abc"))
            .route("/github.com/a", to("https://cdn.modrinth.com/a"))
            .route("/cdn.modrinth.com/rel", to("/a"))
            .route("/cdn.modrinth.com/fremd", to("https://evil.example/a"))
            .route("/cdn.modrinth.com/http", to("http://cdn.modrinth.com/a"))
            .route("/cdn.modrinth.com/kreis", to("https://cdn.modrinth.com/kreis"))
            .route("/evil.example/a", get(async || "abc"))
            .route("/evil.example/lokal", to("https://192.168.0.1/"))
            .route("/evil.example/selbst", to("http://127.0.0.1:18080/api/users"))).await;
        let only = Hosts::Only(PACK_HOSTS);
        for ok in ["https://cdn.modrinth.com/a", "https://github.com/a"] { assert_eq!(save(ok, only, None, 3).await.unwrap(), b"abc"); }
        for (url, want) in [
            ("https://evil.example/a", "Nicht erlaubte Download-Quelle: evil.example"), ("https://cdn.modrinth.com/fremd", "Nicht erlaubte Download-Quelle: evil.example"),
            ("https://cdn.modrinth.com:8443/a", "Nicht erlaubte Download-Quelle: cdn.modrinth.com"), ("https://cdn.modrinth.com.evil.example/a", "Nicht erlaubte Download-Quelle: cdn.modrinth.com.evil.example"),
            ("http://cdn.modrinth.com/a", "Nur Links mit https:// sind erlaubt"), ("https://cdn.modrinth.com/http", "Nur Links mit https:// sind erlaubt"),
            ("https://cdn.modrinth.com/kreis", "Zu viele Weiterleitungen"), ("https://cdn.modrinth.com/fehlt", "cdn.modrinth.com antwortet mit Fehler 404"),
        ] { assert_eq!(save(url, only, None, 9).await.unwrap_err(), want, "{url}"); }
        assert_eq!(save("https://evil.example/a", Hosts::Public, None, 9).await.unwrap(), b"abc");
        assert_eq!(save("https://evil.example/lokal", Hosts::Public, None, 9).await.unwrap_err(), local().to_string());
        assert!(save("https://evil.example/selbst", Hosts::Public, None, 9).await.is_err());

        assert!(save("https://cdn.modrinth.com/a", only, None, 2).await.unwrap_err().starts_with("Die Datei ist größer"));
        let tight = Fetch::new().unwrap().within(5);
        let t = crate::files::TestDir::new();
        let mut results = Vec::new();
        for _ in 0..2 { results.push(tight.save("https://cdn.modrinth.com/a", only, None, 9, std::fs::File::create(t.0.join("x")).unwrap()).await.map_err(|e| e.to_string())); }
        assert_eq!(results, [Ok(3), Err("Dafür reicht der Speicherplatz dieses Servers nicht".to_owned())], "zählt über alle Dateien");
        let sha1 = |s: &str| Some(Sum::from_hashes(&serde_json::json!({ "sha1": s })).unwrap());
        assert!(save("https://cdn.modrinth.com/a", only, sha1("A9993E364706816ABA3E25717850C26C9CD0D89D"), 9).await.is_ok());
        assert_eq!(save("https://cdn.modrinth.com/a", only, sha1("00"), 9).await.unwrap_err(), "Prüfsumme stimmt nicht");
        assert!(Sum::from_hashes(&serde_json::json!({ "md5": "x" })).is_err());
    }
}
