//! Anmeldung mit QR-Code. SteamCMD kann das nicht, deshalb übernimmt hier DepotDownloader: Es zeigt den Code, merkt sich
//! die Anmeldung und lädt danach auch alles, was mit diesem Konto geladen wird.
use super::{Command, InUse, LOG_LINES, Step, account_job, home, plain};
use crate::{error::{Error, Result}, games, model::ServerSpec, servers::public};
use std::{io::Read, path::Path, sync::Mutex, time::Duration};
use tokio::{sync::mpsc, time::{Instant, sleep_until}};

/// So lange hat der Benutzer Zeit zum Scannen und Bestätigen.
const FOR_SCAN: Duration = Duration::from_secs(300);
pub const NO_PROGRAM: &str = "Im Steam-Image fehlt DepotDownloader. Bitte das Update des Panels noch einmal ausführen";

/// Setzt den QR-Code aus der Ausgabe zusammen: je Punkt zwei Zeichen, `█` oder Leerzeichen.
#[derive(Default)]
struct Picture { rows: Vec<String>, open: bool }
impl Picture {
    /// `None`: Die Zeile gehört nicht zu einem Code. `Some(true)`: Er ist fertig.
    fn line(&mut self, line: &str) -> Option<bool> {
        if line.contains("sign in with this QR code") { *self = Self { rows: Vec::new(), open: true }; return Some(false); }
        let cells: Vec<char> = line.trim_end_matches(['\r', '\n']).chars().collect();
        if !self.open || cells.is_empty() || cells.len() % 2 != 0 || cells.len() > 400 || cells.iter().any(|c| !matches!(c, ' ' | '█')) { return None; }
        self.rows.push(cells.iter().step_by(2).map(|c| if *c == '█' { '1' } else { '0' }).collect());
        self.open = self.rows.len() < cells.len() / 2;
        Some(!self.open)
    }
}

/// Rückgabe: Accountname.
pub async fn login(account: &InUse, mut commands: mpsc::Receiver<Command>) -> std::result::Result<String, String> {
    let state = &account.state;
    // Das Programm will immer auch etwas laden: eine Dateiliste von Steams kleinstem Paket. Ob es die bekommt, ist egal
    let command = ["depotdownloader", "-qr", "-remember-password", "-app", "1007", "-manifest-only", "-dir", "/tmp/liste"].map(String::from).to_vec();
    let mut spec = account_job(account, command);
    // Sonst schickt es Steuerzeichen für das Terminal mit
    spec.env.push(("TERM".into(), "dumb".into()));
    let ((_input, stdin), (stdout, mut output)) = (mpsc::channel(1), mpsc::channel(64));
    let job = state.runtime.talk(&spec, stdin, stdout);
    tokio::pin!(job);
    let (mut rest, mut picture, mut exit) = (Vec::new(), Picture::default(), None);
    let end = Instant::now() + FOR_SCAN;
    loop {
        let chunk: Vec<u8> = if exit.is_some() {
            match output.recv().await { Some(chunk) => chunk, None => break }
        } else { tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Code(_)) => continue,
                Some(Command::Cancel) | None => return Err("Anmeldung abgebrochen.".into()),
            },
            Some(chunk) = output.recv() => chunk,
            code = &mut job => { exit = Some(code.map_err(|e| public(&e))?); continue }
            () = sleep_until(end) => return Err("Zeit abgelaufen, bitte noch einmal anmelden.".into()),
        } };
        rest.extend(chunk);
        if rest.len() > 64 * 1024 { return Err("Steam antwortet unverständlich.".into()); }
        while let Some(n) = rest.iter().position(|b| *b == b'\n') {
            let line = plain(&String::from_utf8_lossy(&rest.drain(..=n).collect::<Vec<_>>()));
            match picture.line(&line) {
                Some(true) => account.change(|p| (p.step, p.qr) = (Some(Step::Qr), std::mem::take(&mut picture.rows))),
                Some(false) => {}
                None if line.trim().is_empty() => {}
                None => account.change(|p| {
                    if p.log.len() == LOG_LINES { p.log.pop_front(); }
                    p.log.push_back(line.trim().to_owned());
                }),
            }
        }
    }
    if exit == Some(127) { return Err(format!("{NO_PROGRAM}.")); }
    stored(&home(state, &account.who)).ok_or_else(|| "Anmeldung fehlgeschlagen. Einzelheiten stehen im Protokoll.".into())
}

