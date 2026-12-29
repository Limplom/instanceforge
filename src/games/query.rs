//! Spielerzahl laufender Server: A2S (Steam-Serverabfrage über UDP) und die Serverliste von Minecraft (TCP).
//! Die Antworten kommen vom Spielserver und sind nicht vertrauenswürdig: Alles ist in Zeit, Größe und Länge begrenzt.
use super::{Game, Protocol, cmd, resolve_port};
use crate::{model::ServerSpec, runtime::Runtime};
use serde::Serialize;
use std::{io::{Error, ErrorKind, Result}, net::SocketAddr, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpStream, UdpSocket}, time::timeout};

const PATIENCE: Duration = Duration::from_millis(1500);
const MAX_PACKET: usize = 8 << 10;
/// So viele Pakete liest eine Abfrage höchstens, auch unpassende.
const MAX_PACKETS: usize = 64;
const MAX_JSON: usize = 256 << 10;
const MAX_NAMES: usize = 255;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Players { pub online: u32, pub max: u32, pub map: String, pub name: String, pub names: Vec<String> }

/// Einen laufenden Server fragen. `None`: Er antwortet nicht, oder das Spiel kann das nicht.
pub async fn players(runtime: &dyn Runtime, spec: &ServerSpec, game: Option<&Game>) -> Option<Players> {
    let port = port(spec, game)?;
    let addresses = runtime.reach(&spec.name, port, spec.all_ports().contains(&port)).await.unwrap_or_default();
    for to in addresses {
        let result = match game.and_then(|g| g.query.as_ref()).map(|q| q.kind) {
            _ if spec.kind.java() => minecraft(to).await,
            Some(Protocol::Java) => minecraft(to).await,
            Some(Protocol::Nethernet) => nethernet(to).await,
            Some(Protocol::Unreal2) => unreal2(to).await,
            Some(Protocol::Assetto) => assetto(to).await,
            _ => a2s(to).await,
        };
        match result { Ok(p) => return Some(p), Err(e) => tracing::debug!("{}: Abfrage an {to}: {e}", spec.name) }
    }
    None
}

/// Port der Abfrage. Ohne gibt es keine Spielerzahl.
pub fn port(spec: &ServerSpec, game: Option<&Game>) -> Option<u16> {
    if spec.kind.java() { return Some(spec.port).filter(|p| *p > 0); }
    let port = &game?.query.as_ref()?.port;
    match port.strip_prefix("arg:") {
        Some(arg) => cmd::get(&spec.cmd.as_ref()?.replace("{PORT}", &spec.port.to_string()), arg).ok()??.parse().ok().filter(|p| *p > 0),
        None => resolve_port(port, spec.port),
    }
}

fn bad(text: &str) -> Error { Error::new(ErrorKind::InvalidData, text) }
async fn limited<T>(work: impl Future<Output = Result<T>>) -> Result<T> { timeout(PATIENCE, work).await.map_err(|_| Error::from(ErrorKind::TimedOut))? }

/// Text aus fremder Hand: ohne Steuerzeichen und nicht zu lang.
fn clean(s: &str) -> String { s.chars().filter(|c| !super::format::is_control(*c)).take(100).collect::<String>().trim().into() }

// ---------- A2S ----------

/// Liest der Reihe nach aus einer Antwort.
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> { let (a, b) = self.0.split_at_checked(n).ok_or_else(|| bad("zu kurz"))?; self.0 = b; Ok(a) }
    fn byte(&mut self) -> Result<u8> { Ok(self.take(1)?[0]) }
    fn text(&mut self) -> Result<String> {
        let end = self.0.iter().position(|b| *b == 0).ok_or_else(|| bad("Text ohne Ende"))?;
        let text = clean(&String::from_utf8_lossy(self.take(end)?));
        self.byte()?;
        Ok(text)
    }
}

