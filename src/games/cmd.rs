//! Einzelne Argumente im Startbefehl lesen und ersetzen.
//!
//! Der Befehl läuft durch `bash -c`. Geschrieben hat ihn ein Admin, die Werte kommen von Benutzern mit dem Recht `config`:
//! Ein Wert landet deshalb immer in einfachen Anführungszeichen, alles andere im Befehl bleibt, wie es ist. Dazu kommen
//! Zeichen, die erst das Spiel falsch versteht (`"`, `;`, ` +befehl`), denn viele bauen sich aus den Argumenten wieder
//! eine einzige Zeile.
use super::format::is_control;
use crate::error::{Error, Result};

#[derive(Clone, Copy, PartialEq)]
enum Quote { None, Single, Double }
impl Quote {
    fn mark(self) -> &'static str { match self { Self::None => "", Self::Single => "'", Self::Double => "\"" } }
}

/// Ein Zeichen, wie bash es sieht. `live`: bash setzt hier etwas ein (`$PWD`, `~`).
struct Char { c: char, start: usize, end: usize, quote: Quote, live: bool }
struct Word { chars: Vec<Char>, start: usize, end: usize }
impl Word {
    fn text(&self) -> String { self.chars.iter().map(|c| c.c).collect() }
    /// Stelle vor dem Zeichen `i` und die Anführungszeichen, die dort offen sind.
    fn before(&self, i: usize) -> (usize, Quote) { self.chars.get(i).map_or((self.end, Quote::None), |c| if i == 0 { (self.start, Quote::None) } else { (c.start, c.quote) }) }
    fn after(&self, i: usize) -> (usize, Quote) { if i == 0 { (self.start, Quote::None) } else { let c = &self.chars[i - 1]; (c.end, c.quote) } }
}

/// `plain`: ein einziger Befehl ohne `&&`, `|`, Umleitungen und Ähnliches.
struct Command { words: Vec<Word>, plain: bool }

fn too_complex() -> Error { Error::bad("Der Startbefehl ist zu verschachtelt, um ihn hier zu ändern") }

fn parse(cmd: &str) -> Result<Command> {
    let (mut words, mut plain, mut word, mut quote) = (Vec::new(), true, None::<Word>, Quote::None);
    let mut chars = cmd.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        if quote == Quote::None {
            if c == ' ' || c == '\t' || matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n') {
                plain &= c == ' ' || c == '\t';
                words.extend(word.take().map(|w| Word { end: i, ..w }));
                continue;
            }
            if c == '#' && word.is_none() { return Err(too_complex()); }
        }
        let first = word.is_none();
        let w = word.get_or_insert(Word { chars: Vec::new(), start: i, end });
        let mut push = |c, end, live| w.chars.push(Char { c, start: i, end, quote, live });
        match (quote, c) {
            (Quote::Single, '\'') | (Quote::Double, '"') => quote = Quote::None,
            (Quote::Single, _) => push(c, end, false),
            (Quote::None, '\'') => quote = Quote::Single,
            (Quote::None, '"') => quote = Quote::Double,
            (_, '`') => return Err(too_complex()),
            (_, '\\') => match chars.peek().copied() {
                None | Some((_, '\n')) => return Err(too_complex()),
                Some((at, next)) if quote == Quote::None || matches!(next, '$' | '`' | '"' | '\\') => { chars.next(); push(next, at + next.len_utf8(), false); }
                Some(_) => push(c, end, false),
            },
            (_, '$') => {
                let rest = &cmd[end..];
                let braces = rest.strip_prefix('{').map(|r| r.split_once('}').is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')));
                if braces == Some(false) || rest.starts_with(['(', '[']) || quote == Quote::None && rest.starts_with(['\'', '"']) { return Err(too_complex()); }
                push(c, end, true);
            }
            _ => push(c, end, c == '~' && first),
        }
    }
    if quote != Quote::None { return Err(too_complex()); }
    words.extend(word.map(|w| Word { end: cmd.len(), ..w }));
    Ok(Command { words, plain })
}

