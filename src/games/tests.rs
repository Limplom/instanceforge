//! Formate mit fiesen Werten, die Schnittstelle mit Beispielspielen und jede Beschreibung unter `games/` samt Auszügen.
use super::{*, format::Text};
use crate::{auth::testing::Panel, model::Role, servers::tests::{Fake, spec_of}, steam::tests::spec};
use axum::http::StatusCode;
use serde_json::json;
use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

/// Beispielspiele, nur in Tests vorhanden.
pub const EXAMPLES: [(&str, &str); 2] = [("test-a", include_str!("testdata/a.json")), ("_test-base", include_str!("testdata/base.json"))];

fn place(format: Format, name: &str) -> Place<'_> { Place { format, name, section: None, unreal: false, text: true } }

const INI: &str = "\u{feff}; Kommentar\r\nGlobal=1\r\n\r\n[Eins]\r\nName = Alt \r\n#Name=x\r\nZahl=5\r\n\r\n[Zwei]\r\nName=\"In Anführung\"\r\nLetzte=ä";
const CFG: &str = "// hostname \"nein\"\nhostname \"Alt\" // Name\nsv_cheats 0;sv_lan 1; say \"a;b\"\nset sv_x 'y'\nmap de dust\nexec banned.cfg\nleer";
const SII: &str = "SiiNunit\n{\nserver_config : _nameless.1 {\n lobby_name: \"Alt\"\n # max: 1\n max_players: 8 # Kommentar\n friendly: true\n}\n}\n";
const UE: &str = "[/Script/Pal.Pal]\nOptionSettings=(Rate=1.000000,ServerName=\"A, (B)=1\",Dead=None,List=(X,Y),Pw=\"\")\nRest=1\n";
const JSON: &str = "{\n  // Kommentar\n  \"a.b\": 1,\n  \"Cluster\": {\n    \"Name\": \"Alt\",\n    \"n\": 5, \"b\": true, \"x\": null\n  },\n  \"liste\": [1, \"zwei\", {\"k\": 1.50}],\n  \"leer\": {}\n}\n";
const LUA: &str = "-- Name = 1\nSandboxVars = {\n    Zombies = 4, -- Menge\n    Text = 'It\\'s',\n    Lore = { Speed = 2, Lang = [[a]b]] },\n    [\"mit punkt\"] = 1,\n}\nZahl = 3\n";
const XML: &str = "<?xml version=\"1.0\"?>\n<!-- <A><B>x</B></A> -->\n<A v='1'>\n  <B a=\"x &amp; y\">Alt &lt;1&gt;</B>\n  <C/>\n  <D><![CDATA[<roh>]]></D>\n</A>\n";
const BOH: &str = r##"// hostname = "nein";
#define X \
  1
hostname = "Alt ""x"" // kein Kommentar"; // Name
maxPlayers=8 ;
PassWord = "" ; time = 1.5; roh = ein Text
motd[] = { "a}", "b;", // }
  {"c", 5}, };
admins[] += {};
summe = "a" "b";
/* leer = 1; */ class Leer {};
class Params;
class Missions : Basis
{
	class DZ
	{
		template = "x.chernarus"; // Karte
	};
}
"##;
const LUAX: &str = "Player =\n{\n    Pos   = Vector3( -6550, 209, -3290 ), -- a, b\n    N = -5,\n    F = function(a, b) if a then return { b, \"end\" } end for i=1,2 do f(i) end repeat x() until y end,\n    S = \"a\" .. b.c[1]:d{ e = 1 } == nil and not f 'x',\n    H = 0x1F, E = 1e-5; T = { f(1), 2 }\n}\nG = a.b(\n  1\n)\nK = Konst\nM = 2 * 3\nZ = 7 W = 'w'\n";
const TOML: &str = "# a = 1\na = \"x \\\"y\\\" \\\\\" # Rest\nn = 5\n\n[s]\nc = [\"b\"]\n\n[s.t]\nb = true\n";
const PROP: &str = "<?xml version=\"1.0\"?>\n<ServerSettings>\n\t<property name=\"ServerName\"\t\t\tvalue=\"Alt\"/>\t<!-- Name -->\n\t<!-- <property name=\"Weg\" value=\"1\"/> -->\n\t<property value='5' name='Zahl'></property>\n</ServerSettings>\n";

#[test]
fn reads_formats() {
    let s = |section| Place { section: Some(section), ..place(Format::Ini, "name") };
    for (p, text, want) in [
        (place(Format::Ini, "Global"), INI, Some("1")), (place(Format::Ini, "Name"), INI, None), (s("eins"), INI, Some("Alt")), (s("Zwei"), INI, Some("In Anführung")), (s("Drei"), INI, None),
        (place(Format::Cfg, "hostname"), CFG, Some("Alt")), (place(Format::Cfg, "sv_lan"), CFG, Some("1")), (place(Format::Cfg, "SV_CHEATS"), CFG, Some("0")), (place(Format::Cfg, "sv_x"), CFG, Some("'y'")),
        (place(Format::Cfg, "map"), CFG, Some("de dust")), (place(Format::Cfg, "leer"), CFG, Some("")), (place(Format::Cfg, "b"), CFG, None),
        (place(Format::Sii, "lobby_name"), SII, Some("Alt")), (place(Format::Sii, "max_players"), SII, Some("8")), (place(Format::Sii, "max"), SII, None), (place(Format::Sii, "x"), " x: \"\\xc3\\xa4\\\"\"", Some("ä\"")),
        (place(Format::Space, "b"), "a 1\n# b 2\nb  zwei Wörter \nc\n", Some("zwei Wörter")), (place(Format::Space, "c"), "a 1\nc\n", Some("")),
        (place(Format::Json, "a.b"), JSON, Some("1")), (place(Format::Json, "Cluster.Name"), JSON, Some("Alt")), (place(Format::Json, "Cluster.x"), JSON, None), (place(Format::Json, "liste.2.k"), JSON, Some("1.50")), (place(Format::Json, "liste.9"), JSON, None),
        (place(Format::Lua, "SandboxVars.Zombies"), LUA, Some("4")), (place(Format::Lua, "SandboxVars.Text"), LUA, Some("It's")), (place(Format::Lua, "SandboxVars.Lore.Lang"), LUA, Some("a]b")), (place(Format::Lua, "Zahl"), LUA, Some("3")),
        (place(Format::Lua, "o.x.y"), "return { a = 1, o = { x = { y = true } } }", Some("true")),
        (place(Format::Bohemia, "hostname"), BOH, Some("Alt \"x\" // kein Kommentar")), (place(Format::Bohemia, "MAXplayers"), BOH, Some("8")), (place(Format::Bohemia, "password"), BOH, Some("")), (place(Format::Bohemia, "time"), BOH, Some("1.5")), (place(Format::Bohemia, "roh"), BOH, Some("ein Text")),
        (place(Format::Bohemia, "leer"), "/* leer = 1; */", None), (place(Format::Bohemia, "motd"), BOH, None), (place(Format::Bohemia, "summe"), BOH, None), (place(Format::Bohemia, "Missions.DZ.template"), BOH, Some("x.chernarus")), (place(Format::Bohemia, "DZ.template"), BOH, None), (place(Format::Bohemia, "x"), "", None),
        (place(Format::Lua, "Player.Pos"), LUAX, None), (place(Format::Lua, "Player.Pos.x"), LUAX, None), (place(Format::Lua, "Player.N"), LUAX, Some("-5")), (place(Format::Lua, "Player.F"), LUAX, None), (place(Format::Lua, "Player.S"), LUAX, None), (place(Format::Lua, "Player.H"), LUAX, Some("0x1F")), (place(Format::Lua, "Player.E"), LUAX, Some("1e-5")), (place(Format::Lua, "Player.T.2"), LUAX, Some("2")),
        (place(Format::Lua, "G"), LUAX, None), (place(Format::Lua, "K"), LUAX, None), (place(Format::Lua, "M"), LUAX, None), (place(Format::Lua, "Z"), LUAX, Some("7")), (place(Format::Lua, "W"), LUAX, Some("w")),
        (place(Format::Xml, "A/B"), XML, Some("Alt <1>")), (place(Format::Xml, "A/B@a"), XML, Some("x & y")), (place(Format::Xml, "A@v"), XML, Some("1")), (place(Format::Xml, "A/C"), XML, Some("")), (place(Format::Xml, "A/D"), XML, Some("<roh>")), (place(Format::Xml, "A/E"), XML, None),
        (place(Format::XmlProperty, "ServerName"), PROP, Some("Alt")), (place(Format::XmlProperty, "Zahl"), PROP, Some("5")), (place(Format::XmlProperty, "Weg"), PROP, None),
        (place(Format::Toml, "a"), TOML, Some("x \"y\" \\")), (place(Format::Toml, "n"), TOML, Some("5")), (place(Format::Toml, "b"), TOML, None), (Place { section: Some("s.t"), ..place(Format::Toml, "b") }, TOML, Some("true")), (Place { section: Some("s"), ..place(Format::Toml, "b") }, TOML, None),
    ] { assert_eq!(format::get(&p, text).unwrap().as_deref(), want, "{p:?}"); }
    let ue = |name| Place { section: Some("/Script/Pal.Pal"), unreal: true, ..place(Format::UeStruct, name) };
    for (name, want) in [("OptionSettings.ServerName", Some("A, (B)=1")), ("OptionSettings.Rate", Some("1.000000")), ("OptionSettings.List", Some("(X,Y)")), ("OptionSettings.Pw", Some("")), ("OptionSettings.X", None), ("Fehlt.X", None)] {
        assert_eq!(format::get(&ue(name), UE).unwrap().as_deref(), want, "{name}");
    }
}