async fn a2s(to: SocketAddr) -> Result<Players> {
    let socket = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
    // Verbunden nimmt der Socket nur Antworten von dort an
    socket.connect(to).await?;
    let mut players = limited(ask(&socket, b"\xff\xff\xff\xffTSource Engine Query\0", b"", info)).await?;
    // CS:GO nennt auf einem leeren Server einen Platzhalter als Spieler
    if players.online == 0 { return Ok(players); }
    // Manche Spiele nennen keine Namen, dann bleibt es bei der Zahl
    players.names = limited(ask(&socket, b"\xff\xff\xff\xffU", b"\xff\xff\xff\xff", names)).await.unwrap_or_default();
    Ok(players)
}

/// Anfrage schicken; verlangt der Server eine Zahl zur Bestätigung (Challenge), damit noch einmal.
async fn ask<T>(socket: &UdpSocket, question: &[u8], challenge: &[u8], read: fn(u8, Reader) -> Option<Result<T>>) -> Result<T> {
    socket.send(&[question, challenge].concat()).await?;
    let (mut parts, mut tries) = (Vec::new(), 0);
    let mut buffer = [0; MAX_PACKET];
    for _ in 0..MAX_PACKETS {
        let n = socket.recv(&mut buffer).await?;
        let whole = match buffer[..n].split_at_checked(4) {
            Some((b"\xff\xff\xff\xff", rest)) => rest.to_vec(),
            Some((b"\xfe\xff\xff\xff", _)) => { parts.push(buffer[..n].to_vec()); match join(&parts) { Some(all) => { parts.clear(); all } None => continue } }
            _ => continue,
        };
        let Some((kind, rest)) = whole.split_first() else { continue };
        if *kind == b'A' && rest.len() >= 4 {
            tries += 1;
            if tries > 3 { return Err(bad("immer neue Challenge")); }
            socket.send(&[question, &rest[..4]].concat()).await?;
            continue;
        }
        // Verspätete Antworten auf die Frage davor übergehen
        if let Some(result) = read(*kind, Reader(rest)) { return result; }
    }
    Err(bad("zu viele Pakete"))
}

/// Geteilte Antwort zusammensetzen, sobald alle Teile da sind. Source schreibt Anzahl und Nummer in zwei Bytes und
/// danach meist die Größe, GoldSrc beides in eines. Welche Art es ist, zeigt der erste Teil: Dort folgt FF FF FF FF.
fn join(parts: &[Vec<u8>]) -> Option<Vec<u8>> {
    let id = parts.last()?.get(4..8)?;
    let mine: Vec<&Vec<u8>> = parts.iter().filter(|p| p.get(4..8) == Some(id)).collect();
    // Höchstes Bit: gepackt, das machten nur sehr alte Spiele
    let first = |head: usize, gold: bool| mine.iter().any(|p| p.get(head..head + 4) == Some(b"\xff\xff\xff\xff") && if gold { p[8] >> 4 == 0 } else { p[9] == 0 && id[3] & 0x80 == 0 });
    let (head, gold) = if first(12, false) { (12, false) } else if first(10, false) { (10, false) } else if first(9, true) { (9, true) } else { return None };
    let mine: Vec<_> = mine.iter().filter(|p| p.len() >= head).collect();
    let number = |p: &[u8]| if gold { (p[8] >> 4, p[8] & 15) } else { (p[9], p[8]) };
    let total = number(mine[0]).1;
    if total == 0 || usize::from(total) > MAX_PACKETS { return None; }
    let mut out = Vec::new();
    for want in 0..total { out.extend(mine.iter().find(|p| number(p) == (want, total))?.get(head..)?); }
    out.get(4..).map(Into::into)
}

fn info(kind: u8, mut r: Reader) -> Option<Result<Players>> {
    let mut read = |old: bool| {
        // GoldSrc nennt vorn seine Adresse, Source eine Versionsnummer
        if old { r.text()?; } else { r.byte()?; }
        let (name, map) = (r.text()?, r.text()?);
        (r.text()?, r.text()?);
        if !old { r.take(2)?; }
        Ok(Players { online: r.byte()?.into(), max: r.byte()?.into(), map, name, names: Vec::new() })
    };
    match kind { b'I' => Some(read(false)), b'm' => Some(read(true)), _ => None }
}