/// Für bash: immer in einfachen Anführungszeichen. `{PORT}` ersetzt das Panel erst beim Start, im Wert ist es nur Text.
fn quoted(v: &str) -> String { format!("'{}'", v.replace('\'', "'\\''").replace("{PORT}", "{POR''T}")) }

/// Wo ein Argument steht.
enum Spot {
    /// Stellen im Befehl und offene Anführungszeichen dort: Anfang des Arguments, Anfang und Ende des Werts.
    Value { begin: (usize, Quote), from: (usize, Quote), to: (usize, Quote), value: String, live: bool },
    /// Nur das Wort selbst, der Wert dahinter fehlt.
    Alone { start: usize, end: usize },
    Missing,
}

/// Sieht das Wort nach dem nächsten Argument aus? `-5` ist eine Zahl.
fn is_option(w: &str) -> bool { w.strip_prefix(['-', '+']).is_some_and(|r| !r.is_empty() && !r.starts_with(|c: char| c.is_ascii_digit() || c.is_whitespace())) }

/// Platz des Programms: `env -C ordner NAME=WERT programm`.
fn program(words: &[String]) -> usize {
    if words.first().is_none_or(|w| w != "env") { return 0; }
    let mut i = 1;
    while let Some(w) = words.get(i) {
        if w == "-C" || w == "--chdir" { i += 2; } else if w.starts_with('-') || w.contains('=') { i += 1; } else { break; }
    }
    i
}

/// Ende eines Teils der Unreal-Adresse: das nächste `?`, oder ein Argument, das im selben Wort steckt.
fn url_end(chars: &[Char], from: usize) -> usize {
    (from..chars.len()).find(|i| chars[*i].c == '?' || chars[*i].c == ' ' && chars.get(i + 1).is_some_and(|c| c.c == '-')).unwrap_or(chars.len())
}

/// Erstes und letztes Wort eines Arguments. Mit Leerzeichen sind es zwei Wörter: `-modifier combat`.
fn position(texts: &[String], arg: &str) -> Option<(usize, usize)> {
    let names: Vec<&str> = arg.split(' ').collect();
    let n = texts.windows(names.len()).position(|w| w.iter().zip(&names).all(|(a, b)| a.eq_ignore_ascii_case(b)))?;
    Some((n, n + names.len() - 1))
}

fn find(c: &Command, arg: &str) -> Result<Spot> {
    let texts: Vec<String> = c.words.iter().map(Word::text).collect();
    let part = |word: usize, name: usize, from: usize, to: usize| {
        let w = &c.words[word];
        Spot::Value {
            begin: w.after(name), from: w.after(from), to: w.before(to),
            value: w.chars[from..to].iter().map(|c| c.c).collect(), live: w.chars[from..to].iter().any(|c| c.live),
        }
    };
    if let Some(n) = arg.strip_prefix('@') {
        let n = program(&texts) + n.parse::<usize>().map_err(|_| too_complex())?;
        if !c.plain { return Err(too_complex()); }
        return Ok(match texts.get(n) { Some(t) if !is_option(t) => part(n, 0, 0, url_end(&c.words[n].chars, 0)), _ => Spot::Missing });
    }
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if arg.starts_with('?') {
        let len = arg.chars().count();
        for (n, w) in c.words.iter().enumerate() {
            let hit = (0..w.chars.len()).find(|i| w.chars.get(*i..i + len).is_some_and(|x| same(&x.iter().map(|c| c.c).collect::<String>(), arg)));
            if let Some(i) = hit { return Ok(part(n, i, i + len, url_end(&w.chars, i + len))); }
        }
        return Ok(Spot::Missing);
    }
    if arg.ends_with('=') {
        let hit = texts.iter().position(|t| t.get(..arg.len()).is_some_and(|t| same(t, arg)));
        return Ok(hit.map_or(Spot::Missing, |n| part(n, 0, arg.chars().count(), c.words[n].chars.len())));
    }
    let Some((first, n)) = position(&texts, arg) else { return Ok(Spot::Missing) };
    let (start, mut last) = (c.words[first].start, n);
    // Source liest nach `+befehl` alles bis zum nächsten Argument als Wert, sonst ist es genau ein Wort
    while texts.get(last + 1).is_some_and(|t| !is_option(t)) && (last == n || arg.starts_with('+')) { last += 1; }
    if last == n || !c.plain && last > n + 1 { return Ok(Spot::Alone { start, end: c.words[n].end }); }
    let words = &c.words[n + 1..=last];
    Ok(Spot::Value {
        begin: (start, Quote::None), from: (words[0].start, Quote::None), to: (words[words.len() - 1].end, Quote::None),
        value: texts[n + 1..=last].join(" "), live: words.iter().any(|w| w.chars.iter().any(|c| c.live)),
    })
}