#[test]
fn nasty_values_change_nothing_else() {
    let nasty = ["", "x", "Mein \"Server\"", "a'b", "x\"; quit; \"", "x // y", "https://a.b/c", "a;b", "#1", ";x", "a\\", "\\\"", "a\\b", "<b>&amp;</b>", "]]>", "-->", "a,b=(c)", "x\",AdminPassword=\"y", "]]", "--", "}", "{", "a|b", "ä漢😀", "=", "[Zwei]", " x", "x ", "$PWD", "%s", "1", "true", "null", "nil", "05", "1e5",
        "a\nb", "a\rb", "a\0b", "a\u{85}b", "a\u{2028}b", "\t"];
    let ini = |name, section: Option<&'static str>, unreal| Place { section, unreal, ..place(Format::Ini, name) };
    let ue = |name| Place { section: Some("/Script/Pal.Pal"), unreal: true, ..place(Format::UeStruct, name) };
    let cases: Vec<(Place, &str)> = vec![
        (ini("Name", Some("Eins"), false), INI), (ini("Name", Some("Zwei"), false), INI), (ini("Neu", Some("Zwei"), false), INI), (ini("Neu", Some("Drei"), false), INI), (ini("Neu", None, false), INI), (ini("Global", None, true), INI), (ini("Neu", Some("S"), true), ""),
        (place(Format::Cfg, "hostname"), CFG), (place(Format::Cfg, "sv_lan"), CFG), (place(Format::Cfg, "map"), CFG), (place(Format::Cfg, "leer"), CFG), (place(Format::Cfg, "neu"), CFG), (place(Format::Cfg, "neu"), ""),
        (place(Format::Toml, "a"), TOML), (place(Format::Toml, "neu"), TOML), (place(Format::Toml, "neu"), ""), (Place { section: Some("s.t"), ..place(Format::Toml, "neu") }, TOML), (Place { section: Some("neu"), ..place(Format::Toml, "x") }, TOML),
        (place(Format::Sii, "lobby_name"), SII), (place(Format::Sii, "max_players"), SII), (place(Format::Sii, "neu"), SII),
        (place(Format::Space, "b"), "a 1\nb 2\nc 3"), (place(Format::Space, "neu"), "a 1\nb 2\nc 3"), (place(Format::Space, "c"), "a 1\nc\nd 1"),
        (ue("OptionSettings.ServerName"), UE), (ue("OptionSettings.Dead"), UE), (ue("OptionSettings.Neu"), UE), (ue("Neu.X"), UE),
        (place(Format::Json, "Cluster.Name"), JSON), (place(Format::Json, "Cluster.n"), JSON), (place(Format::Json, "Cluster.x"), JSON), (place(Format::Json, "leer.neu"), JSON), (place(Format::Json, "neu.tief.x"), JSON), (place(Format::Json, "liste.1"), JSON), (place(Format::Json, "neu"), ""),
        (place(Format::Lua, "SandboxVars.Text"), LUA), (place(Format::Lua, "SandboxVars.Zombies"), LUA), (place(Format::Lua, "SandboxVars.Lore.neu"), LUA), (place(Format::Lua, "SandboxVars.neu.tief"), LUA), (place(Format::Lua, "neu"), LUA), (place(Format::Lua, "neu"), "return {}"),
        (place(Format::Bohemia, "hostname"), BOH), (place(Format::Bohemia, "maxPlayers"), BOH), (place(Format::Bohemia, "roh"), BOH), (place(Format::Bohemia, "neu"), BOH), (place(Format::Bohemia, "neu"), ""), (place(Format::Bohemia, "neu.a.b"), BOH), (place(Format::Bohemia, "Leer.a"), BOH), (place(Format::Bohemia, "Missions.DZ.template"), BOH), (place(Format::Bohemia, "Missions.DZ.neu"), BOH), (place(Format::Bohemia, "Missions.neu.x"), BOH), (place(Format::Bohemia, "neu"), "a = 1"),
        (place(Format::Lua, "Player.N"), LUAX), (place(Format::Lua, "Player.neu"), LUAX), (place(Format::Lua, "Z"), LUAX), (place(Format::Lua, "neu"), LUAX),
        (place(Format::Xml, "A/B"), XML), (place(Format::Xml, "A/B@a"), XML), (place(Format::Xml, "A/B@neu"), XML), (place(Format::Xml, "A/C"), XML), (place(Format::Xml, "A/C/N/M"), XML), (place(Format::Xml, "A/D"), XML), (place(Format::Xml, "A/N@x"), XML), (place(Format::Xml, "A/B"), ""),
        (place(Format::XmlProperty, "ServerName"), PROP), (place(Format::XmlProperty, "Zahl"), PROP), (place(Format::XmlProperty, "Neu"), PROP),
    ];
    // Je Text alle bekannten Werte: Nach jeder Änderung muss jeder andere noch derselbe sein
    let others: Vec<(Place, &str)> = vec![
        (ini("Global", None, false), INI), (ini("Name", Some("Eins"), false), INI), (ini("Zahl", Some("Eins"), false), INI), (ini("Name", Some("Zwei"), false), INI), (ini("Letzte", Some("Zwei"), false), INI),
        (place(Format::Cfg, "hostname"), CFG), (place(Format::Cfg, "sv_cheats"), CFG), (place(Format::Cfg, "sv_lan"), CFG), (place(Format::Cfg, "say"), CFG), (place(Format::Cfg, "map"), CFG), (place(Format::Cfg, "exec"), CFG), (place(Format::Cfg, "quit"), CFG),
        (place(Format::Sii, "lobby_name"), SII), (place(Format::Sii, "max_players"), SII), (place(Format::Sii, "friendly"), SII),
        (ue("OptionSettings.Rate"), UE), (ue("OptionSettings.ServerName"), UE), (ue("OptionSettings.Dead"), UE), (ue("OptionSettings.List"), UE), (ue("OptionSettings.Pw"), UE), (ue("OptionSettings.AdminPassword"), UE),
        (place(Format::Json, "a.b"), JSON), (place(Format::Json, "Cluster.Name"), JSON), (place(Format::Json, "Cluster.n"), JSON), (place(Format::Json, "Cluster.b"), JSON), (place(Format::Json, "liste.2.k"), JSON), (place(Format::Json, "liste.1"), JSON),
        (place(Format::Lua, "SandboxVars.Zombies"), LUA), (place(Format::Lua, "SandboxVars.Text"), LUA), (place(Format::Lua, "SandboxVars.Lore.Speed"), LUA), (place(Format::Lua, "Zahl"), LUA),
        (place(Format::Bohemia, "hostname"), BOH), (place(Format::Bohemia, "maxPlayers"), BOH), (place(Format::Bohemia, "password"), BOH), (place(Format::Bohemia, "time"), BOH), (place(Format::Bohemia, "roh"), BOH), (place(Format::Bohemia, "Missions.DZ.template"), BOH), (place(Format::Bohemia, "quit"), BOH),
        (place(Format::Lua, "Player.N"), LUAX), (place(Format::Lua, "Player.H"), LUAX), (place(Format::Lua, "Player.T.2"), LUAX), (place(Format::Lua, "Z"), LUAX), (place(Format::Lua, "W"), LUAX),
        (place(Format::Xml, "A@v"), XML), (place(Format::Xml, "A/B"), XML), (place(Format::Xml, "A/B@a"), XML), (place(Format::Xml, "A/D"), XML),
        (place(Format::XmlProperty, "ServerName"), PROP), (place(Format::XmlProperty, "Zahl"), PROP), (place(Format::XmlProperty, "Weg"), PROP),
    ];
    for (p, text) in cases {
        let mut worked = 0;
        for v in nasty {
            let Ok(new) = format::set(&p, text, Some(v)) else { assert!(!v.chars().all(char::is_alphanumeric) || v.is_empty(), "{p:?} lehnt {v:?} ab"); continue };
            worked += 1;
            assert!(!v.contains(format::is_control), "{v:?}");
            assert_eq!(format::get(&p, &new).unwrap().as_deref(), Some(v), "{p:?}\n{new}");
            for (o, _) in others.iter().filter(|o| std::ptr::eq(o.1, text) && (o.0.name, o.0.section) != (p.name, p.section)) {
                assert_eq!(format::get(o, &new).unwrap(), format::get(o, text).unwrap(), "{v:?} in {p:?} ändert {o:?}:\n{new}");
            }
            // Alles vor und hinter der geänderten Stelle ist gleich, sonst höchstens eine neue Zeile
            let (a, b): (Vec<_>, Vec<_>) = (text.lines().collect(), new.lines().collect());
            assert!(a.iter().filter(|l| !b.contains(l)).count() <= 1, "{p:?} {v:?}\n{new}");
        }
        assert!(worked >= 15, "{p:?}: nur {worked}");
    }
}