fn names(kind: u8, mut r: Reader) -> Option<Result<Vec<String>>> {
    if kind != b'D' { return None; }
    let mut out = Vec::new();
    // Bricht die Liste ab, gilt, was bis dahin da war
    let count = r.byte().unwrap_or(0);
    for _ in 0..count {
        let mut one = || { r.byte()?; let name = r.text()?; r.take(8)?; Ok::<_, Error>(name) };
        let Ok(name) = one() else { break };
        if !name.is_empty() { out.push(name); } // verbindet sich gerade
    }
    Some(Ok(out))
}

// ---------- Unreal 2 (Killing Floor, Red Orchestra) ----------

fn unreal_number(r: &mut Reader) -> Result<u32> { Ok(u32::from_le_bytes(r.take(4)?.try_into().map_err(|_| bad("zu kurz"))?)) }
/// Länge vorn, Nullzeichen am Ende. Ist das höchste Bit gesetzt, sind es Zeichen mit zwei Bytes.
fn unreal_text(r: &mut Reader) -> Result<String> {
    let n = usize::from(r.byte()?);
    let text = if n < 128 { r.take(n)?.iter().map(|b| char::from(*b)).collect() }
        else { String::from_utf16_lossy(&r.take((n - 128) * 2)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()) };
    // Farben stehen als ESC mit drei Zeichen dahinter mitten im Text
    let mut parts = text.split('\x1b');
    let first = parts.next().unwrap_or_default().to_owned();
    Ok(clean(&parts.fold(first, |out, p| out + &p.chars().skip(3).collect::<String>())))
}
fn unreal_info(r: &mut Reader) -> Result<Players> {
    unreal_number(r)?;
    unreal_text(r)?;
    r.take(8)?;
    let (name, map) = (unreal_text(r)?, unreal_text(r)?);
    unreal_text(r)?;
    Ok(Players { online: unreal_number(r)?, max: unreal_number(r)?, map, name, names: Vec::new() })
}
fn unreal_names(r: &mut Reader) -> Vec<String> {
    let mut out = Vec::new();
    while out.len() < MAX_NAMES {
        let mut one = || { unreal_number(r)?; let name = unreal_text(r)?; r.take(12)?; Ok::<_, Error>(name) };
        let Ok(name) = one() else { break };
        if !name.is_empty() { out.push(name); }
    }
    out
}

async fn unreal2(to: SocketAddr) -> Result<Players> {
    let socket = UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
    socket.connect(to).await?;
    // Die Antwort nennt an fünfter Stelle, worauf sie antwortet
    let ask = async |kind: u8| {
        socket.send(&[0x79, 0, 0, 0, kind]).await?;
        let mut buffer = [0; MAX_PACKET];
        for _ in 0..MAX_PACKETS {
            let n = socket.recv(&mut buffer).await?;
            if n > 5 && buffer[1..5] == [0, 0, 0, kind] { return Ok(buffer[5..n].to_vec()); }
        }
        Err(bad("zu viele Pakete"))
    };
    let mut players = unreal_info(&mut Reader(&limited(ask(0)).await?))?;
    if players.online > 0 { players.names = limited(ask(2)).await.map(|a| unreal_names(&mut Reader(&a))).unwrap_or_default(); }
    Ok(players)
}

// ---------- Assetto Corsa (HTTP mit JSON) ----------

/// HTTP/1.0, damit die Antwort am Stück kommt und die Verbindung danach endet.
async fn get_json(to: SocketAddr, path: &str) -> Result<serde_json::Value> {
    limited(async {
        let mut s = TcpStream::connect(to).await?;
        s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {to}\r\n\r\n").as_bytes()).await?;
        let mut data = Vec::new();
        s.take(MAX_JSON as u64).read_to_end(&mut data).await?;
        let body = data.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| bad("keine HTTP-Antwort"))? + 4;
        Ok(serde_json::from_slice(&data[body..])?)
    }).await
}

