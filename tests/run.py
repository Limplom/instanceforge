#!/usr/bin/env python3
"""Prüft ein InstanceForge von außen über HTTP.

    tests/run.py [--programm target/debug/instanceforge]

Weitere Schalter: siehe --help. Jedes Thema (tests/http/test_*.py) läuft gleichzeitig mit den anderen in einem eigenen
Prozess mit eigenem Panel, eigenem Datenordner und eigenen nachgebauten Gegenstellen. Rückgabewert 0: keine echten Fehler.
"""
import argparse, glob, json, os, random, shutil, signal, subprocess, sys, tempfile, time, unittest

HIER = os.path.dirname(os.path.abspath(__file__))
WURZEL = os.path.dirname(HIER)
if sys.path[0] == HIER: del sys.path[0]  # tests/http soll nicht mit dem Standardmodul http verwechselt werden
sys.path.insert(0, HIER + "/http")
import basis, panel, quelle

ARTEN = {"ok": "ok", "fehler": "FEHLER", "fehlt": "fehlt noch", "aus": "übersprungen"}


class Ergebnis(unittest.TestResult):
    """Je Test eine Zeile. Der schlechteste Teil eines Tests zählt."""
    def __init__(self): super().__init__(); self.zeilen = []
    def startTest(self, t): super().startTest(t); self.jetzt = {"test": t.id(), "art": "ok", "text": ""}; self.t0 = time.time()
    def stopTest(self, t): self.zeilen.append(self.jetzt | {"dauer": time.time() - self.t0}); super().stopTest(t)
    def merke(self, test, art, text):
        # Aus setUpClass: Es betrifft die ganze Klasse, und noch läuft kein Test
        if not isinstance(test, unittest.TestCase): self.zeilen.append({"test": str(test), "art": art, "text": text, "dauer": 0}); return
        if art == "fehler" and self.jetzt["art"] == "fehler": self.jetzt["text"] += "\n" + text
        elif art == "fehler" or self.jetzt["art"] == "ok": self.jetzt |= {"art": art, "text": text}
    def schlecht(self, t, e):
        # Fehlte unterwegs schon ein Endpunkt, ist ein späterer Fehler nur die Folge davon
        if not isinstance(t, unittest.TestCase) or self.jetzt["art"] != "fehlt": self.merke(t, "fehler", self._exc_info_to_string(e, t))
    def addError(self, t, e): super().addError(t, e); self.schlecht(t, e)
    def addFailure(self, t, e): super().addFailure(t, e); self.schlecht(t, e)
    def addSubTest(self, t, sub, e):
        super().addSubTest(t, sub, e)
        if e: self.merke(t, "fehler", sub._subDescription() + "\n" + self._exc_info_to_string(e, t))


def ausfuehren(test, ergebnis):
    """unittest gibt beim Überspringen nur den Text weiter; hier zählt aber, warum übersprungen wurde."""
    def addSkip(t, grund):
        art, _, text = grund.partition("|") if grund.split("|")[0] in ARTEN else ("aus", "", grund)
        ergebnis.merke(t, art, text)
    ergebnis.addSkip = addSkip
    test.run(ergebnis)