#[test]
fn exact_output() {
    let set = |p: Place, t: &str, v: Option<&str>| format::set(&p, t, v).unwrap();
    let eins = Place { section: Some("Eins"), ..place(Format::Ini, "Name") };
    assert_eq!(set(eins, INI, Some("Neu")), INI.replace("Alt ", "Neu "));
    assert_eq!(set(eins, INI, None), INI.replace("Name = Alt \r\n", ""));
    assert_eq!(set(Place { name: "Mehr", ..eins }, INI, Some("1")), INI.replace("Zahl=5\r\n", "Zahl=5\r\nMehr=1\r\n"));
    assert_eq!(set(Place { section: Some("Neu"), ..eins }, "a=1", Some("1")), "a=1\n\n[Neu]\nName=1\n");
    assert_eq!(set(place(Format::Ini, "x"), "[A]\nb=1\n", Some("1")), "x=1\n[A]\nb=1\n");
    let unreal = Place { unreal: true, ..place(Format::Ini, "m") };
    assert_eq!(set(unreal, "m=a\n", Some("http://x\\")), "m=\"http://x\\\\\"\n");
    assert_eq!(set(place(Format::Cfg, "sv_cheats"), CFG, Some("1")), CFG.replace("cheats 0", "cheats 1"));
    assert_eq!(set(place(Format::Cfg, "hostname"), CFG, Some("a;b//c")), CFG.replace("\"Alt\"", "\"a;b//c\""));
    assert_eq!(set(place(Format::Cfg, "hostname"), CFG, None), CFG.replace("hostname \"Alt\" // Name\n", ""));
    assert!(format::set(&place(Format::Cfg, "sv_lan"), CFG, None).is_err());
    assert_eq!(set(place(Format::Cfg, "x"), "a 1", Some("")), "a 1\nx \"\"\n");
    assert_eq!(set(place(Format::Sii, "max_players"), SII, Some("16")), SII.replace(": 8 #", ": 16 #"));
    assert_eq!(set(place(Format::Sii, "lobby_name"), SII, Some("ä\"")), SII.replace("Alt", "\\xc3\\xa4\\\""));
    assert_eq!(set(place(Format::Sii, "neu"), SII, Some("x")), SII.replace("true\n", "true\n neu: \"x\"\n"));
    let ue = |name| Place { section: Some("/Script/Pal.Pal"), unreal: true, text: false, ..place(Format::UeStruct, name) };
    assert_eq!(set(ue("OptionSettings.Rate"), UE, Some("2.5")), UE.replace("1.000000", "2.5"));
    assert_eq!(set(ue("OptionSettings.Neu"), UE, Some("2")), UE.replace("Pw=\"\"", "Pw=\"\",Neu=2"));
    assert_eq!(set(ue("OptionSettings.Dead"), UE, None), UE.replace("Dead=None,", ""));
    assert_eq!(set(place(Format::Json, "Cluster.n"), JSON, Some("6")), JSON.replace(": 5", ": 6"));
    assert_eq!(set(place(Format::Json, "Cluster.Name"), JSON, Some("6")), JSON.replace("Alt", "6"));
    assert_eq!(set(place(Format::Json, "Cluster.n"), JSON, None), JSON.replace(",\n    \"n\": 5", ""));
    assert_eq!(set(place(Format::Json, "Cluster.Name"), JSON, None), JSON.replace("\"Name\": \"Alt\",\n    ", ""));
    assert_eq!(set(Place { text: false, ..place(Format::Json, "neu.x") }, JSON, Some("6")), JSON.replace("\"leer\": {}", "\"leer\": {},\n  \"neu\": { \"x\": 6 }"));
    assert_eq!(set(Place { text: false, ..place(Format::Lua, "SandboxVars.Neu") }, LUA, Some("6")), LUA.replace("] = 1,", "] = 1,\n    Neu = 6,"));
    assert_eq!(set(place(Format::Lua, "Zahl"), LUA, None), LUA.replace("Zahl = 3", ""));
    assert_eq!(set(place(Format::Xml, "A/B"), XML, Some("<x>")), XML.replace("Alt &lt;1&gt;", "&lt;x&gt;"));
    assert_eq!(set(place(Format::Xml, "A/N"), XML, Some("1")), XML.replace("</D>\n", "</D>\n  <N>1</N>\n"));
    assert_eq!(set(place(Format::Xml, "A/C"), XML, None), XML.replace("  <C/>\n", ""));
    assert_eq!(set(place(Format::Xml, "A/B@a"), XML, None), XML.replace(" a=\"x &amp; y\"", ""));
    assert_eq!(set(place(Format::XmlProperty, "ServerName"), PROP, Some("a\"b")), PROP.replace("Alt", "a&quot;b"));
    assert_eq!(set(place(Format::XmlProperty, "Neu"), PROP, Some("1")), PROP.replace("</property>\n", "</property>\n\t<property name=\"Neu\" value=\"1\"/>\n"));
    assert_eq!(set(place(Format::XmlProperty, "Zahl"), PROP, None), PROP.replace("\t<property value='5' name='Zahl'></property>\n", ""));
    let b = |name| place(Format::Bohemia, name);
    let num = |name| Place { text: false, ..place(Format::Bohemia, name) };
    assert_eq!(set(b("hostname"), BOH, Some("a\"; b")), BOH.replace("Alt \"\"x\"\" // kein Kommentar", "a\"\"; b"));
    assert_eq!(set(b("maxplayers"), BOH, Some("60")), BOH.replace("=8 ;", "=60 ;"));
    assert_eq!(set(num("neu"), BOH, Some("1")), BOH.replace("\"b\";\n", "\"b\";\nneu = 1;\n"));
    assert_eq!(set(b("Leer.a"), BOH, Some("1")), BOH.replace("Leer {}", "Leer {\n    a = \"1\";\n}"));
    assert_eq!(set(num("Missions.DZ.n"), BOH, Some("1")), BOH.replace("// Karte\n", "// Karte\n\t\tn = 1;\n"));
    assert_eq!(set(b("Missions.DZ.template"), "a = 1;\r\n", Some("k")), "a = 1;\r\nclass Missions\r\n{\r\n    class DZ\r\n    {\r\n        template = \"k\";\r\n    };\r\n};\r\n");
    assert_eq!(set(b("hostname"), BOH, None), BOH.replace("hostname = \"Alt \"\"x\"\" // kein Kommentar\"; // Name\n", ""));
    assert_eq!(set(b("time"), BOH, None), BOH.replace("time = 1.5;", ""));
    assert_eq!(set(b("a"), "a = 1;\nb = 2;\nA = 3;\n", Some("4")), "a = 4;\nb = 2;\nA = 4;\n");
    for (p, t) in [(b("motd"), BOH), (b("summe"), BOH), (b("maxPlayers.x"), BOH), (b("Missions"), BOH), (place(Format::Lua, "Player.Pos"), LUAX), (place(Format::Lua, "Player.Pos.x"), LUAX), (place(Format::Lua, "K"), LUAX)] { assert!(format::set(&p, t, Some("1")).is_err(), "{p:?}"); }
    assert_eq!(set(place(Format::Lua, "Player.N"), LUAX, Some("3")), LUAX.replace("-5,", "3,"));
    // Doppelte bekommen alle denselben Wert
    assert_eq!(set(place(Format::Ini, "a"), "a=1\nb=2\na=3\n", Some("4")), "a=4\nb=2\na=4\n");
}

#[test]
fn broken_files_and_encodings() {
    for (format, text) in [
        (Format::Json, "{\"a\": "), (Format::Json, "[1"), (Format::Json, "{a: 1}"), (Format::Json, "{} x"), (Format::Json, "\"\\"), (Format::Json, "{\"x\": 1 2}"), (Format::Json, "{\"x\": {\"y\"}}"),
        (Format::Lua, "x = {"), (Format::Lua, "x = \"a"), (Format::Lua, "function f() end"), (Format::Lua, "x = f(1"), (Format::Lua, "x = f(1]"), (Format::Lua, "f(1)"), (Format::Lua, "x = 1 +"), (Format::Lua, "x = function() if end"), (Format::Lua, "x = end"), (Format::Lua, "x = = 1"),
        (Format::Bohemia, "x = \"a"), (Format::Bohemia, "x = \"a\nb\";"), (Format::Bohemia, "class A {"), (Format::Bohemia, "}"), (Format::Bohemia, "x"), (Format::Bohemia, "x[] = {"), (Format::Bohemia, "x[] = 1;"), (Format::Bohemia, "/* "), (Format::Bohemia, "x = {1};"), (Format::Bohemia, "class x {}; class {};"), (Format::Lua, "--[[ "), (Format::Lua, "x = '\\"),
        (Format::Xml, "<a>"), (Format::Xml, "<a></b>"), (Format::Xml, "<a b=>"), (Format::Xml, "<"), (Format::Xml, "</a>"), (Format::Xml, "<!-- "), (Format::XmlProperty, "<a x=\"1></a>"), (Format::Xml, "<!DOCTYPE a [ <x> "),
        (Format::UeStruct, "x=(a=1"), (Format::UeStruct, "x=(a=1))"), (Format::UeStruct, "x=1"), (Format::UeStruct, "x=(a=\"1)"),
    ] {
        let name = if format == Format::UeStruct { "x.a" } else { "x" };
        assert!(format::get(&place(format, name), text).is_err(), "{format:?} {text}");
        assert!(format::set(&place(format, name), text, Some("1")).is_err(), "{format:?} {text}");
    }
    for (format, open) in [(Format::Json, "{\"x\":"), (Format::Json, "["), (Format::Lua, "x={x="), (Format::Xml, "<x>"), (Format::UeStruct, "x=(("), (Format::Bohemia, "class x {"), (Format::Bohemia, "x[]={{"), (Format::Lua, "x=f(")] { assert!(format::get(&place(format, "x.a"), &open.repeat(100_000)).is_err()); }
    // Zufällig zerstörte Dateien: Fehler sind in Ordnung, Abstürze nicht
    for (format, text, name) in [(Format::Ini, INI, "Name"), (Format::Cfg, CFG, "sv_lan"), (Format::Sii, SII, "lobby_name"), (Format::UeStruct, UE, "OptionSettings.Rate"), (Format::Json, JSON, "Cluster.n"), (Format::Lua, LUA, "SandboxVars.Lore.Lang"), (Format::Bohemia, BOH, "Missions.DZ.template"), (Format::Lua, LUAX, "Player.H"), (Format::Xml, XML, "A/B"), (Format::XmlProperty, PROP, "Zahl"), (Format::Space, CFG, "map")] {
        for _ in 0..3000 {
            let mut data = text.as_bytes().to_vec();
            for _ in 0..rand::random_range(1..4) { let i = rand::random_range(0..data.len()); if rand::random() { data[i] = b"\"'{}[]()<>/\\=;,-\n\xe4"[rand::random_range(0..18)]; } else { data.truncate(i.max(1)); } }
            let Ok(mut t) = Text::decode(&data) else { continue };
            let p = place(format, name);
            if format::get(&p, &t.text).is_ok() && let Ok(new) = format::set(&p, &t.text, Some("neu")) { t.text = new; t.encode().unwrap(); }
            let _ = format::set(&p, &t.text, None);
        }
    }

    let ini = |data: &[u8], v: &str| { let mut t = Text::decode(data)?; t.text = format::set(&place(Format::Ini, "a"), &t.text, Some(v))?; t.encode() };
    assert_eq!(ini(b"\xef\xbb\xbfa=1\n", "\u{e4}").unwrap(), b"\xef\xbb\xbfa=\xc3\xa4\n");
    assert_eq!(ini(b"b=\xe4\na=1\n", "\u{f6}").unwrap(), b"b=\xe4\na=\xf6\n");
    assert!(ini(b"b=\xe4\na=1\n", "漢").is_err());
    let wide = |s: &str| [0xff, 0xfe].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>();
    assert_eq!(ini(&wide("b=😀\r\na=1\r\n"), "ä").unwrap(), wide("b=😀\r\na=ä\r\n"));
    assert!(Text::decode(b"\xff\xfe\x00").is_err() && Text::decode(b"\xff\xfe\x00\xd8").is_err());
}