async fn assetto(to: SocketAddr) -> Result<Players> {
    let j = get_json(to, "/INFO").await?;
    let number = |k: &str| j[k].as_u64().and_then(|n| u32::try_from(n).ok());
    let text = |k: &str| clean(j[k].as_str().unwrap_or_default());
    let mut players = Players { online: number("clients").ok_or_else(|| bad("keine Spielerzahl"))?, max: number("maxclients").unwrap_or(0), map: text("track"), name: text("name"), names: Vec::new() };
    if players.online > 0 {
        let cars = get_json(to, "/JSON|").await.unwrap_or_default();
        let cars = cars["Cars"].as_array().map(Vec::as_slice).unwrap_or_default();
        players.names = cars.iter().filter(|c| c["IsConnected"] == true).filter_map(|c| c["DriverName"].as_str()).map(clean).filter(|n| !n.is_empty()).take(MAX_NAMES).collect();
    }
    Ok(players)
}

// ---------- Minecraft ----------

/// Bedrock seit 1.26.60: Auskunft über HTTP auf dem Hauptport. Namen nennt der Server nicht.
async fn nethernet(to: SocketAddr) -> Result<Players> {
    let j = get_json(to, "/v1/join").await?;
    let number = |k: &str| j[k].as_u64().and_then(|n| u32::try_from(n).ok());
    Ok(Players { online: number("players").ok_or_else(|| bad("keine Spielerzahl"))?, max: number("maxPlayers").unwrap_or(0), ..Default::default() })
}

fn varint(mut n: u32) -> Vec<u8> {
    let mut out = Vec::new();
    while n > 127 { out.push(n as u8 | 128); n >>= 7; }
    out.push(n as u8);
    out
}
async fn read_varint(s: &mut TcpStream) -> Result<usize> {
    let mut n = 0u32;
    for i in 0..5 {
        let b = s.read_u8().await?;
        n |= u32::from(b & 127) << (7 * i);
        if b < 128 { return Ok(n as usize); }
    }
    Err(bad("Zahl zu lang"))
}

