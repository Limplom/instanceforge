"""Grundlage aller Tests: Benutzer und Server anlegen, warten, aufräumen."""
import fcntl, glob, os, time, unittest, urllib.parse, uuid
from panel import ADMIN_PASSWORT, Client, FehltNoch

# Was zugewiesene Benutzer meistens dürfen
BEDIENEN = ("start", "stop", "restart", "console")
HIER = os.path.dirname(os.path.abspath(__file__))
panel = quelle = None  # setzt run.py vor dem Laden der Tests
UEBERGANG = {"installing", "updating", "starting", "stopping", "restarting", "backup", "restoring"}


class Server:
    def __init__(self, test, name, typ):
        self.test, self.name, self.typ, self.pfad = test, name, typ, "/api/servers/" + name
        self.ordner = f"{panel.daten}/servers/{name}"
        self.platz = None

    def get(self, pfad="", wer=None, **k): return (wer or self.test.admin).get(self.pfad + pfad, **k)
    def post(self, pfad, body=None, wer=None, **k): return (wer or self.test.admin).post(self.pfad + pfad, body, **k)
    def info(self): return self.test.gut(self.get("/log")).json
    def zustand(self): return self.info()["state"]
    def log(self): return self.info()["log"]
    def eintrag(self, wer=None): return next(x for x in (wer or self.test.admin).get("/api/servers").json if x["name"] == self.name)

    def warte(self, *ziel, sek=20):
        """Bis zu einem der Zustände warten. Rückgabe: alle Zustände, die unterwegs zu sehen waren."""
        folge, ende = [], time.monotonic() + sek
        while time.monotonic() < ende:
            j = self.info()
            if not folge or folge[-1] != j["state"]: folge.append(j["state"])
            if j["state"] in ziel and not j["backup"]:
                if j["state"] == "stopped": self.platz_frei()
                return folge
            time.sleep(.03)
        self.test.fail(f"{self.name}: kein Zustand {ziel} nach {sek} s, gesehen: {folge}\n{self.log()[-1500:]}")

    def warte_log(self, text, sek=8):
        self.test.bis(lambda: text in self.log(), f"{text!r} steht nicht in der Konsole", sek, lambda: self.log()[-800:])

    def platz_nehmen(self):
        """Nur wenige Java-Server gleichzeitig, über alle Themen hinweg."""
        while not self.platz:
            for f in glob.glob(panel.opt["plaetze"] + "/*"):
                h = open(f)
                try: fcntl.flock(h, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except OSError: h.close(); continue
                self.platz = h
                return
            time.sleep(.02)

    def platz_frei(self):
        if self.platz: self.platz.close()
        self.platz = None

    def start(self, wer=None, warten=True):
        if self.typ != "steam": self.platz_nehmen()
        self.test.gut(self.post("/start", wer=wer))
        return self.warte("running") if warten else None

    def stop(self):
        self.test.gut(self.post("/stop"))
        return self.warte("stopped")

    def befehl(self, text): return self.test.gut(self.post("/cmd", {"cmd": text}))
    def config(self): return {x["key"]: x for x in self.test.gut(self.get("/config")).json}

    def liste(self, pfad=""): return self.test.gut(self.get("/files?path=" + urllib.parse.quote(pfad)))["dir"]
    def lies(self, pfad): return self.test.gut(self.get("/files?path=" + urllib.parse.quote(pfad)))["text"]
    def schreib(self, pfad, text): return self.test.gut(self.post("/save", {"path": pfad, "text": text}))

    def backup(self, auftrag, sek=30):
        """Backup-Auftrag geben und das Ergebnis abwarten."""
        self.test.gut(self.post("/backups", auftrag))
        self.test.bis(lambda: not self.get("/backups")["busy"], "Backup wird nicht fertig", sek, lambda: self.log()[-1500:])
        return self.get("/backups")["last"]

    def loeschen(self):
        try:
            if self.get("/log").status == 404: return
            ende = time.monotonic() + 25
            while (z := self.zustand()) != "stopped" and time.monotonic() < ende:
                if z not in ("installing", "updating", "backup", "restoring"): self.post("/kill")
                time.sleep(.05)
            r = self.post("/delete")
            self.test.assertEqual(r.status, 200, f"{self.name} lässt sich nicht löschen: {r}")
        finally: self.platz_frei()


class PanelTest(unittest.TestCase):
    maxDiff = 2000
    _admin = None

    @property
    def admin(self):
        if not PanelTest._admin:
            c = Client(panel)
            r = c.anmelden("admin", ADMIN_PASSWORT)
            if r.status != 200: self.fail(f"Anmeldung als admin: {r}")
            PanelTest._admin = c
        return PanelTest._admin

    # ---------- Prüfen ----------
    def neu_anmelden(self, c):
        """Rust beendet bei einem Rollenwechsel die Sitzungen des Kontos."""
        self.gut(c.anmelden(c.name, c.passwort))

    def gut(self, r):
        if r.status != 200: self.fail(f"Erwartet 200, bekam {r}")
        return r

    def fehler(self, r, status, text=""):
        """Fehler mit passendem Statuscode und lesbarem Text im Feld error."""
        self.assertEqual(r.status, status, r)
        self.assertTrue(r.fehler, f"Kein Text im Feld error: {r}")
        self.assertIn(text, r.fehler)
        return r

    def bis(self, frage, sonst, sek=8, mehr=lambda: ""):
        ende = time.monotonic() + sek
        while time.monotonic() < ende:
            if frage(): return
            time.sleep(.04)
        self.fail(f"{sonst} {mehr()}")

    def auf_platte(self, text, ausser=("steamcmd",)):
        """Dateien im Datenordner des Panels, die diesen Text enthalten."""
        funde = []
        for ort, ordner, namen in os.walk(panel.daten):
            if ort == panel.daten: ordner[:] = [x for x in ordner if x not in ausser]
            for n in namen:
                try:
                    with open(f"{ort}/{n}", "rb") as f:
                        if text.encode() in f.read(): funde.append(os.path.relpath(f"{ort}/{n}", panel.daten))
                except OSError: pass
        return funde

    # ---------- Anlegen ----------
    def kennung(self, vorn="t"): return f"{vorn}-{uuid.uuid4().hex[:8]}"

    def benutzer(self, rolle="user", server=(), name=None, anmelden=True):
        name = name or self.kennung("u")
        c = Client(panel)
        self.gut(self.admin.post("/api/users", {"name": name, "role": rolle, "password": "geheim-" + name}))
        self.addCleanup(lambda: self.gut(self.admin.post("/api/users", {"name": name, "delete": True})))
        if server: self.zuweisen(name, *server)
        if anmelden: self.gut(c.anmelden(name, "geheim-" + name))
        c.name, c.passwort = name, "geheim-" + name
        return c

    def zuweisen(self, name, *server, rechte=BEDIENEN):
        """Genau diese Server zuweisen, alle anderen entziehen."""
        neu = {x if isinstance(x, str) else x.name for x in server}
        alt = next(x["servers"] for x in self.admin.get("/api/users").json if x["name"] == name)
        for s in set(alt) - neu: self.gut(self.admin.post(f"/api/servers/{s}/users", {"name": name, "remove": True}))
        for s in neu: self.gut(self.admin.post(f"/api/servers/{s}/users", {"name": name, "rights": list(rechte)}))

    def server(self, typ="paper", wer=None, warten=True, **felder):
        name = felder.pop("name", None) or self.kennung("s")
        s = Server(self, name, typ)
        daten = {"name": name, "type": typ, "game": typ, "port": str(panel.spielport()), "ram": "1", "cores": "1"}
        if typ == "steam": daten |= {"appid": "1", "cmd": "sleep 60"}
        else: daten |= {"version": "1.21.11", "eula": True}
        self.gut((wer or self.admin).post("/api/servers", daten | felder))
        self.addCleanup(s.loeschen)
        if warten:
            s.warte("stopped", sek=30)
        return s

    def stelle_jar(self, s, version="1.21.11"):
        from quelle import server_jar
        self.gut(self.admin.hochladen(s.pfad + "/import", "server.jar", server_jar(version)))