// ---------- Schnittstelle ----------

struct Test { p: Panel, fake: Arc<Fake>, chef: String }
impl Test {
    async fn new() -> Self {
        let (p, fake) = Panel::with_runtime();
        p.user("chef", Role::Admin);
        p.user("kim", Role::User);
        let t = Self { chef: p.session("chef"), p, fake };
        assert_eq!(t.create(json!({})).await, StatusCode::OK);
        t.wait("stopped").await;
        t
    }
    async fn create(&self, more: Value) -> StatusCode {
        let mut j = json!({"name": "s", "type": "steam", "game": "test-a", "appid": 5, "port": "25840", "cmd": "./srv 'Insel'?Max=5 -name 'Mein Server' -port {PORT} \"$PWD\""});
        j.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.p.post("/api/servers", &self.chef, j).await.0
    }
    async fn get(&self, what: &str) -> Value { self.p.get(&format!("/api/servers/s/{what}"), &self.chef).await.1 }
    async fn post(&self, what: &str, body: Value) -> (u16, Value) { let (c, v) = self.p.post(&format!("/api/servers/s/{what}"), &self.chef, body).await; (c.as_u16(), v) }
    async fn wait(&self, want: &str) {
        for _ in 0..300 { if self.get("log").await["state"] == want { return; } tokio::time::sleep(Duration::from_millis(20)).await; }
        panic!("{want} nicht erreicht: {}", self.get("log").await);
    }
    async fn field(&self, key: &str) -> Value { self.get("config").await.as_array().unwrap().iter().find(|f| f["key"] == key).cloned().unwrap_or(Value::Null) }
    fn path(&self, file: &str) -> PathBuf { self.p.state.config.data.join("servers/s").join(file) }
    fn file(&self, file: &str) -> String { std::fs::read_to_string(self.path(file)).unwrap() }
    fn cmd(&self) -> String { spec_of(&self.p.state, "s")["cmd"].as_str().unwrap().into() }
}
const YES: Value = Value::Bool(true);

/// Pavlov: Name und Karten stehen in derselben Datei, aber in verschiedenen Schreibweisen.
#[test]
fn two_entries_for_one_file() {
    let (dir, store) = (crate::files::TestDir::new(), crate::files::TestDir::new());
    std::fs::write(dir.0.join("a.ini"), "[S]\nA=1\nB=1\n").unwrap();
    let game: Game = serde_json::from_value(json!({"files": {"x": {"path": "a.ini", "format": "ini"}, "y": {"path": "a.ini", "format": "ini"}}, "settings": [
        {"key": "a", "label": "A", "type": "int", "in": "x", "section": "S", "name": "A"}, {"key": "b", "label": "B", "type": "int", "in": "y", "section": "S", "name": "B"}]})).unwrap();
    let new = [("a".to_string(), "2".to_string()), ("b".to_string(), "3".to_string())].into();
    settings::save(&crate::files::ServerDir::open(&dir.0).unwrap(), &mut spec(), &game, &store.0, &new).unwrap();
    assert_eq!(std::fs::read_to_string(dir.0.join("a.ini")).unwrap(), "[S]\nA=2\nB=3\n");
}

#[tokio::test]
async fn config_of_a_stopped_server() {
    let t = Test::new().await;
    assert_eq!(spec_of(&t.p.state, "s")["ports"], "+1", "aus der Beschreibung");
    let c = t.get("config").await;
    assert_eq!(c.as_array().unwrap().iter().map(|f| f["key"].as_str().unwrap()).collect::<Vec<_>>(), ["name", "pw", "slots", "map", "cross", "rate", "pvp", "level", "mode"], "nach Überschriften, ohne Port");
    assert_eq!(c[0], json!({"key": "name", "label": "Servername", "group": "Allgemein", "type": "text", "options": "text", "custom": false, "value": "Mein Server", "default": null, "hint": "", "pending": false}));
    assert_eq!((&c[2]["options"], &c[2]["value"], &c[5]["options"]), (&json!([1, 64]), &json!("5"), &json!([0.5, null])));
    let level = t.field("level").await;
    assert_eq!((&level["options"], &level["custom"], &level["value"], &level["default"], &level["group"]), (&json!([["1", "Leicht"], ["2", "Schwer"]]), &json!(false), &json!("1"), &json!("1"), &json!("Welt")));
    // Die Datei fehlt noch: Es gelten die Werte, mit denen sie angelegt wird
    let pvp = t.field("pvp").await;
    assert_eq!((&pvp["value"], &pvp["default"]), (&json!("true"), &json!("false")));
    assert!(!t.path("cfg/server.ini").exists());

    assert_eq!(t.post("config", json!({"pvp": "false", "rate": "2.50", "pw": "geheim#1", "name": "Kims $(id) 'Server'", "map": "Neu/Karte", "slots": 9, "cross": "true", "level": "2"})).await, (200, json!({"restart": false})));
    assert_eq!(t.file("cfg/server.ini"), "; Anfang\n[S]\nPvP=0\nLevel=2\nPw=geheim#1\nRate=2.5\n");
    assert_eq!(t.cmd(), "./srv 'Neu/Karte'?Max='9' -name 'Kims $(id) '\\''Server'\\''' -port {PORT} \"$PWD\" -cross");
    assert_eq!((t.field("name").await["value"].clone(), t.field("cross").await["value"].clone(), t.field("pw").await["value"].clone()), (json!("Kims $(id) 'Server'"), json!("true"), json!("geheim#1")));

    // Leer heißt „nicht festgelegt“
    assert_eq!(t.post("config", json!({"rate": "", "level": "", "slots": "", "name": "", "pw": ""})).await.0, 200);
    assert_eq!(t.file("cfg/server.ini"), "; Anfang\n[S]\nPvP=0\nPw=\n");
    assert_eq!(t.cmd(), "./srv 'Neu/Karte' -port {PORT} \"$PWD\" -cross");
    assert_eq!((t.field("rate").await["value"].clone(), t.field("name").await["value"].clone(), t.field("pw").await["value"].clone(), t.field("rate").await["default"].clone()), (Value::Null, Value::Null, json!(""), json!("1")));
    let (code, e) = t.post("config", json!({"map": ""})).await;
    assert_eq!((code, e["error"].as_str().unwrap()), (400, "Karte: lässt sich nicht leeren, bitte einen Wert angeben"));

    let before = (t.file("cfg/server.ini"), t.cmd());
    for (body, error) in [
        (json!({"slots": "65"}), "Plätze: ganze Zahl von 1 bis 64"), (json!({"slots": "1.5"}), "Plätze: ganze Zahl von 1 bis 64"), (json!({"rate": "0.1"}), "Rate: Zahl (mit Punkt) ab 0.5"), (json!({"rate": "nan"}), "Rate: Zahl (mit Punkt) ab 0.5"),
        (json!({"level": "3"}), "Stufe: ungültiger Wert"), (json!({"pvp": ""}), "PvP: ungültiger Wert"), (json!({"pw": "a\nb"}), "Passwort: höchstens 300 Zeichen, ohne Zeilenumbruch"), (json!({"pw": " a"}), "Passwort: kein Leerzeichen am Anfang oder Ende"),
        (json!({"name": "x".repeat(301)}), "Servername: höchstens 300 Zeichen, ohne Zeilenumbruch"), (json!({"name": "a\"b"}), "Servername: Ein Anführungszeichen (\") geht im Startbefehl nicht"), (json!({"name": "a -log"}), "Servername: Ein Wort, das mit -, + oder / beginnt, geht im Startbefehl nicht"),
        (json!({"port": "1"}), "Unbekannte Einstellung: port"), (json!({"x": "1"}), "Unbekannte Einstellung: x"), (json!({"pvp": "true", "name": "a;b"}), "Servername: Ein Semikolon geht im Startbefehl nicht"),
        (json!({"mode": "x"}), "modus.json: Die Datei ist beschädigt oder anders aufgebaut als erwartet"),
    ] {
        if body.get("mode").is_some() { std::fs::write(t.path("modus.json"), "{").unwrap(); }
        let (code, e) = t.post("config", body.clone()).await;
        assert_eq!((code, e["error"].as_str().unwrap()), (400, error), "{body}");
        assert_eq!((t.file("cfg/server.ini"), t.cmd()), before, "alles oder nichts: {body}");
    }
    assert_eq!(t.p.get("/api/servers/s/config", &t.chef).await.0, StatusCode::BAD_REQUEST);
    std::fs::remove_file(t.path("modus.json")).unwrap();

    // Verweise nach draußen und zu große Dateien
    std::fs::write(t.p.state.config.data.join("fremd"), "[S]\nPvP=1\n").unwrap();
    std::fs::remove_file(t.path("cfg/server.ini")).unwrap();
    std::os::unix::fs::symlink("../../../fremd", t.path("cfg/server.ini")).unwrap();
    assert_eq!(t.post("config", json!({"pvp": "false"})).await.0, 400);
    std::fs::remove_file(t.path("cfg/server.ini")).unwrap();
    std::fs::write(t.path("cfg/server.ini"), vec![b'x'; 2 << 20]).unwrap();
    assert_eq!(t.p.get("/api/servers/s/config", &t.chef).await, (StatusCode::BAD_REQUEST, json!({"error": "cfg/server.ini: Datei zu groß"})));

    let log: Vec<String> = t.p.audit().into_iter().map(|r| r.1 + &r.2).collect();
    assert!(!log.iter().any(|l| l.contains("geheim#1")) && log.iter().any(|l| l.contains("pw: Passwort geändert") && l.contains("slots: 5 → 9") && l.contains("rate: – → 2.50")), "{log:?}");
}