async fn minecraft(to: SocketAddr) -> Result<Players> {
    limited(async {
        let mut s = TcpStream::connect(to).await?;
        let host = to.ip().to_string();
        // Handshake (Protokoll 0, weiter mit Status), dann die Statusanfrage
        let hello = [&varint(0)[..], &varint(0), &varint(host.len() as u32), host.as_bytes(), &to.port().to_be_bytes(), &varint(1)].concat();
        s.write_all(&[&varint(hello.len() as u32)[..], &hello, &[1, 0]].concat()).await?;
        let _packet = read_varint(&mut s).await?;
        if read_varint(&mut s).await? != 0 { return Err(bad("falsches Paket")); }
        let len = read_varint(&mut s).await?;
        if len > MAX_JSON { return Err(bad("zu groß")); }
        let mut data = Vec::new();
        s.take(len as u64).read_to_end(&mut data).await?;
        let j: serde_json::Value = serde_json::from_slice(&data)?;
        let number = |k: &str| j["players"][k].as_u64().and_then(|n| u32::try_from(n).ok());
        let sample = j["players"]["sample"].as_array().map(Vec::as_slice).unwrap_or_default();
        // Wer in seinen Einstellungen nicht gelistet werden will, heißt dort so
        let names = sample.iter().filter_map(|p| p["name"].as_str()).map(clean).filter(|n| !n.is_empty() && n != "Anonymous Player").take(MAX_NAMES).collect();
        Ok(Players { online: number("online").ok_or_else(|| bad("keine Spielerzahl"))?, max: number("max").unwrap_or(0), names, ..Default::default() })
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    const HEAD: &[u8] = b"\xff\xff\xff\xff";
    fn source_info() -> Vec<u8> { b"I\x11Mein\x01 Server \xc3\xa4\0de_dust2\0cstrike\0CS\0\x0a\0\x03\x10\x01dl\0\x011.0\0".to_vec() }
    fn player_list(names: &[&str]) -> Vec<u8> {
        let mut out = vec![b'D', names.len() as u8];
        for n in names { out.extend([&[0][..], n.as_bytes(), &[0; 9]].concat()); }
        out
    }

    #[test]
    fn split_answer_without_content() {
        // Ein zweites Paket mit derselben Nummer ist leer und kommt zuerst
        let head = b"\xfe\xff\xff\xff\x01\0\0\0\x01\0".to_vec();
        assert_eq!(join(&[head.clone(), [&head[..], HEAD, b"x"].concat()]), None);
    }

    /// Nachgestellter Server: `answer` bekommt jede Anfrage und liefert die Pakete dazu.
    async fn serve(answer: impl Fn(&[u8]) -> Vec<Vec<u8>> + Send + 'static) -> SocketAddr {
        let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = s.local_addr().unwrap();
        tokio::spawn(async move {
            let mut b = [0; 2000];
            while let Ok((n, from)) = s.recv_from(&mut b).await { for p in answer(&b[..n]) { let _ = s.send_to(&p, from).await; } }
        });
        at
    }

    #[tokio::test]
    async fn source_with_challenge() {
        let at = serve(|q| {
            let ok = q.ends_with(b"1234");
            vec![[HEAD, &match (q[4], ok) { (_, false) => b"A1234".to_vec(), (b'T', _) => source_info(), _ => player_list(&["Kim", "", "Lena\n"]) }].concat()]
        }).await;
        assert_eq!(a2s(at).await.unwrap(), Players { online: 3, max: 16, map: "de_dust2".into(), name: "Mein Server ä".into(), names: vec!["Kim".into(), "Lena".into()] });
    }

    /// CS:GO nennt auf einem leeren Server „Max Players“ als Spieler.
    #[tokio::test]
    async fn empty_server_has_no_names() {
        let empty = b"I\x11CS\0de_dust2\0csgo\0CS\0\x0a\0\0\x10\0dl\0\x011.0\0";
        let at = serve(|q| vec![[HEAD, &if q[4] == b'T' { empty.to_vec() } else { player_list(&["Max Players"]) }].concat()]).await;
        let p = a2s(at).await.unwrap();
        assert_eq!((p.online, p.max, p.names.len()), (0, 16, 0));
    }

    #[tokio::test]
    async fn goldsrc_and_no_names() {
        let at = serve(|q| if q[4] == b'T' { vec![[HEAD, b"m1.2.3.4:27015\0HL\0crossfire\0valve\0Half-Life\0\x02\x08\x2f"].concat()] } else { vec![] }).await;
        assert_eq!(a2s(at).await.unwrap(), Players { online: 2, max: 8, map: "crossfire".into(), name: "HL".into(), names: vec![] });
    }

    #[tokio::test]
    async fn split_answers() {
        // Aufbau: Source mit Größe, Source ohne Größe, GoldSrc
        for style in 0..3 {
            let at = serve(move |q| {
                if q[4] == b'T' { return vec![[HEAD, &source_info()].concat()]; }
                let names: Vec<String> = (0..100).map(|i| format!("Spieler {i}")).collect();
                let all = [HEAD, &player_list(&names.iter().map(String::as_str).collect::<Vec<_>>())].concat();
                let chunks: Vec<_> = all.chunks(700).collect();
                let mut out: Vec<Vec<u8>> = chunks.iter().enumerate().map(|(i, c)| {
                    let (i, n) = (i as u8, chunks.len() as u8);
                    let head = match style { 0 => vec![n, i, 0xe0, 4], 1 => vec![n, i], _ => vec![i << 4 | n] };
                    [&b"\xfe\xff\xff\xff\x07\0\0\0"[..], &head, c].concat()
                }).collect();
                out.reverse(); // UDP garantiert keine Reihenfolge
                out.insert(1, b"\xfe\xff\xff\xff\x08\0\0\0\x02\x01".to_vec());
                out
            }).await;
            let p = a2s(at).await.unwrap();
            assert_eq!((p.names.len(), p.names[99].as_str()), (100, "Spieler 99"), "{style}");
        }
    }

    #[tokio::test]
    async fn broken_answers() {
        let cases: Vec<Vec<u8>> = vec![
            vec![], b"x".to_vec(), HEAD.to_vec(), [HEAD, b"I"].concat(), [HEAD, b"I\x11abc"].concat(), [HEAD, b"I\x11a\0b\0c\0d\0\x01"].concat(), [HEAD, b"A12"].concat(), [HEAD, b"A1234"].concat(),
            b"\xfe\xff\xff\xff".to_vec(), b"\xfe\xff\xff\xff\x01\0\0\0".to_vec(), b"\xfe\xff\xff\xff\x01\0\0\0\xff\0".to_vec(), b"\xfe\xff\xff\xff\x01\0\0\0\0\0\0\0\xff\xff\xff\xff".to_vec(),
            b"\xfe\xff\xff\xff\x01\0\0\x80\x01\0\0\0\xff\xff\xff\xffI".to_vec(), vec![0xff; 8000], vec![0xfe; 60000],
        ];
        let all = cases.into_iter().map(|c| async move { let at = serve(move |_| vec![c.clone(); 3]).await; assert!(a2s(at).await.is_err()); });
        futures_util::future::join_all(all).await;
        // Mehr Namen versprochen als geliefert
        let at = serve(|q| vec![[HEAD, &if q[4] == b'T' { source_info() } else { let mut p = player_list(&["Kim", "Lena"]); p[1] = 255; p }].concat()]).await;
        assert_eq!(a2s(at).await.unwrap().names, ["Kim", "Lena"]);
        // Niemand da
        assert!(a2s("127.0.0.1:9".parse().unwrap()).await.is_err());
        // Zufällige Verstümmelungen bringen nichts zum Absturz
        for _ in 0..2000 {
            let mut p = [&b"\xfe\xff\xff\xff\x07\0\0\0\x01\0\0\0"[..], HEAD, &source_info()].concat();
            for _ in 0..3 { let i = rand::random_range(4..p.len()); p[i] = rand::random(); }
            p.truncate(rand::random_range(0..=p.len()));
            if let Some(all) = join(&[p.clone(), p]) && let Some((k, rest)) = all.split_first() { let _ = (info(*k, Reader(rest)), names(*k, Reader(rest))); }
        }
    }

    /// Die Antwort auf die erste Frage stammt von einem echten Killing Floor, nur Name und Zahlen sind angepasst.
    #[tokio::test]
    async fn unreal() {
        const INFO: &[u8] = b"\x80\0\0\0\0\0\0\0\0\0\xf2l\0\0\0\0\0\0\x0c\x1b\xff\x01\x01Mein KF\0\x0eKF-BioticsLab\0\x0bKFGameType\0\x02\0\0\0\x06\0\0\0\x01\0\0\0";
        const NAMES: &[u8] = b"\x80\0\0\0\x02\x01\0\0\0\x04Kim\0\0\0\0\0\0\0\0\0\0\0\0\0\x02\0\0\0\x83L\0\xe9\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x09\0";
        let at = serve(|q| vec![if q[4] == 0 { INFO } else { NAMES }.to_vec()]).await;
        assert_eq!(unreal2(at).await.unwrap(), Players { online: 2, max: 6, map: "KF-BioticsLab".into(), name: "Mein KF".into(), names: vec!["Kim".into(), "Lé".into()] });
        for n in 0..INFO.len() - 4 { assert!(unreal_info(&mut Reader(&INFO[5.min(n)..n])).is_err()); }
        assert!(unreal2("127.0.0.1:9".parse().unwrap()).await.is_err());
    }

    #[tokio::test]
    async fn assetto_corsa() {
        let start = async |info: &'static str| {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = l.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut s, _)) = l.accept().await {
                    let mut b = [0; 500];
                    let n = s.read(&mut b).await.unwrap();
                    let body = if b[..n].starts_with(b"GET /INFO ") { info } else { r#"{"Cars":[{"DriverName":"Kim","IsConnected":true},{"DriverName":"Lena","IsConnected":false},{"IsConnected":true}]}"# };
                    let _ = s.write_all(format!("HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n{body}").as_bytes()).await;
                }
            });
            assetto(at).await
        };
        let p = start(r#"{"port":9600,"name":"AC_Server","clients":2,"maxclients":18,"track":"magione"}"#).await.unwrap();
        assert_eq!(p, Players { online: 2, max: 18, map: "magione".into(), name: "AC_Server".into(), names: vec!["Kim".into()] });
        for broken in ["", "{}", "[1]", r#"{"clients":-1}"#] { assert!(start(broken).await.is_err(), "{broken}"); }
    }

    #[tokio::test]
    async fn bedrock_info() {
        let start = async |info: &'static str| {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = l.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut b = [0; 500];
                let n = s.read(&mut b).await.unwrap();
                assert!(b[..n].starts_with(b"GET /v1/join HTTP/1."));
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{info}").as_bytes()).await;
            });
            nethernet(at).await
        };
        let p = start(r#"{"name":"Mein Server","protocol":2259,"version":"1.26.71","level":"w","players":2,"maxPlayers":5,"gameType":0}"#).await.unwrap();
        assert_eq!(p, Players { online: 2, max: 5, ..Default::default() });
        for broken in ["", "{}", "[1]", r#"{"players":-1}"#] { assert!(start(broken).await.is_err(), "{broken}"); }
    }

    async fn ping(answer: Vec<u8>) -> Result<Players> {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move { let (mut s, _) = l.accept().await.unwrap(); let mut b = [0; 100]; let _ = s.read(&mut b).await; let _ = s.write_all(&answer).await; tokio::time::sleep(PATIENCE).await; });
        minecraft(at).await
    }
    fn status(json: &str) -> Vec<u8> { let body = [&[0][..], &varint(json.len() as u32), json.as_bytes()].concat(); [varint(body.len() as u32), body].concat() }

    #[tokio::test]
    async fn minecraft_list() {
        let p = ping(status(r#"{"version":{},"description":"x","players":{"max":20,"online":3,"sample":[{"name":"Kim","id":"1"},{"name":"Anonymous Player"},{"name":5}]}}"#)).await.unwrap();
        assert_eq!(p, Players { online: 3, max: 20, names: vec!["Kim".into()], ..Default::default() });
        let all = [status("{}"), status("{\"players\":{\"online\":-1}}"), status("kaputt"), vec![], vec![0xff; 20], vec![5, 0, 0xff, 0xff, 0xff, 0x7f], vec![5, 1, 0]].map(ping);
        for r in futures_util::future::join_all(all).await { assert!(r.is_err(), "{r:?}"); }
    }

    #[test]
    fn ports() {
        let mut s = crate::steam::tests::spec();
        let game = |p: &str| Game { query: Some(super::super::Query { port: p.into(), kind: Protocol::A2s }), ..Default::default() };
        s.cmd = Some("./x -QueryPort=27020 -port {PORT} -leer=".into());
        for (p, want) in [("+0", Some(25565)), ("+1", Some(25566)), ("27015", Some(27015)), ("arg:-QueryPort=", Some(27020)), ("arg:-port", Some(25565)), ("arg:-leer=", None), ("arg:-fehlt=", None)] {
            assert_eq!(port(&s, Some(&game(p))), want, "{p}");
        }
        assert_eq!((port(&s, None), port(&s, Some(&Game::default()))), (None, None));
        s.kind = crate::model::Kind::Paper;
        assert_eq!(port(&s, None), Some(25565));
    }
}
