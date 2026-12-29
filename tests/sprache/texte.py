#!/usr/bin/env python3
"""Prüft, ob die Übersetzungen in web/ zu den Texten im Code passen. Aufruf: texte.py [Anzahl der Beispiele]"""
import json, re, sys
from pathlib import Path

WURZEL = Path(__file__).resolve().parents[2]
WEB = WURZEL / "web"
SPRACHEN = ("en", "fr", "es", "pl", "tr")
WORT = re.compile(r"[A-Za-zÄÖÜäöüß]{2}")


def js_texte(quelle):
    """Zeichenketten aus JavaScript, ${…} wird zu {0}, {1} …; auch Texte innerhalb von ${…}."""
    aus, i, n = [], 0, len(quelle)
    while i < n:
        c = quelle[i]
        if quelle.startswith("//", i) and (i == 0 or quelle[i - 1] in "\n ;}"):
            i = quelle.find("\n", i); i = n if i < 0 else i; continue
        if c == "/" and quelle[i - 1] in "(,=:!&|?{};" and quelle[i + 1] not in "/*":  # regulärer Ausdruck
            i += 1; klasse = False
            while quelle[i] != "/" or klasse:
                if quelle[i] == "\\": i += 1
                elif quelle[i] == "[": klasse = True
                elif quelle[i] == "]": klasse = False
                i += 1
            i += 1; continue
        if c in "'\"":
            j, t = i + 1, ""
            while quelle[j] != c:
                if quelle[j] == "\\": j += 1; t += {"n": "\n"}.get(quelle[j], quelle[j])
                else: t += quelle[j]
                j += 1
            aus.append(t); i = j + 1; continue
        if c == "`":
            j, t, nr = i + 1, "", 0
            while quelle[j] != "`":
                if quelle.startswith("${", j):
                    k, tiefe = j + 2, 1
                    while tiefe:
                        if quelle[k] == "`":  # verschachtelte Vorlage überspringen
                            k = quelle.index("`", k + 1)
                        elif quelle[k] in "'\"": k = quelle.index(quelle[k], k + 1)
                        elif quelle[k] == "{": tiefe += 1
                        elif quelle[k] == "}": tiefe -= 1
                        k += 1
                    aus += js_texte(quelle[j + 2:k - 1]); t += "{%d}" % nr; nr += 1; j = k
                elif quelle[j] == "\\": t += quelle[j + 1]; j += 2
                else: t += quelle[j]; j += 1
            aus.append(t); i = j + 1; continue
        i += 1
    return aus


RUST = re.compile(r"""//[^\n]*|/\*.*?\*/|b?'(?:[^'\\]|\\.[^']*)'|(?P<roh>b?r(?P<z>\#*)"(?P<r>.*?)"(?P=z))|(?P<b>b?)"(?P<t>(?:[^"\\]|\\.)*)\"""", re.S)


def rust_texte(quelle):
    """Zeichenketten aus Rust ohne Tests und Kommentare, {name} und {} werden zu {0}, {1} …"""
    quelle = re.split(r"\n#\[cfg\(test\)\]\s*\n?(?:pub )?mod \w+ \{", quelle)[0]
    aus = []
    for m in RUST.finditer(quelle):
        if m["t"] is None or m["b"]: continue
        t = re.sub(r"\\\n\s*", "", m["t"]).replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\")
        nr = iter(range(99))
        aus.append(re.sub(r"\{[^{}]*\}", lambda _: "{%d}" % next(nr), t))
    return aus


def deutsch(t):
    """Texte für Menschen, keine Schlüssel, Pfade oder CSS-Klassen."""
    if "InstanceForge" in t or not WORT.search(re.sub(r"\{\d\}", "", t)) or t in KEINE: return False
    if re.match(r"(SELECT|INSERT|UPDATE|DELETE|FROM|BEGIN|GET|CREATE|\$\(|exec|env -|stty|save-|whitelist |M\d|\]|\.tabs|attachment|INSTANCEFORGE_|<)", t) or re.fullmatch(r"[A-Z_!]+", t) or re.fullmatch(r"[a-z]+( [a-z]+)+", t) and set(t.split()) & CSS: return False
    if re.search(r"[<>;=]|^[/#.]|https?:|\w/\w+/|var\(|^\d|::", t) and " " not in t.strip(): return False
    return bool(re.match(r"[„{(]*[A-ZÄÖÜ]", t)) or " " in t.strip() or t in KLEIN