#[tokio::test]
async fn running_server_gets_changes_at_the_next_start() {
    let t = Test::new().await;
    t.post("start", json!({})).await;
    t.wait("running").await;
    let start = "; Anfang\n[S]\nPvP=1\nLevel=1\nPort=25840\nQuery=25841\n";
    assert_eq!(t.file("cfg/server.ini"), start, "angelegt, Ports eingetragen");
    assert_eq!(t.post("config", json!({"pvp": "false", "level": "", "slots": "7"})).await, (200, json!({"restart": YES})));
    assert_eq!(t.file("cfg/server.ini"), start);
    let state = async |k: &str| { let f = t.field(k).await; (f["value"].clone(), f["pending"].clone()) };
    assert_eq!((state("pvp").await, state("level").await, state("slots").await, state("rate").await), ((json!("false"), YES), (Value::Null, YES), (json!("7"), YES), (Value::Null, json!(false))));
    // Zurückgenommen
    assert_eq!(t.post("config", json!({"level": "1"})).await, (200, json!({"restart": false})));
    assert_eq!(state("level").await, (json!("1"), json!(false)));
    assert_eq!(t.post("config", json!({"name": "a\"b"})).await.0, 400, "gleich melden, nicht erst beim Start");
    // Das Spiel schreibt seine Datei beim Beenden neu
    std::fs::write(t.path("cfg/server.ini"), "[S]\nPvP=1\nPort=1\nEigenes=x\n").unwrap();
    t.post("restart", json!({})).await;
    for _ in 0..200 { if t.file("cfg/server.ini").contains("PvP=0") { break; } tokio::time::sleep(Duration::from_millis(20)).await; }
    t.wait("running").await;
    assert_eq!(t.file("cfg/server.ini"), "[S]\nPvP=0\nPort=25840\nEigenes=x\nQuery=25841\n");
    assert!(t.cmd().contains("?Max='7'") && state("pvp").await == (json!("false"), json!(false)));
    // Beschädigte Datei: Start geht, was nicht eingetragen ist, bleibt vorgemerkt
    t.post("config", json!({"mode": "hart", "slots": "8"})).await;
    std::fs::write(t.path("modus.json"), "{").unwrap();
    t.post("stop", json!({})).await;
    t.wait("stopped").await;
    t.post("start", json!({})).await;
    t.wait("running").await;
    assert!(t.cmd().contains("?Max='8'") && t.get("log").await["log"].as_str().unwrap().contains("[Panel] Config nicht eingetragen: modus.json: Die Datei ist beschädigt"));
    std::fs::remove_file(t.path("modus.json")).unwrap();
    assert_eq!(state("mode").await, (json!("hart"), YES));
}

#[test]
fn ports_the_game_needs_are_always_open() {
    let mut s = spec();
    (s.game, s.port, s.ports) = ("satisfactory".into(), 7777, "7777".into());
    assert_eq!((fixed_ports(&s), s.all_ports()), (vec![8888], vec![7777, 8888]));
    (s.port, s.ports) = (7778, "9000".into());
    assert_eq!(s.all_ports(), [7778, 8889, 9000]);
    let dir = crate::files::TestDir::new();
    s.cmd = Some("./FactoryServer.sh -Port={PORT}".into());
    let game = of(&s).unwrap();
    assert!(settings::before_start(&crate::files::ServerDir::open(&dir.0).unwrap(), &dir.0, &mut s, game).is_empty());
    assert_eq!(s.cmd.unwrap(), "./FactoryServer.sh -Port={PORT} -ReliablePort='8889'");
}

#[tokio::test]
async fn saved_while_loading_and_entered_at_the_start() {
    let t = Test::new().await;
    let live = t.p.state.servers.get("s");
    for phase in [crate::model::State::Installing, crate::model::State::Updating] {
        let _reserved = live.reserve(phase).unwrap();
        let _files = live.files.lock().await;
        let save = async |j: Value| tokio::time::timeout(Duration::from_secs(5), t.post("config", j)).await.expect("wartet auf die Installation");
        assert_eq!(save(json!({"slots": "7", "pvp": "false", "mode": "hart"})).await, (200, json!({"restart": false})));
        for bad in [json!({"slots": "99"}), json!({"name": "a\"b"}), json!({"pvp": "false", "fehlt": "1"})] { assert_eq!(save(bad).await.0, 400); }
        for (k, v) in [("slots", "7"), ("pvp", "false"), ("mode", "hart")] { let f = t.field(k).await; assert_eq!((&f["value"], &f["pending"]), (&json!(v), &YES), "{k}"); }
        assert_eq!(t.post("lists", json!({"list": "namen", "value": "x"})).await.0, 409);
    }
    assert!(!t.path("cfg/server.ini").exists() && t.cmd().contains("?Max=5"), "nichts angefasst");
    // Diese Datei bringt erst die Installation mit
    std::fs::write(t.path("modus.json"), "{\"mode\": \"normal\"}").unwrap();
    t.post("start", json!({})).await;
    t.wait("running").await;
    assert!(t.file("cfg/server.ini").contains("PvP=0") && t.file("modus.json").contains("hart") && t.cmd().contains("?Max='7'"));
    for k in ["slots", "pvp", "mode"] { assert_eq!(t.field(k).await["pending"], json!(false), "{k}"); }
}

#[test]
fn shipped_file_still_missing() {
    let (dir, store) = (crate::files::TestDir::new(), crate::files::TestDir::new());
    let d = crate::files::ServerDir::open(&dir.0).unwrap();
    let game: Game = serde_json::from_value(json!({"files": {"x": {"path": "a.ini", "format": "ini", "create_from": "vorlage.ini"}}, "settings": [{"key": "a", "label": "A", "type": "int", "in": "x"}]})).unwrap();
    let new = [("a".to_string(), "2".to_string())].into();
    assert!(settings::defer(&d, &store.0, &spec(), &game, &new, false).is_err());
    settings::defer(&d, &store.0, &spec(), &game, &new, true).unwrap();
    std::fs::write(dir.0.join("vorlage.ini"), "a=1\nb=1\n").unwrap();
    assert!(settings::before_start(&d, &store.0, &mut spec(), &game).is_empty());
    assert_eq!(std::fs::read_to_string(dir.0.join("a.ini")).unwrap(), "a=2\nb=1\n");
}