/// Accountname aus der Datei, in der DepotDownloader sich die Anmeldung merkt. In der Ausgabe steht er nicht immer.
fn stored(home: &Path) -> Option<String> {
    fn find(dir: &Path, depth: u8) -> Option<std::path::PathBuf> {
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let kind = e.file_type().ok()?;
            if kind.is_file() && e.file_name() == "account.config" { return Some(e.path()); }
            if kind.is_dir() && depth > 0 && let Some(found) = find(&e.path(), depth - 1) { return Some(found); }
        }
        None
    }
    let mut data = Vec::new();
    let file = std::fs::File::open(find(&home.join(".local/share/IsolatedStorage"), 6)?).ok()?;
    flate2::read::DeflateDecoder::new(file).take(1 << 20).read_to_end(&mut data).ok()?;
    // Protobuf: Feld 4 enthält je Konto ein Paar aus Name (1) und Token (2)
    let pair = fields(&data)?.into_iter().find(|f| f.0 == 4)?.1;
    let name = fields(pair)?.into_iter().find(|f| f.0 == 1)?.1;
    let name = std::str::from_utf8(name).ok()?;
    (!name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then(|| name.to_owned())
}

/// Alle Felder mit Länge, die anderen werden übersprungen. `None`: beschädigt.
fn fields(mut data: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn number(data: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (first, rest) = data.split_first()?;
            *data = rest;
            n |= u64::from(first & 0x7f) << shift;
            if first & 0x80 == 0 { return Some(n); }
        }
        None
    }
    let mut out = Vec::new();
    while !data.is_empty() {
        let tag = number(&mut data)?;
        match tag & 7 {
            0 => { number(&mut data)?; }
            1 => data = data.get(8..)?,
            2 => { let n = usize::try_from(number(&mut data)?).ok()?; out.push((tag >> 3, data.get(..n)?)); data = &data[n..]; }
            5 => data = data.get(4..)?,
            _ => return None,
        }
    }
    Some(out)
}

/// Laden mit DepotDownloader, zwischen den Schutzschritten aus `install.rs`. Womit es alte Dateien erkennt und löscht, steht
/// in `.DepotDownloader`. Der Serverordner ist fremd, deshalb gilt nur die Fassung aus dem Kontoordner. Bricht das Laden
/// ab, fehlt sie beim nächsten Mal, und alle Dateien werden geprüft.
pub const FETCH: &str = r#"
loaded=/account/manifests/$server/geladen_$app
mkdir -p "${loaded%/*}"
fetch() {
  local saved=/account/manifests/$server-$1.dd dir=$2 own=$2/.DepotDownloader code=0; shift 2
  mkdir -p "$dir" && rm -rf "$own" || return 1
  if [ -d "$saved" ]; then mv "$saved" "$own" || return 1; fi
  depotdownloader "$@" -remember-password -dir "$dir" 2>&1 | tee /tmp/ausgabe || { code=${PIPESTATUS[0]}; return $((code ? code : 1)); }
  [ -d "$own" ] && rm -rf "$own/staging" "$saved" && mv "$own" "$saved" || return 1
  grep -q '^Total downloaded: .* from [1-9][0-9]* depots' /tmp/ausgabe && return 0
  # Ältere Einträge der Workshop sind eine einzelne Datei, dort fehlt die Zeile am Ende
  local file; file=$(sed -n 's/^Downloading //p' /tmp/ausgabe | tail -n 1)
  ! grep -q '^Total downloaded' /tmp/ausgabe && [ -n "$file" ] && [ -f "$dir/$file" ]
}
"#;
pub const SERVER: &str = r#"
rm -f "$manifest" "$saved"
fetch "$app" /server "$@"
links
printf '"LastUpdated" "%s"\n' "$(date +%s)" > "$loaded"
cp "$loaded" /server/steamapps/
"#;
/// Meldet jeden Eintrag so wie SteamCMD.
pub const WORKSHOP: &str = r#"
if [ -f "$loaded" ]; then cp "$loaded" /server/steamapps/; elif [ -f "$saved" ]; then cp "$saved" "$manifest"; fi
game=$1 user=$2; shift 2
for id; do
  if fetch "mod$id" "/server/steamapps/workshop/content/$game/$id" -username "$user" -app "$game" -pubfile "$id"
  then echo "Success. Downloaded item $id"
  else echo "ERROR! Download item $id failed"; fi
done
links
"#;

pub fn arguments(spec: &ServerSpec, user: &str, validate: bool) -> Result<Vec<String>> {
    let s = &spec.steam;
    let app = s.appid.ok_or_else(|| Error::bad("Server-App-ID fehlt"))?.to_string();
    if s.mod_.is_some() { return Err(Error::bad("Dieses Spiel lädt nur SteamCMD. Bitte ohne Konto laden oder mit Passwort bei Steam anmelden")); }
    let os = if games::of(spec).is_some_and(|g| g.windows_package) { "windows" } else { "linux" };
    let mut a = vec!["-username", user, "-app", &app, "-os", os];
    if let Some(b) = &s.beta { a.extend(["-branch", b]); }
    if validate { a.push("-validate"); }
    Ok(a.into_iter().map(String::from).collect())
}