CSS = {"tag", "actions", "quiet", "wide", "muted", "button", "console", "meters", "panel"}
# Aus Teilen zusammengesetzt, deshalb nicht im Ganzen im Code zu finden
ZUSAMMEN = {"an", "aus", "{0} → {1}", "{0}: {1}", "ganze Zahl von {0} bis {1}", "ganze Zahl ab {0}", "ganze Zahl bis {0}", "Zahl (mit Punkt) von {0} bis {1}", "Zahl (mit Punkt) ab {0}", "Zahl (mit Punkt) bis {0}",
            "Build {0} (geladen am {1})", "Benutzer {0} angelegt ({1})", "Benutzer {0} geändert ({1})", "Das Zeichen „{0}“ geht im Startbefehl nicht", "Das Zeichen „{0}“ geht in dieser Datei nicht",
            "Datei hochgeladen: {0}", "Eigenen CurseForge-Schlüssel hinterlegt", "Eigenen CurseForge-Schlüssel entfernt", "Einstellungen geändert: {0}", "Passwort geändert", "Serverdateien hochgeladen: {0}",
            "{0} steht nicht auf der Liste", "{0} steht schon auf der Liste", "{0} wird noch gebraucht von: {1}"}
KLEIN = {"automatisch", "unbegrenzt"}
KEINE = {"Content-Type", "X-Panel", "X-Key", "Enter", "InstanceForge", "CPU", "RAM", "Fabric", "Forge", "NeoForge", "Paper", "Vanilla", "Minecraft", "NFD", "CurseForge", "Java", "Java 21", "Java 25", "Code", "Modpack", "Modpacks", "Mod", "Mods", "Plugin", "Plugins", "Port", "Admin", "BitteAendern", "{PORT}"}


def ui():
    aus = []
    for f in sorted(WEB.glob("*.js")):
        if f.name not in ("games.js", "i18n.js"): aus += js_texte(f.read_text())
    i18n = (WEB / "i18n.js").read_text()
    for name in ("MODES", "COLORS"): aus += re.findall(r":'([^']+)'", re.search(rf"const {name}=\{{(.*?)\}};", i18n)[1])
    aus += [t for t in re.findall(r">([^<>]+)<", (WEB / "index.html").read_text()) if t.strip()]
    aus += re.findall(r"n:'([^']*(?:Eigene|Anderes)[^']*)'", (WEB / "games.js").read_text())
    return sorted({t.strip() for t in aus if deutsch(t)})


def server():
    aus = []
    for f in sorted((WURZEL / "src").rglob("*.rs")):
        if "test" not in f.name and f.name != "main.rs": aus += rust_texte(f.read_text())
    return sorted({t.strip() for t in aus if deutsch(t)} - set(ui()))


def spiele():
    aus = set()
    def geh(x):
        if isinstance(x, list): [geh(y) for y in x]
        elif isinstance(x, dict):
            for k, v in x.items():
                if k in ("label", "hint", "group", "note") and isinstance(v, str): aus.add(v)
                elif k == "notes": aus.update([v] if isinstance(v, str) else v)
                elif k == "options" and isinstance(v, list): aus.update(o[1] for o in v if isinstance(o, list) and isinstance(o[1], str))
                else: geh(v)
    for f in sorted((WURZEL / "games").glob("*.json")): geh(json.loads(f.read_text()))
    return sorted(t for t in aus if WORT.search(t))


def lies(name):
    f = WEB / name
    return json.loads(f.read_text()) if f.exists() else {}


def falsch(d):
    p = lambda t: sorted(set(re.findall(r"\{t?(\d|PORT)\}", t)))
    return [k for k, v in d.items() if p(k) != p(v) or not v.strip()]


# Bezugspunkt ist Englisch: Was dort steht, brauchen alle Sprachen. Servertexte, die niemand sieht (Protokolldatei,
# Suchmuster), fehlen dort mit Absicht. Spieltexte, die gleich bleiben (Karten, Namen), stehen in gleich.txt.
def pruefen():
    code, en, spiel = set(ui()), lies("lang-en.json"), set(spiele())
    gleich = set((Path(__file__).parent / "gleich.txt").read_text().split("\n"))
    aus = {"Englisch, Oberfläche fehlt": code - set(en), "Englisch, nicht im Code": set(en) - code - set(server()) - ZUSAMMEN,
           "Spieltexte fehlen": spiel - set(lies("games-en.json")) - gleich - set(en)}
    for s in SPRACHEN:
        d = lies(f"lang-{s}.json")
        aus |= {f"{s} fehlt": set(en) - set(d), f"{s} zu viel": set(d) - set(en), f"{s} Platzhalter": falsch(d)}
    aus["Spieltexte Platzhalter"] = falsch(lies("games-en.json"))
    return {k: sorted(v) for k, v in aus.items() if v}


if __name__ == "__main__":
    schlecht = pruefen()
    for k, v in schlecht.items(): print(f"{k}: {len(v)}", v[:int(sys.argv[1]) if len(sys.argv) > 1 else 5])
    print("Sprachen vollständig" if not schlecht else "Es fehlt etwas")
    sys.exit(bool(schlecht))