#[tokio::test]
async fn game_lists_and_rights() {
    let t = Test::new().await;
    let want = json!({"checked": "docs", "notes": ["Hinweis"], "commands": [{"label": "Sagen", "cmd": "say {text}"}], "lists": [{"key": "admins", "label": "Admins", "id": "steamid64"}, {"key": "namen", "label": "Namen", "id": "name"}], "saves": "welt", "stop": true, "mods": null, "has_config": true});
    assert_eq!(t.get("game").await, want);
    let kim = t.p.session("kim");
    for (rights, commands, lists) in [("", 0, 0), ("console command", 1, 0), ("players", 0, 2)] {
        t.p.grant("kim", "s", rights);
        let g = t.p.get("/api/servers/s/game", &kim).await.1;
        assert_eq!((g["commands"].as_array().unwrap().len(), g["lists"].as_array().unwrap().len(), &g["saves"]), (commands, lists, &json!("welt")), "{rights}");
    }
    let steam = "76561198000000001";
    let add = async |v: &str| t.post("lists", json!({"list": "admins", "value": v})).await;
    assert_eq!(t.get("lists").await["admins"], json!({"label": "Admins", "id": "steamid64", "entries": []}));
    std::fs::create_dir_all(t.path("welt")).unwrap();
    std::fs::write(t.path("welt/admins.txt"), "// Liste\r\n76561198000000009 Lena\r\nkaputt").unwrap();
    assert_eq!(add(&format!(" {steam} ")).await, (200, json!({"restart": false})));
    assert_eq!(t.file("welt/admins.txt"), format!("// Liste\r\n76561198000000009 Lena\r\nkaputt\r\n{steam}\r\n"));
    assert_eq!(t.get("lists").await["admins"]["entries"], json!(["76561198000000009", "kaputt", steam]));
    assert_eq!(add(steam).await.0, 409);
    for bad in ["", "1", "76561198 00000001", "7656119800000000x", "76561198000000002\n76561198000000003", "765611980000000012"] { assert_eq!(add(bad).await.0, 400, "{bad}"); }
    for v in ["76561198000000009", "kaputt"] { assert_eq!(t.post("lists", json!({"list": "admins", "value": v, "remove": true})).await.0, 200); }
    assert_eq!(t.post("lists", json!({"list": "admins", "value": "kaputt", "remove": true})).await.0, 409);
    assert_eq!(t.file("welt/admins.txt"), format!("// Liste\r\n{steam}\r\n"));
    assert_eq!(t.post("lists", json!({"list": "x", "value": steam})).await.0, 400);
    for (v, code) in [("Kim Müller", 200), ("# x", 400), ("//x", 400), (&"x".repeat(65), 400), ("a\u{7}", 400)] { assert_eq!(t.post("lists", json!({"list": "namen", "value": v})).await.0, code, "{v}"); }
    t.post("start", json!({})).await;
    t.wait("running").await;
    assert_eq!(add("76561198000000005").await, (200, json!({"restart": YES})));
    assert!(t.p.audit().iter().any(|r| r.1 == format!("Admins: {steam} hinzugefügt") && r.2.is_empty()));
    assert_eq!(t.get("backups").await["src"], "welt");
}