/// Wert des Arguments, `None` wenn es fehlt.
pub fn get(cmd: &str, arg: &str) -> Result<Option<String>> {
    Ok(match find(&parse(cmd)?, arg)? { Spot::Value { value, .. } => Some(value), _ => None })
}

/// Steht das Argument ohne Wert da (`-crossplay`)?
pub fn has_flag(cmd: &str, arg: &str) -> Result<bool> { Ok(position(&parse(cmd)?.words.iter().map(Word::text).collect::<Vec<_>>(), arg).is_some()) }

/// Darf der Wert hier stehen? `listed`: Er stammt aus der Beschreibung.
fn check(arg: &str, v: &str, listed: bool) -> Result<()> {
    let no = |what: &str| Err(Error::bad(format!("{what} geht im Startbefehl nicht")));
    if v.contains(is_control) { return no("Ein Zeilenumbruch oder Steuerzeichen"); }
    if v.contains('"') { return no("Ein Anführungszeichen (\")"); }
    // Hinter `+hostname` nähme Source es als Ende des Befehls. `-mod=@a;@b` braucht es
    if v.contains(';') && !(arg.starts_with('-') && arg.ends_with('=')) { return no("Ein Semikolon"); }
    if v.ends_with('\\') { return no("Ein \\ am Ende"); }
    if listed { return Ok(()); }
    let place = arg.starts_with('@');
    if (place || arg.starts_with('?')) && let Some(c) = v.chars().find(|c| matches!(c, '?' | '#') || place && c.is_whitespace()) { return no(&format!("Das Zeichen „{c}“")); }
    if arg.ends_with('=') && v.contains('=') { return no("Ein ="); }
    // „Mein Server -log“ verstünden Unreal und Source als weiteres Argument, „Mein Server - PvP“ nicht
    let number = v.parse::<f64>().is_ok();
    if !number && v.split_whitespace().any(|w| w.len() > 1 && w.starts_with(['-', '+', '/']) && !(place && w.starts_with('/'))) { return no("Ein Wort, das mit -, + oder / beginnt,"); }
    Ok(())
}

fn by_hand() -> Error { Error::bad("Dieses Argument fehlt im Startbefehl und lässt sich hier nicht ergänzen") }