def arbeiter(opt):
    """Ein Thema prüfen und das Ergebnis als JSON ablegen."""
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    ergebnis, fehler, p = Ergebnis(), "", None
    # Der Grund wird zum Text der Ausnahme, damit ihn unittest unverändert weiterreicht
    panel.FehltNoch.__str__ = lambda self: "fehlt|" + str(self.args[0])
    os.makedirs(opt["ordner"])
    try:
        if not opt["echt"]: basis.quelle = quelle.Quelle(opt["zert"])
        lader = unittest.defaultTestLoader
        if opt["nur"]: lader.testNamePatterns = [f"*{x}*" for x in opt["nur"]]
        tests = lader.loadTestsFromName("test_" + opt["name"])
        if lader.errors: raise RuntimeError("\n".join(lader.errors))
        if tests.countTestCases():
            basis.panel = p = panel.Panel(opt, basis.quelle)
            ausfuehren(tests, ergebnis)
            if not p.laeuft(): fehler = "Das Panel ist während der Tests abgestürzt"
    except Exception as e: fehler = f"{type(e).__name__}: {e}"
    finally:
        with open(opt["ordner"] + ".json", "w") as f: json.dump({"zeilen": ergebnis.zeilen, "fehler": fehler}, f)
        if p: p.beenden()


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--thema", action="append", default=[], help="nur dieses Thema, mehrfach möglich: " + ", ".join(themen()))
    a.add_argument("--nur", action="append", default=[], metavar="TEXT", help="nur Tests, deren Name TEXT enthält")
    a.add_argument("--echt", action="store_true", help="statt der schnellen Tests echte Minecraft-Server laden und starten (Internet, mehrere Minuten)")
    a.add_argument("--programm", default=WURZEL + "/target/debug/instanceforge", help="Programm, das geprüft wird")
    a.add_argument("--ports", default="28200-28299", help="Bereich für Panels und Spielserver")
    a.add_argument("--java", type=int, default=2, help="höchstens so viele Java-Server gleichzeitig")
    a.add_argument("--behalten", action="store_true", help="temporären Ordner nicht löschen")
    a.add_argument("--arbeiter", help=argparse.SUPPRESS)
    o = a.parse_args()
    if o.arbeiter: return arbeiter(json.loads(o.arbeiter))
    if not os.path.exists(o.programm): sys.exit(f"{o.programm} fehlt, bitte zuerst cargo build")
    liste = ["echt"] if o.echt else o.thema or [t for t in themen() if t != "echt"]
    if set(liste) - set(themen()): a.error("Unbekanntes Thema: " + ", ".join(set(liste) - set(themen())))
    tmp = os.path.realpath(tempfile.mkdtemp(prefix="instanceforge-tests-"))
    laufend, start = {}, time.time()
    steam_image = f"gptests-steam-{os.getpid()}:latest"
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    try:
        zert, plaetze = tmp + "/zert", tmp + "/plaetze"
        os.mkdir(zert); os.mkdir(plaetze)
        quelle.zertifikate(zert)
        r = subprocess.run(["docker", "build", "-q", "-t", steam_image, "-f", WURZEL + "/src/steam/test-image/Dockerfile", HIER + "/http/nachbau"], capture_output=True, text=True) if shutil.which("docker") else None
        if not r or r.returncode: print("Image mit nachgebautem SteamCMD nicht gebaut, Tests mit Steam-Servern schlagen fehl:", r.stderr.strip() if r else "docker fehlt")
        for i in range(o.java): open(f"{plaetze}/{i}", "w").close()
        # Jedes Thema bekommt eigene Ports: das erste Fünftel des Bereichs für die Panels, der Rest für die Spielserver
        von, bis = map(int, o.ports.split("-"))
        ports, grenze = list(range(von, bis + 1)), (bis - von + 1) // 5
        panelports, spielports = random.sample(ports[:grenze], grenze), ports[grenze:]
        if grenze < len(liste): sys.exit(f"--ports: mindestens {5 * len(liste)} Ports nötig")
        for i, t in enumerate(liste):
            opt = {"name": t, "ordner": f"{tmp}/{t}", "zert": zert, "plaetze": plaetze, "panelports": panelports[i::len(liste)], "spielports": spielports[i::len(liste)],
                   "programm": os.path.abspath(o.programm), "echt": o.echt, "nur": o.nur, "steam_image": steam_image}
            laufend[t] = subprocess.Popen([sys.executable, os.path.abspath(__file__), "--arbeiter", json.dumps(opt)], start_new_session=True)
        alles = {}
        for t, p in laufend.items():
            p.wait()
            try:
                with open(f"{tmp}/{t}.json") as f: alles[t] = json.load(f)
            except (OSError, ValueError): alles[t] = {"zeilen": [], "fehler": f"Prüfprozess abgebrochen (Code {p.returncode})"}
        return uebersicht(alles, time.time() - start)
    finally:
        for p in laufend.values():
            if p.poll() is None: p.terminate()
        for p in laufend.values():
            try: p.wait(40)
            except subprocess.TimeoutExpired: p.kill()
        if shutil.which("docker"): subprocess.run(["docker", "image", "rm", steam_image], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if o.behalten: print("Aufgehoben:", tmp)
        else: shutil.rmtree(tmp, ignore_errors=True)


def themen(): return sorted(os.path.basename(x)[5:-3] for x in glob.glob(HIER + "/http/test_*.py"))


def uebersicht(alles, dauer):
    zahl = lambda z, art: sum(x["art"] == art for x in z)
    alle = [x | {"thema": t} for t, j in alles.items() for x in j["zeilen"]]
    for x in alle:
        if x["art"] == "fehler": print(f"\n=== FEHLER {x['test']}\n{x['text'].rstrip()}")
    for t, j in alles.items():
        if j["fehler"]: print(f"\n=== FEHLER im Thema {t}\n{j['fehler']}")
    print(f"\n{'Thema':<15}" + "".join(f"{ARTEN[a]:>18}" for a in ARTEN) + f"{'Sekunden':>10}")
    for t, j in alles.items(): print(f"{t:<15}" + "".join(f"{zahl(j['zeilen'], a) or '–':>18}" for a in ARTEN) + f"{sum(x['dauer'] for x in j['zeilen']):>10.1f}" + ("  abgebrochen" if j["fehler"] else ""))
    print(f"{'zusammen':<15}" + "".join(f"{zahl(alle, a) or '–':>18}" for a in ARTEN) + f"{dauer:>10.1f}")
    if zahl(alle, "aus"): print("\nÜbersprungen:"); [print(f"  {x['test'].removeprefix('test_')}: {x['text']}") for x in alle if x["art"] == "aus"]
    if zahl(alle, "fehlt"):
        print("\nFehlt noch (Endpunkt nicht vorhanden, Zahl der Tests, die darauf warten):")
        wege = {}
        for x in alle:
            if x["art"] == "fehlt": wege[x["text"]] = wege.get(x["text"], 0) + 1
        for w, n in sorted(wege.items(), key=lambda x: -x[1]): print(f"  {n:4} {w}")
    schlecht = zahl(alle, "fehler") + sum(bool(j["fehler"]) for j in alles.values())
    print(f"\n{'ALLES GRÜN' if not schlecht and not zahl(alle, 'fehlt') else str(schlecht) + ' Fehler, ' + str(zahl(alle, 'fehlt')) + ' Tests warten auf fehlende Endpunkte'}")
    return 1 if schlecht else 0


if __name__ == "__main__": sys.exit(main())