#[tokio::test]
async fn stopping_and_counting() {
    let t = Test::new().await;
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    t.fake.1.lock().unwrap().push(udp.local_addr().unwrap());
    tokio::spawn(async move {
        let mut b = [0; 100];
        while let Ok((n, from)) = udp.recv_from(&mut b).await {
            let answer: &[u8] = if b[4] == b'T' && n > 5 { b"\xff\xff\xff\xffI\x11Name\0Karte\0x\0x\0\0\0\x01\x08\0" } else { b"\xff\xff\xff\xffD\x01\0Kim\0\0\0\0\0\0\0\0\0" };
            udp.send_to(answer, from).await.unwrap();
        }
    });
    assert_eq!(t.get("log").await["players"], Value::Null);
    t.post("start", json!({})).await;
    t.wait("running").await;
    for _ in 0..200 { if !t.get("log").await["players"].is_null() { break; } tokio::time::sleep(Duration::from_millis(20)).await; }
    let want = json!({"online": 1, "max": 8, "map": "Karte", "name": "Name", "names": ["Kim"]});
    assert_eq!(t.get("log").await["players"], want);
    assert_eq!(t.p.get("/api/servers", &t.chef).await.1[0]["players"], want);

    // Der eigene Befehl zum Beenden verlangt das Recht dafür
    let kim = t.p.session("kim");
    t.p.grant("kim", "s", "console command");
    for cmd in ["ende jetzt", "/ENDE jetzt 5", "say x; ende  jetzt", "quit"] { assert_eq!(t.p.post("/api/servers/s/cmd", &kim, json!({"cmd": cmd})).await.0, StatusCode::FORBIDDEN, "{cmd}"); }
    assert_eq!(t.p.post("/api/servers/s/cmd", &kim, json!({"cmd": "ende"})).await.0, StatusCode::OK);
    // Der nachgebaute Server kennt den Befehl nicht, nach der Wartezeit folgt SIGINT
    t.post("stop", json!({})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((t.fake.inputs("s").last().unwrap().as_str(), t.get("log").await["state"].as_str().unwrap()), ("ende jetzt 0", "stopping"));
    t.wait("stopped").await;
    assert!(t.get("log").await["log"].as_str().unwrap().contains("sende Strg-C"));
    assert_eq!(t.get("log").await["players"], Value::Null);
}

#[tokio::test]
async fn games_without_description() {
    let t = Test::new().await;
    t.post("delete", json!({})).await;
    assert_eq!(t.create(json!({"game": "steam"})).await, StatusCode::OK);
    t.wait("stopped").await;
    assert_eq!((t.get("config").await, t.get("lists").await), (json!([]), json!({})));
    assert_eq!(t.get("game").await, json!({"checked": null, "notes": [], "commands": [], "lists": [], "saves": null, "stop": false, "mods": null, "has_config": false}));
    assert_eq!(t.post("config", json!({"Passwort": "geheim-xyz"})).await.0, 400);
    assert!(!t.p.audit().iter().any(|r| r.1.contains("geheim-xyz")));
    assert_eq!(spec_of(&t.p.state, "s")["ports"], "");
    t.post("start", json!({})).await;
    t.wait("running").await;
    t.post("stop", json!({})).await;
    t.wait("stopped").await;
    assert!(t.fake.inputs("s").is_empty(), "ohne Beschreibung gleich SIGINT");
}

#[test]
fn templates() {
    let raw = |l: &[(&str, &str)]| load(&l.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>());
    let (games, errors) = raw(&EXAMPLES);
    assert!(errors.is_empty() && !games.contains_key("_test-base"), "{errors:?}");
    let (games, errors) = raw(&[("gut", "{}"), ("kaputt", "{"), ("feld", "{\"tippfehler\": 1}"), ("ohne", "{\"extends\": \"_fehlt\"}"), ("_a", "{\"extends\": \"_b\"}"), ("_b", "{\"extends\": \"_a\"}"), ("kreis", "{\"extends\": \"_a\"}")]);
    assert_eq!((games.len(), errors.len()), (1, 4), "{errors:?}");
}

/// Bedrock und Pumpkin: Ports und die eigene Adresse stehen vor dem Start in der Datei, eine selbst gewählte bleibt.
#[test]
fn native_servers() {
    let t = crate::files::TestDir::new();
    let (d, store) = (t.dir(), t.0.join("store"));
    let mut s = spec();
    (s.kind, s.port, s.cmd) = (crate::model::Kind::Pumpkin, 30000, None);
    let game = of(&s).unwrap();
    let value = |d: &crate::files::ServerDir, s: &ServerSpec, key: &str| serde_json::to_value(settings::config(d, &store, s, game).unwrap()).unwrap().as_array().unwrap().iter().find(|x| x["key"] == key).unwrap()["value"].as_str().map(str::to_owned);
    assert_eq!(before_start(&d, &store, &mut s, game), Vec::<String>::new());
    let text = String::from_utf8(d.read("pumpkin.toml", 9999).unwrap()).unwrap();
    assert!(text.contains("[networking.java]\nmax_players = 20\nmotd = \"Pumpkin Server\"\naddress = \"0.0.0.0:30000\"\n") && text.contains("address = \"0.0.0.0:30001\"") && text.contains("[telemetry]\nenabled = false"), "{text}");
    assert_eq!(s.all_ports(), [30000, 30001]);
    let own = value(&d, &s, "external_ip");
    // Neue Adresse des Rechners: Die alte hatte das Panel eingetragen, also ersetzt es sie
    if let Some(own) = own.filter(|x| !x.is_empty()) {
        let change = |ip: &str| { let mut spec = s.clone(); settings::save(&d, &mut spec, game, &store, &[("external_ip".to_owned(), ip.to_owned())].into()).unwrap(); settings::saved(&store).unwrap(); };
        change("10.9.9.9");
        std::fs::write(store.join("adresse"), "10.9.9.9").unwrap();
        before_start(&d, &store, &mut s.clone(), game);
        assert_eq!(value(&d, &s, "external_ip"), Some(own));
        change("203.0.113.7");
        before_start(&d, &store, &mut s.clone(), game);
        assert_eq!(value(&d, &s, "external_ip").as_deref(), Some("203.0.113.7"));
    }

    s.kind = crate::model::Kind::Bedrock;
    let list = &of(&s).unwrap().lists[0];
    let entries = || list.show(&d).unwrap()["entries"].clone();
    assert_eq!(entries(), json!([]));
    list.change(&d, "Kim Test", false).unwrap();
    assert!(list.change(&d, "kim test", false).is_err() && list.change(&d, "a\nb", false).is_err() && list.change(&d, "Lena", true).is_err());
    d.write("allowlist.json", br#"[{"name": "Kim Test", "xuid": "5"}, {"name": "Lena"}]"#).unwrap();
    list.change(&d, "Lena", true).unwrap();
    assert_eq!((entries(), String::from_utf8(d.read("allowlist.json", 999).unwrap()).unwrap().contains("xuid")), (json!(["Kim Test"]), true));
    d.write("allowlist.json", b"{").unwrap();
    assert!(list.show(&d).is_err() && list.change(&d, "Max", false).is_err());
}

// ---------- Beschreibungen unter games/ ----------

/// Spiele der Oberfläche mit ihrem Startbefehl.
fn catalogue() -> HashMap<String, String> {
    let js = include_str!("../../web/games.js");
    let table: HashMap<String, Value> = serde_json::from_str(&format!("{}}}", js.split_once("const katalog=").unwrap().1.split_once("\n};").unwrap().0)).unwrap();
    let mut all: HashMap<String, String> = table.into_iter().map(|(k, v)| (k, v["cmd"].as_str().unwrap().into())).collect();
    for line in js.lines().filter(|l| l.contains(":{n:'")) {
        if let (Some((key, _)), Some((_, cmd))) = (line.split_once(":{"), line.split_once(",cmd:'")) { all.insert(key.into(), cmd.rsplit_once('\'').unwrap().0.into()); }
    }
    for key in ["bedrock", "pumpkin"] { assert!(js.contains(&format!("{key}:{{n:'"))); all.insert(key.into(), String::new()); } // ohne Startbefehl
    assert!(all.len() > 90 && all["palworld"].starts_with("./PalServer.sh") && all["valheim"].ends_with("\"$PWD/welt\""));
    all
}

fn relative(path: &str) -> bool { !path.is_empty() && !path.starts_with(['/', '~']) && !path.contains('\\') && path.split('/').all(|p| !p.is_empty() && p != ".." && p != ".") }

/// Ein anderer erlaubter Wert als `old`.
fn other(s: &Setting, old: Option<&str>) -> crate::error::Result<String> {
    let v = match s.kind {
        Type::Bool => (old != Some("true")).to_string(),
        Type::Select => s.options.iter().map(|o| o.0.clone()).find(|o| Some(o.as_str()) != old && !o.is_empty()).unwrap_or_else(|| "Eigene_1".into()),
        Type::Int | Type::Float => {
            let low = s.min.or(s.max.map(|m| m - 9.0)).unwrap_or(1.0).ceil();
            let v = if old == Some(low.to_string().as_str()) { (low + 1.0).min(s.max.unwrap_or(f64::MAX)) } else { low };
            // Bereiche wie 0 bis 1 bei Kommazahlen
            if s.kind == Type::Float && s.max.is_some_and(|m| m < low) { (s.min.unwrap_or(0.0) + s.max.unwrap_or(1.0)) / 2.0 } else { v }.to_string()
        }
        // Möglichst dieselbe Schreibweise (mit oder ohne Anführungszeichen) wie bisher
        _ if old.is_some_and(|o| o.parse::<f64>().is_ok()) => if old == Some("17") { "18" } else { "17" }.into(),
        _ => if old.is_some_and(format::simple) { "NeuerWert1" } else { "Neuer Wert 1" }.into(),
    };
    s.check(&Value::from(v))
}

/// Alles, was an einer Beschreibung nicht stimmt.
fn problems(key: &str, game: &Game, commands: &HashMap<String, String>, samples: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut need = |ok: bool, what: String| if !ok { out.push(format!("{key}: {what}")) };
    let empty = String::new();
    let command = commands.get(key);
    need(command.is_some(), "steht nicht in web/games.js".into());
    let command = command.unwrap_or(&empty);
    need(game.checked.is_some(), "checked fehlt".into());
    need(!game.sources.is_empty() && game.sources.iter().all(|s| s.starts_with("https://") || s.starts_with("http://")), "sources fehlt oder ist keine Adresse".into());
    for (k, f) in &game.files {
        need(k != "cmd" && relative(&f.path) && f.create_from.as_deref().is_none_or(relative), format!("files.{k}: Pfad ungültig"));
        need(f.create.is_none() || f.create_from.is_none(), format!("files.{k}: create und create_from zugleich"));
        need(game.settings.iter().any(|s| s.place == *k), format!("files.{k} wird nicht benutzt"));
    }
    let twice = |l: Vec<&str>| { let mut seen = BTreeSet::new(); l.into_iter().find(|x| !seen.insert(x.to_string())).map(str::to_owned) };
    for (what, l) in [("settings", game.settings.iter().map(|s| s.key.as_str()).collect::<Vec<_>>()), ("lists", game.lists.iter().map(|s| s.key.as_str()).collect()), ("commands", game.commands.iter().map(|s| s.label.as_str()).collect())] {
        let double = twice(l);
        need(double.is_none(), format!("{what}: {double:?} doppelt"));
    }
    let mut s = spec();
    (s.port, s.cmd) = (27000, Some(command.clone()));
    if let Some(q) = &game.query { need(query::port(&s, Some(game)).is_some(), format!("query.port {} ergibt keinen Port", q.port)); }
    need(game.ports.as_deref().is_none_or(|p| !p.is_empty() && extra_ports(p, 27000).is_some()), "ports ungültig".into());
    need(game.saves.as_deref().is_none_or(relative), "saves: relativer Pfad erwartet".into());
    need(game.notes.len() <= 3, "höchstens drei notes".into());
    let line = |c: &str| !c.trim().is_empty() && !c.contains(format::is_control);
    need(game.stop.as_deref().is_none_or(line), "stop ungültig".into());
    for c in &game.commands { need(line(&c.cmd) && line(&c.label) && !c.cmd.replacen("{text}", "", 1).contains(['{', '}']), format!("Befehl {}", c.label)); }
    for l in &game.lists { need(relative(&l.file) && !l.label.is_empty(), format!("Liste {}", l.key)); }

    for s in &game.settings {
        let mut need = |ok: bool, what: &str| need(ok, format!("{}: {what}", s.key));
        need(!s.key.is_empty() && s.key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)), "key ungültig");
        need(s.port.is_some() || !s.label.is_empty() && !s.group.is_empty(), "label oder group fehlt");
        need(s.port.as_deref().is_none_or(|p| resolve_port(p, 27000).is_some()), "port ungültig");
        need((s.kind == Type::Select) == !s.options.is_empty(), "options genau bei select");
        need(twice(s.options.iter().map(|o| o.0.as_str()).collect()).is_none(), "options doppelt");
        need(!s.custom || s.kind == Type::Select, "custom nur bei select");
        need(s.min.is_none() && s.max.is_none() || matches!(s.kind, Type::Int | Type::Float) || s.kind == Type::Text && s.min.is_none(), "min und max nur bei Zahlen, max auch bei Text");
        need(s.min.zip(s.max).is_none_or(|(a, b)| a < b), "min muss kleiner als max sein");
        need(s.on.is_some() == s.off.is_some() && (s.on.is_none() || s.kind == Type::Bool), "true und false nur zusammen und bei bool");
        if let Some(d) = &s.default {
            let shown = s.show(d);
            let fits = shown.is_some_and(|d| s.check(&Value::from(d.clone())).is_ok_and(|v| v == d));
            need(fits || d.is_empty(), &format!("default {d:?} passt nicht zum Typ"));
        }
        if s.place == "cmd" {
            need(s.name.is_none() && s.section.is_none(), "name und section gibt es im Startbefehl nicht");
            let Some(arg) = s.arg.as_deref() else { need(false, "arg fehlt"); continue };
            let form = arg.starts_with('?') && arg.ends_with('=') || arg.strip_prefix('@').is_some_and(|n| n.parse::<usize>().is_ok_and(|n| n > 0)) || arg.split(' ').count() <= 2 && !arg.starts_with(['?', '@']) && arg.split(' ').all(|w| !w.is_empty());
            need(form, "arg hat keine erlaubte Form");
            let old = match s.read_cmd(arg, command) { Ok(v) => v, Err(e) => { need(false, &format!("Startbefehl nicht lesbar: {e}")); continue } };
            if s.port.is_some() { continue; }
            let Ok(new) = other(s, old.as_deref()) else { need(false, "kein erlaubter Wert zum Prüfen"); continue };
            let set = if s.is_flag() { cmd::set_flag(command, arg, new == "true") } else { cmd::set(command, arg, Some(&s.store(&new, None)), s.listed(&new)) };
            match set.and_then(|c| s.read_cmd(arg, &c)) { Ok(v) => need(v.as_deref() == Some(&new), &format!("im Startbefehl steht danach {v:?} statt {new:?}")), Err(e) => need(false, &format!("Setzen auf {new:?}: {e}")) }
            for o in &s.options { need(cmd::set(command, arg, Some(&o.0), true).is_ok(), &format!("Auswahl {:?} geht im Startbefehl nicht", o.0)); }
            continue;
        }
        need(s.arg.is_none(), "arg nur bei in: cmd");
        let Some(file) = game.files.get(&s.place) else { need(false, &format!("in: {:?} steht nicht in files", s.place)); continue };
        need(s.section.is_none() || matches!(file.format, Format::Ini | Format::UeStruct | Format::Toml), "section nur bei ini, ue-struct und toml");
        need(file.format != Format::UeStruct || s.name.as_deref().unwrap_or(&s.key).contains('.'), "name braucht die Form Schlüssel.Name");
        if let Some(text) = &file.create {
            let (at, Ok(old)) = (s.at(file), format::get(&s.at(file), text)) else { need(false, "create ist nicht lesbar"); continue };
            let shown = old.as_deref().and_then(|v| s.show(v));
            need(old.is_none() || shown.is_some(), "Wert in create passt nicht zu true und false");
            if let Ok(new) = other(s, shown.as_deref()) { need(format::set(&at, text, Some(&s.store(&new, old.as_deref()))).is_ok(), "lässt sich in create nicht setzen"); }
        }
    }

    // Auszüge der echten Dateien
    for (k, f) in &game.files {
        let mut need = |ok: bool, what: String| need(ok, format!("Auszug {}: {what}", f.path));
        let mine: Vec<&Setting> = game.settings.iter().filter(|s| s.place == *k).collect();
        let Ok(data) = std::fs::read(samples.join(key).join(&f.path)) else { need(game.checked != Some(Checked::Real) || mine.is_empty(), "fehlt".into()); continue };
        let sample = match Text::decode(&data) { Ok(t) => t, Err(e) => { need(false, e.to_string()); continue } };
        need(sample.encode().unwrap() == data, "Kodierung geht verloren".into());
        for s in &mine {
            let mut need = |ok: bool, what: &str| need(ok, format!("{}: {what}", s.key));
            let at = s.at(f);
            let raw = match format::get(&at, &sample.text) { Ok(Some(v)) => v, Ok(None) => { need(false, "steht nicht darin"); continue } Err(e) => { need(false, &e.to_string()); continue } };
            let shown = s.show(&raw);
            need(shown.is_some(), &format!("{raw:?} passt nicht zu true und false"));
            if let Some(v) = &shown && s.port.is_none() { need(v.is_empty() || s.check(&Value::from(v.clone())).is_ok(), &format!("der Wert {v:?} ist nach der Beschreibung nicht erlaubt")); }
            let Ok(new) = other(s, shown.as_deref()) else { need(false, "kein erlaubter Wert zum Prüfen"); continue };
            let new = s.store(&new, Some(&raw));
            let changed = match format::set(&at, &sample.text, Some(&new)) { Ok(t) => t, Err(e) => { need(false, &format!("Setzen auf {new:?}: {e}")); continue } };
            need(format::get(&at, &changed).unwrap().as_deref() == Some(&new), "nach dem Setzen steht etwas anderes da");
            for o in &mine { if (o.at(f).name, &o.section) != (at.name, &s.section) { need(format::get(&o.at(f), &changed).ok() == format::get(&o.at(f), &sample.text).ok(), &format!("ändert auch {}", o.key)); } }
            // Zurück auf den alten Wert muss Byte für Byte die alte Datei ergeben
            let back = format::set(&at, &changed, Some(&raw)).map(|text| { let mut t = Text::decode(&data).unwrap(); t.text = text; t.encode().unwrap() });
            need(back.is_ok_and(|b| b == data), "der Rest der Datei bleibt nicht gleich");
        }
    }
    out
}