/// Bei großen Spielen meldet DepotDownloader Zehntausende Dateien. In die Konsole kommt je Prozent eine Zeile.
#[derive(Default)]
pub struct Quiet(Mutex<Option<u32>>);
impl Quiet {
    pub fn shows(&self, line: &str) -> bool {
        let l = line.trim_start();
        if ["Pre-allocating ", "Validating ", "Deleted "].iter().any(|x| l.starts_with(x)) { return false; }
        let Some(percent) = l.split_once('%').and_then(|(n, _)| n.parse::<f32>().ok()) else { return true };
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        last.replace(percent as u32) != Some(percent as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_code() {
        let mut p = Picture::default();
        assert_eq!(p.line("  "), None, "vor dem Code");
        assert_eq!(p.line("Use the Steam Mobile App to sign in with this QR code:\r\n"), Some(false));
        assert_eq!((p.line("██  \r\n"), p.line("  ██\r\n")), (Some(false), Some(true)));
        assert_eq!(p.rows, ["10", "01"]);
        assert_eq!(p.line("    "), None, "schon fertig");
    }

    #[test]
    fn reads_the_account_name() {
        use std::io::Write;
        let t = crate::files::TestDir::new();
        let dir = t.0.join(".local/share/IsolatedStorage/a.b/c.d/Url.x/AssemFiles");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(stored(&t.0), None);
        let write = |data: &[u8]| {
            let mut z = flate2::write::DeflateEncoder::new(std::fs::File::create(dir.join("account.config")).unwrap(), flate2::Compression::default());
            z.write_all(data).unwrap();
            z.finish().unwrap();
        };
        write(b"\x12\x04\x0a\x02ab\x22\x0a\x0a\x03kim\x12\x03tok");
        assert_eq!(stored(&t.0).as_deref(), Some("kim"));
        for bad in [&b""[..], b"\x12\x04\x0a\x02ab", b"\x22\x0a\x0a\x03k/m\x12\x03tok", b"\x22\x7f\x0a", b"\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff"] {
            write(bad);
            assert_eq!(stored(&t.0), None, "{bad:?}");
        }
    }

    /// Ältere Einträge der Workshop bestehen aus einer einzelnen Datei, dort fehlt die Zeile am Ende.
    #[test]
    fn fetch_knows_success() {
        let t = crate::files::TestDir::new();
        let root = t.0.to_str().unwrap();
        let script = FETCH.replace("/account", &format!("{root}/account")).replace("/tmp/ausgabe", &format!("{root}/ausgabe"));
        let run = |tool: &str| {
            let all = format!("set -euo pipefail\nserver=s app=1\n{script}\ndepotdownloader() {{ mkdir -p {root}/x/.DepotDownloader; {tool}; }}\nif fetch mod1 {root}/x; then echo ja; else echo nein; fi");
            let out = std::process::Command::new("bash").args(["-c", &all]).output().unwrap();
            String::from_utf8(out.stdout).unwrap().lines().last().unwrap().to_owned()
        };
        assert_eq!(run("echo 'Downloading karte alt.bsp'"), "nein", "Datei fehlt");
        assert_eq!(run(&format!("echo 'Downloading karte alt.bsp'; echo x > '{root}/x/karte alt.bsp'")), "ja");
        assert_eq!(run("echo 'Total downloaded: 1 bytes (1 bytes uncompressed) from 1 depots'"), "ja");
        assert_eq!(run("echo 'Downloading karte alt.bsp'; echo 'Total downloaded: 0 bytes (0 bytes uncompressed) from 0 depots'"), "nein");
        assert_eq!(run("echo 'Kein Zugriff'"), "nein");
        assert_eq!(run("exit 1"), "nein");
    }

    #[test]
    fn commands_and_output() {
        let mut s = crate::steam::tests::spec();
        assert!(arguments(&s, "kim", true).is_err());
        (s.steam.appid, s.steam.beta) = (Some(5), Some("b1".into()));
        assert_eq!(arguments(&s, "kim", true).unwrap().join(" "), "-username kim -app 5 -os linux -branch b1 -validate");
        s.game = "ac".into();
        assert!(arguments(&s, "kim", false).unwrap().join(" ").contains("-os windows"));
        s.steam.mod_ = Some("cstrike".into());
        assert!(arguments(&s, "kim", false).is_err());
        let q = Quiet::default();
        let shown: Vec<_> = ["Pre-allocating /server/a", " 45.07% /server/a", " 45.90% /server/b", " 46.00% /server/c", "Got 5% more"].into_iter().filter(|l| q.shows(l)).collect();
        assert_eq!(shown, [" 45.07% /server/a", " 46.00% /server/c", "Got 5% more"]);
    }
}