/// Argument setzen, `None` entfernt es.
pub fn set(cmd: &str, arg: &str, value: Option<&str>, listed: bool) -> Result<String> {
    let c = parse(cmd)?;
    let spot = find(&c, arg)?;
    let Some(v) = value else {
        return Ok(match spot {
            Spot::Missing => cmd.into(),
            Spot::Alone { start, end } => cut(cmd, start..end),
            Spot::Value { .. } if arg.starts_with('@') => return Err(Error::bad("Dieses Argument braucht einen Wert")),
            // Mitten im Wort müssen die Anführungszeichen vor und hinter der Lücke zusammenpassen
            Spot::Value { begin, to, .. } if arg.starts_with('?') => {
                let (close, open) = if begin.1 == to.1 { ("", "") } else { (begin.1.mark(), to.1.mark()) };
                format!("{}{close}{open}{}", &cmd[..begin.0], &cmd[to.0..])
            }
            Spot::Value { begin, to, .. } => cut(cmd, begin.0..to.0),
        });
    };
    check(arg, v, listed)?;
    let new = match spot {
        Spot::Value { value, .. } if value == v => return Ok(cmd.into()),
        Spot::Value { live: true, .. } => return Err(Error::bad("Hier steht im Startbefehl eine Variable, das lässt sich hier nicht ändern")),
        Spot::Value { from, to, .. } => format!("{}{}{}{}{}", &cmd[..from.0], from.1.mark(), quoted(v), to.1.mark(), &cmd[to.0..]),
        Spot::Alone { end, .. } => format!("{} {}{}", &cmd[..end], quoted(v), &cmd[end..]),
        Spot::Missing => {
            let last = c.words.last().filter(|_| c.plain).ok_or_else(by_hand)?;
            if arg.starts_with('?') {
                let texts: Vec<String> = c.words.iter().map(Word::text).collect();
                let first = program(&texts) + 1;
                let args = texts.iter().enumerate().skip(first);
                let n = args.clone().find(|t| t.1.contains('?')).or_else(|| args.take_while(|t| !is_option(t.1)).last()).ok_or_else(by_hand)?.0;
                let w = &c.words[n];
                let start = w.chars.iter().position(|c| c.c == '?').map_or(0, |i| i + 1);
                // Hinter den letzten Teil der Adresse
                let mut end = url_end(&w.chars, start);
                while w.chars.get(end).is_some_and(|c| c.c == '?') { end = url_end(&w.chars, end + 1); }
                let (at, quote) = w.before(end);
                format!("{}{arg}{}{}{}{}", &cmd[..at], quote.mark(), quoted(v), quote.mark(), &cmd[at..])
            } else if arg.starts_with('@') {
                return Err(by_hand());
            } else {
                let gap = if arg.ends_with('=') { "" } else { " " };
                let simple = arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-+=_.: ".contains(&b));
                format!("{} {}{gap}{}{}", &cmd[..last.end], if simple { arg.into() } else { quoted(arg) }, quoted(v), &cmd[last.end..])
            }
        }
    };
    if get(&new, arg)?.as_deref() == Some(v) { Ok(new) } else { Err(Error::bad("Dieser Wert lässt sich im Startbefehl nicht speichern")) }
}

/// Wörter samt Leerraum davor entfernen.
fn cut(cmd: &str, at: std::ops::Range<usize>) -> String { format!("{}{}", cmd[..at.start].trim_end_matches([' ', '\t']), &cmd[at.end..]) }