#[test]
fn every_description() {
    let commands = catalogue();
    for (key, cmd) in &commands { assert!(cmd.is_empty() || cmd::get(cmd, "-gibt-es-nicht").is_ok() && cmd::set_flag(cmd, "-neu", true).is_ok(), "{key}: Startbefehl nicht lesbar: {cmd}"); }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("games");
    let raw: Vec<(String, String)> = EMBEDDED.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let (games, mut errors) = load(&raw);
    let mut names: Vec<_> = games.keys().collect();
    names.sort();
    for name in names { errors.extend(problems(name, &games[name], &commands, &root.join("samples"))); }
    for e in std::fs::read_dir(root.join("samples")).into_iter().flatten() {
        let name = e.unwrap().file_name().into_string().unwrap();
        if !games.contains_key(&name) { errors.push(format!("samples/{name}: ohne Beschreibung")); }
    }
    assert!(errors.is_empty(), "\n{}\n{} Fehler in {} Beschreibungen", errors.join("\n"), errors.len(), games.len());
}

/// Klingen nach Mods oder fremden Inhalten, laden auf dem Server aber nichts. Wer hier etwas einträgt, hat das geprüft.
const HARMLESS: [(&str, &str); 22] = [
    ("sv_downloadurl", "laden nur die Spieler"), ("sv_allowdownload", "laden nur die Spieler"), ("sv_workshop_clientdownload", "laden nur die Spieler"), ("Allow_Download", "laden nur die Spieler"),
    ("sv_loadingurl", "Webseite beim Spieler"), ("BannerURL", "Bild beim Spieler"), ("ClickURL", "Verweis beim Spieler"), ("server.url", "Verweis beim Spieler"), ("ServerWebsiteURL", "Verweis beim Spieler"),
    ("mods_optioning", "Regel für die Spieler"), ("bDisableClientMods", "Regel für die Spieler"), ("bAllowClientMod", "Regel für die Spieler"), ("allowAssetsMismatch", "Regel für die Spieler"), ("checkAssetsDigest", "Regel für die Spieler"), ("texturepack-required", "Regel für die Spieler"),
    ("verifySignatures", "Regel für die Spieler"), ("serverCommandPassword", "nur ein Passwort"), ("profiles", "Ordner für Protokolle"), ("bCustomServer", "schaltet nur Funktionen frei"),
    ("mutators", "wählt Regeln aus, die schon auf dem Server liegen"), ("CollectionDropRate", "Ertrag beim Sammeln"), ("CollectionObjectRespawnSpeedRate", "Ertrag beim Sammeln"),
];

/// Klingt diese Einstellung danach, als lüde sie Mods oder andere fremde Inhalte?
fn suspicious(s: &Setting) -> bool {
    let text = [&s.key, &s.label, &s.hint, s.name.as_deref().unwrap_or_default(), s.arg.as_deref().unwrap_or_default()].join(" ");
    // `ActiveMods` in Wörter teilen, sonst träfe „mod“ auch „Modus“
    let mut words = String::new();
    for c in text.chars() { if c.is_uppercase() { words.push(' '); } words.push(c); }
    words.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w.ends_with("mod") || w.ends_with("mods"))
        || ["workshop", "ugc", "plugin", "addon", "collection", "theater", "mutator", "download", "url", "texturepack", "assets"].iter().any(|w| text.to_lowercase().contains(w))
        // Nimmt auch `workshop/123`
        || s.arg() == Some("+map")
}

#[test]
fn fields_that_load_mods_are_marked() {
    let raw: Vec<(String, String)> = EMBEDDED.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let (games, _) = load(&raw);
    let shown = || games.iter().flat_map(|(g, game)| game.settings.iter().filter(|s| s.port.is_none()).map(move |s| (g, s)));
    let missing: Vec<_> = shown().filter(|(_, s)| s.mods.is_none() && suspicious(s) && !HARMLESS.iter().any(|h| h.0 == s.key)).map(|(g, s)| format!("{g}: {}", s.key)).collect();
    assert!(missing.is_empty(), "Laden diese Felder Mods oder fremde Inhalte? Dann \"mods\" setzen (docs/GAMES.md), sonst in HARMLESS eintragen: {missing:?}");
    for (key, _) in HARMLESS { assert!(shown().any(|(_, s)| s.key == key && s.mods.is_none() && suspicious(s)), "{key} gehört nicht mehr in HARMLESS"); }
    // Das Kennzeichen passt zum Feld, und was die Beschreibung selbst anbietet, bleibt frei
    for (g, s) in shown() {
        match s.mods {
            None | Some(NeedsMods::Always) => {}
            Some(NeedsMods::Own) => assert!(s.custom, "{g}: {}", s.key),
            Some(NeedsMods::Workshop) => assert!(s.custom || s.kind == Type::Text, "{g}: {}", s.key),
        }
        if s.mods != Some(NeedsMods::Always) { for o in &s.options { assert!(!s.needs_mods(&o.0), "{g}: {} {}", s.key, o.0); } }
    }
    for (game, key, v, want) in [
        ("ark", "ActiveMods", "", true), ("ark", "map", "Ragnarok", false), ("ark", "map", "/Game/Mods/1/X", true), ("rust", "levelurl", "https://a/b.map", true), ("pz", "Map", "Muldraugh, KY", true),
        ("tf2", "map", "cp_eigene", false), ("tf2", "map", "workshop/123", true), ("tf2", "map", "WORKSHOP\\123", true), ("tf2", "map", "cp_x.ugc123", true), ("bs", "map", "workshop/1", true),
        ("pvr", "map", "UGC1234", true), ("pvr", "map", "eigene", false), ("ql", "serverstartup", "steam_downloadugc 1", true), ("ql", "serverstartup", "startRandomMap", false), ("gmod", "gamemode", "darkrp", true),
    ] { assert_eq!(games[game].setting(key).unwrap().needs_mods(v), want, "{game} {key} {v}"); }
}

/// Die Prüfung oben muss Fehler auch finden.
#[test]
fn mistakes_are_found() {
    let dir = crate::files::TestDir::new();
    std::fs::create_dir_all(dir.0.join("gut")).unwrap();
    std::fs::write(dir.0.join("gut/a.cfg"), "a \"1\" // x\nb 2\n").unwrap();
    let commands = HashMap::from([("gut".to_string(), "./x -n 1".to_string())]);
    let test = |change: &dyn Fn(&mut Value)| {
        let mut j = json!({"checked": "real", "sources": ["https://x"], "files": {"m": {"path": "a.cfg", "format": "cfg"}}, "settings": [
            {"key": "a", "label": "A", "type": "int", "in": "m", "min": 0, "max": 9}, {"key": "b", "label": "B", "type": "text", "in": "m"}, {"key": "n", "label": "N", "type": "int", "in": "cmd", "arg": "-n"}]});
        change(&mut j);
        let (games, mut errors) = load(&[("gut".into(), j.to_string())]);
        if let Some(g) = games.get("gut") { errors.extend(problems("gut", g, &commands, &dir.0)); }
        errors
    };
    assert_eq!(test(&|_| {}), Vec::<String>::new());
    let set = |path: &'static str, v: Value| move |j: &mut Value| { let (p, k) = path.rsplit_once('/').unwrap(); let at = j.pointer_mut(p).unwrap(); at[k] = v.clone(); };
    for change in [
        set("/checked", Value::Null), set("/sources", json!([])), set("/files/m/path", json!("../a.cfg")), set("/files/m/path", json!("b.cfg")), set("/files/m/format", json!("yaml")), set("/settings/0/key", json!("b")), set("/settings/0/key", json!("fehlt")),
        set("/settings/0/in", json!("x")), set("/settings/0/max", json!(0.5)), set("/settings/0/default", json!("x")), set("/settings/0/type", json!("select")), set("/settings/1/options", json!([["a", "A"]])), set("/settings/1/arg", json!("-x")), set("/settings/2/arg", json!("?x")),
        set("/settings/2/arg", json!("@")), set("/settings/0/tippfehler", json!(1)), set("/query", json!({"port": "x"})), set("/ports", json!("x")), set("/saves", json!("/x")), set("/stop", json!("a\nb")), set("/commands", json!([{"label": "x", "cmd": "say {name}"}])),
    ] { assert!(!test(&change).is_empty()); }
}