/// Argument ohne Wert ein- oder ausschalten.
pub fn set_flag(cmd: &str, arg: &str, on: bool) -> Result<String> {
    let mut cmd = cmd.to_owned();
    if on {
        if has_flag(&cmd, arg)? { return Ok(cmd); }
        let c = parse(&cmd)?;
        let end = c.words.last().filter(|_| c.plain).ok_or_else(by_hand)?.end;
        cmd.insert_str(end, &format!(" {arg}"));
    } else {
        loop {
            let words = parse(&cmd)?.words;
            let Some((a, z)) = position(&words.iter().map(Word::text).collect::<Vec<_>>(), arg) else { break };
            cmd = cut(&cmd, words[a].start..words[z].end);
        }
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as Process;

    /// Was das Programm am Ende wirklich bekommt.
    fn args(cmd: &str) -> Vec<String> {
        let full = format!("printf '%s\\0' {cmd}").replace("{PORT}", "7777");
        let out = Process::new("bash").args(["-c", &full]).env("PWD", "/srv").current_dir("/").output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{full}: {}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        text.trim_end_matches('\0').split('\0').map(Into::into).collect()
    }

    const UNREAL: &str = "env -C A/B X=1 ./srv 'TheIsland'?MaxPlayers=40?listen -Port={PORT} \"-ServerName=Mein Server\" -crossplay -dir=\\\"$PWD/x\\\" -last";

    #[test]
    fn reading() {
        for (arg, want) in [("@1", Some("TheIsland")), ("?maxplayers=", Some("40")), ("?x=", None), ("-Port=", Some("{PORT}")), ("-servername=", Some("Mein Server")), ("-dir=", Some("\"$PWD/x\"")), ("@2", None)] {
            assert_eq!(get(UNREAL, arg).unwrap().as_deref(), want, "{arg}");
        }
        assert!(has_flag(UNREAL, "-crossplay").unwrap() && !has_flag(UNREAL, "-cross").unwrap());
        let source = "./srcds_run -game doi +map bastogne stronghold -maxplayers 32 +sv_x -5 -port {PORT} -norestart";
        for (arg, want) in [("+map", Some("bastogne stronghold")), ("-maxplayers", Some("32")), ("+sv_x", Some("-5")), ("-norestart", None), ("-game", Some("doi"))] {
            assert_eq!(get(source, arg).unwrap().as_deref(), want, "{arg}");
        }
        assert_eq!(get("env -C bin ./ucc server KF-A.rom?game=X?V=true -x", "@2").unwrap().unwrap(), "KF-A.rom");
        assert_eq!(get("./x a='1' b=2", "a=").unwrap().unwrap(), "1");
        for bad in ["./x $(id) -a 1", "./x `id`", "./x \"a", "./x 'a", "./x ${A:-b}", "./x $'a'", "./x # -a", "./x a\\", "./x \"$(id)\""] { assert!(get(bad, "-a").is_err(), "{bad}"); }
    }

    #[test]
    fn nasty_values_stay_one_argument() {
        let nasty = ["Mein Server", "a'b", "'; touch /tmp/gehackt; '", "$(id)", "`id`", "$HOME ${HOME}", "a&&b||c|d>e<f", "a\\b", "*", "~", "{a,b}", "{PORT}", "!!", "#x", "ä€漢😀", "a\nb", "a\"b", "a;b", "x\\", "''", "Mein Server - PvP", "1 +quit", "1 -log", "a\u{85}b"];
        for (cmd, arg, at) in [
            (UNREAL, "-ServerName=", 7), (UNREAL, "?MaxPlayers=", 5), (UNREAL, "?Neu=", 5), (UNREAL, "-Neu=", 11), (UNREAL, "-neu", 12), (UNREAL, "@1", 5),
            ("./s +map a b -x", "+map", 2), ("./s -name -x", "-name", 2), ("./s \"M?a=1?b=2 -Query=3\"", "?b=", 1), ("./s \"M?a=1?b=2 -Query=3\"", "?c=", 1), ("./s \"M?a=1\"'?b=2'", "?a=", 1),
        ] {
            let before = args(cmd);
            for v in nasty {
                let Ok(new) = set(cmd, arg, Some(v), false) else { continue };
                assert!(!v.contains(['\n', '"', '\u{85}']) && (!v.contains(';') || arg.starts_with('-') && arg.ends_with('=')) && !v.contains(" +q"), "{v:?} erlaubt");
                assert_eq!(get(&new, arg).unwrap().as_deref(), Some(v), "{new}");
                let after = args(&new);
                assert!(after[at].contains(v), "{v:?} in {new}: {after:?}");
                // Alle anderen Argumente sind unverändert da
                let rest: Vec<_> = after.iter().enumerate().filter(|(i, _)| *i != at).map(|x| x.1.clone()).collect();
                let kept = rest.iter().filter(|a| before.contains(a)).count();
                assert!(kept == rest.len() || kept + 1 == rest.len() && arg.starts_with("-neu"), "{after:?} statt {before:?}");
                // Noch einmal ändern hinterlässt keine Reste, Entfernen und Zurücksetzen auch nicht
                assert_eq!(set(&new, arg, Some("neu"), false).unwrap(), set(cmd, arg, Some("neu"), false).unwrap());
            }
            for ok in ["Mein-Server", "a'b", "$(id)", "`id`"] { assert!(set(cmd, arg, Some(ok), false).is_ok(), "{arg} {ok}"); }
        }
        assert!(!std::path::Path::new("/tmp/gehackt").exists());
    }

    #[test]
    fn rest_is_untouched() {
        assert_eq!(set(UNREAL, "?MaxPlayers=", Some("70"), false).unwrap(), UNREAL.replace("=40", "='70'"));
        assert_eq!(set(UNREAL, "-ServerName=", Some("Neu"), false).unwrap(), UNREAL.replace("Mein Server\"", "\"'Neu'"));
        assert_eq!(set(UNREAL, "@1", Some("/Game/X"), false).unwrap(), UNREAL.replace("'TheIsland'", "'/Game/X'"));
        assert_eq!(set(UNREAL, "?MaxPlayers=", Some("40"), false).unwrap(), UNREAL);
        assert!(set(UNREAL, "-dir=", Some("x"), false).unwrap_err().to_string().contains("Variable"));
        for (v, arg) in [("a?b", "?x="), ("a b", "@1"), ("a=b", "-x="), ("a#b", "@1"), ("-log", "-x"), ("/log", "-x")] { assert!(set(UNREAL, arg, Some(v), false).is_err(), "{v}"); }
        // Bei mehreren Befehlen wird nur Vorhandenes geändert
        assert_eq!(set("cd x && ./s -a 1 > log", "-a", Some("2"), false).unwrap(), "cd x && ./s -a '2' > log");
        assert!(set("cd x && ./s -a 1", "-b", Some("2"), false).is_err());
    }

    #[test]
    fn two_word_arguments() {
        let cmd = "./v -name x -modifier combat hard -modifier raids none -setkey nomap";
        assert_eq!((get(cmd, "-modifier raids").unwrap().unwrap(), get(cmd, "-modifier combat").unwrap().unwrap(), get(cmd, "-modifier portals").unwrap()), ("none".into(), "hard".into(), None));
        assert_eq!(set(cmd, "-modifier raids", Some("more"), true).unwrap(), cmd.replace("none", "'more'"));
        assert_eq!(set(cmd, "-modifier raids", None, true).unwrap(), cmd.replace(" -modifier raids none", ""));
        assert_eq!(set(cmd, "-modifier portals", Some("casual"), true).unwrap(), format!("{cmd} -modifier portals 'casual'"));
        assert_eq!(get("./v -modifier combat -modifier raids none", "-modifier combat").unwrap(), None);
        assert_eq!(set("./v -modifier combat -modifier raids none", "-modifier combat", Some("easy"), true).unwrap(), "./v -modifier combat 'easy' -modifier raids none");
        assert!(has_flag(cmd, "-setkey nomap").unwrap() && !has_flag(cmd, "-setkey nobuildcost").unwrap());
        assert_eq!(set_flag(cmd, "-setkey nomap", false).unwrap(), cmd.replace(" -setkey nomap", ""));
        assert_eq!(set_flag(cmd, "-setkey nobuildcost", true).unwrap(), format!("{cmd} -setkey nobuildcost"));
    }

    #[test]
    fn removing_and_flags() {
        assert_eq!(set(UNREAL, "?MaxPlayers=", None, false).unwrap(), UNREAL.replace("?MaxPlayers=40", ""));
        assert_eq!(set(UNREAL, "-ServerName=", None, false).unwrap(), UNREAL.replace(" \"-ServerName=Mein Server\"", ""));
        assert_eq!(set("./s +map a b -x", "+map", None, false).unwrap(), "./s -x");
        assert_eq!(set("./s -name 'a b' -x", "-NAME", None, false).unwrap(), "./s -x");
        assert_eq!(set("./s -x", "-y", None, false).unwrap(), "./s -x");
        assert_eq!(args(&set("./s \"M?a=1?b=2 -Q\"", "?a=", None, false).unwrap()), ["./s", "M?b=2 -Q"]);
        assert_eq!(args(&set("./s \"M?a=1\"'?b=2'", "?a=", None, false).unwrap()), ["./s", "M?b=2"]);
        assert!(set(UNREAL, "@1", None, false).is_err());
        assert_eq!(set_flag(UNREAL, "-crossplay", false).unwrap(), UNREAL.replace(" -crossplay", ""));
        assert_eq!(set_flag("./s", "-crossplay", true).unwrap(), "./s -crossplay");
        assert_eq!(set_flag(UNREAL, "-Crossplay", true).unwrap(), UNREAL);
    }
}
