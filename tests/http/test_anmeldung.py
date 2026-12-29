"""Anmeldung und Benutzer"""
import os, re, subprocess, threading
from concurrent.futures import ThreadPoolExecutor
import basis
from basis import PanelTest
from panel import ADMIN_PASSWORT, WURZEL, Client, app_code

with open(os.path.join(WURZEL, "Cargo.toml")) as f: VERSION = re.search(r'^version = "(.+)"', f.read(), re.M)[1]


class Anmeldung(PanelTest):
    def neu(self): return Client(basis.panel)

    def test_startseite_ohne_anmeldung(self):
        r = self.gut(self.neu().get("/"))
        self.assertIn("text/html", r.header["Content-Type"])
        self.assertIn(b"InstanceForge", r.body)

    def test_ohne_anmeldung_gesperrt(self):
        c = self.neu()
        for p in ("/api/me", "/api/servers", "/api/users", "/api/stats", "/api/audit", "/api/servers/x/log", "/api/servers/x/files"):
            with self.subTest(p): self.fehler(c.get(p), 401, "Bitte anmelden")
        for p in ("/api/servers", "/api/users", "/api/access", "/api/servers/x/start", "/api/logout"):
            with self.subTest(p): self.fehler(c.post(p), 401, "Bitte anmelden")

    def test_falsche_anmeldung(self):
        # Gleiche Antwort für falsches Passwort und unbekannten Namen, sonst lassen sich Namen erraten
        versuche = [("admin", "falsch"), ("gibtsnicht", "falsch"), ("", ""), ("admin", "")]
        with ThreadPoolExecutor(4) as pool: res = list(pool.map(lambda v: (c := self.neu(), c.anmelden(*v)), versuche))
        for v, (c, r) in zip(versuche, res):
            with self.subTest(v):
                self.fehler(r, 401, "Name oder Passwort falsch")
                self.assertEqual(c.get("/api/me").status, 401)

    def test_anmelden_und_me(self):
        c = self.neu()
        self.gut(c.anmelden("admin", ADMIN_PASSWORT))
        self.assertEqual(self.gut(c.get("/api/me")).json, {"name": "admin", "role": "admin", "mode": "", "color": "", "lang": "", "version": VERSION})
        u = self.benutzer()
        self.assertEqual(self.gut(u.get("/api/me")).json, {"name": u.name, "role": "user", "mode": "", "color": "", "lang": "", "version": VERSION})

    def test_cookie_ist_geschuetzt(self):
        c = self.neu()
        self.gut(c.anmelden("admin", ADMIN_PASSWORT))
        self.assertIn("httponly", c.set_cookie.lower())
        self.assertIn("samesite=strict", c.set_cookie.lower())

    def test_cookie_allein_reicht_nicht(self):
        c = self.neu(); self.gut(c.anmelden("admin", ADMIN_PASSWORT)); schluessel = c.schluessel
        for falsch in ("", "x" * 43):
            c.schluessel = falsch
            for p in ("/api/me", "/api/users"): self.assertEqual(c.get(p).status, 401)
            self.assertEqual(c.post("/api/users", {"name": "boese", "password": "12345678", "role": "admin"}).status, 401)
        c.schluessel = schluessel; self.gut(c.get("/api/me"))

    def test_schreiben_nur_mit_x_panel(self):
        u = self.benutzer("admin")
        self.assertEqual(self.neu().anfrage("POST", "/api/login", {"name": u.name, "password": u.passwort}, x_panel=False, roh=True).status, 403)
        for p in ("/api/users", "/api/servers", "/api/logout", "/api/password"):
            with self.subTest(p): self.assertEqual(u.anfrage("POST", p, {}, x_panel=False).status, 403)
        self.assertEqual(u.anfrage("POST", "/api/logout", {}, {"X-Panel": "0"}, x_panel=False).status, 403)
        self.gut(u.get("/api/me"))

    def test_abmelden(self):
        u = self.benutzer()
        self.gut(u.post("/api/logout"))
        self.fehler(u.get("/api/me"), 401)

    def test_abmelden_beendet_die_sitzung(self):
        u = self.benutzer()
        alt = dict(u.cookies)
        self.gut(u.post("/api/logout"))
        u.cookies = alt
        self.assertEqual(u.get("/api/me").status, 401)

    def test_gefaelschtes_cookie(self):
        u = self.benutzer()
        name, wert = next(iter(u.cookies.items()))
        for falsch in ("", "x", wert[:-3] + ("abc" if wert[-3:] != "abc" else "xyz"), "a" * 64, "' OR 1=1 --"):
            with self.subTest(falsch[:20]):
                u.cookies = {name: falsch}
                self.assertEqual(u.get("/api/me").status, 401)

    def test_eigenes_passwort(self):
        a = self.benutzer("admin")
        zweite = self.neu(); self.gut(zweite.anmelden(a.name, a.passwort))
        self.fehler(a.post("/api/password", {"old": "falsch", "new": "ganz-neues-1"}), 400, "Altes Passwort falsch")
        self.fehler(a.post("/api/password", {"old": a.passwort, "new": "kurz"}), 400, "mindestens 8")
        self.gut(a.post("/api/password", {"old": a.passwort, "new": "ganz-neues-1"}))
        self.gut(a.get("/api/me"))
        self.assertEqual(zweite.get("/api/me").status, 401, "andere Sitzungen müssen enden")
        self.assertEqual(self.neu().anmelden(a.name, a.passwort).status, 401)
        self.gut(self.neu().anmelden(a.name, "ganz-neues-1"))

    def test_kaputte_anfragen(self):
        # Alle Fälle prüfen, dann gemeinsam melden
        c, falsch = self.neu(), {}
        for body in (b"kein json", b"[]", b"null", b'{"name":["admin"],"password":"x"}', b'{"name":"admin","password":5}'):
            s = c.anfrage("POST", "/api/login", body, {"Content-Type": "application/json"}).status
            if not 400 <= s < 500: falsch[body] = s
        self.assertEqual(falsch, {})


class Benutzer(PanelTest):
    def liste(self): return {x["name"]: x for x in self.gut(self.admin.get("/api/users")).json}

    def test_anlegen_und_loeschen(self):
        u = self.benutzer(anmelden=False)
        x = self.liste()[u.name]
        self.assertEqual((x["role"], x["servers"]), ("user", []))
        self.assertEqual(self.liste()["admin"]["role"], "admin")
        self.gut(self.admin.post("/api/users", {"name": u.name, "delete": True}))
        self.assertNotIn(u.name, self.liste())
        self.assertEqual(Client(basis.panel).anmelden(u.name, u.passwort).status, 401)

    def test_ungueltige_angaben(self):
        for name in ("", "a", "mit leer", "x" * 33, "a/b", "ä-umlaut", "zeile\n"):
            with self.subTest(name): self.fehler(self.admin.post("/api/users", {"name": name, "role": "user", "password": "lang-genug"}), 400, "Name: 2 bis 32")
        n = self.kennung()
        self.fehler(self.admin.post("/api/users", {"name": n, "role": "chef", "password": "lang-genug"}), 400, "Unbekannte Rolle")
        for pw in ("kurz", "", None): self.fehler(self.admin.post("/api/users", {"name": n, "role": "user", "password": pw}), 400, "mindestens 8")
        self.assertNotIn(n, self.liste())

    def test_eigenes_konto_geschuetzt(self):
        for x in ({"delete": True}, {"role": "user"}, {"role": "admin", "password": "neues-passwort"}):
            self.fehler(self.admin.post("/api/users", {"name": "admin"} | x), 400, "Das eigene Konto")
        self.gut(self.admin.get("/api/users"))

    def test_hauptkonto_vor_anderen_admins_geschuetzt(self):
        b = self.benutzer("admin")
        self.assertEqual([n for n, x in self.liste().items() if x["main"]], ["admin"])
        for x in ({"delete": True}, {"role": "user"}, {"role": "admin", "password": "neues-passwort"}):
            self.fehler(b.post("/api/users", {"name": "admin"} | x), 403, "Hauptkonto")
        self.assertEqual(self.liste()["admin"]["role"], "admin")

    def test_rolle_wirkt_sofort(self):
        u = self.benutzer()
        self.assertEqual(u.get("/api/users").status, 403)
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "admin"}))
        self.neu_anmelden(u)
        self.gut(u.get("/api/users"))
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "user"}))
        self.assertIn(u.get("/api/users").status, (401, 403))  # sofort, auch mit der alten Sitzung
        self.neu_anmelden(u)
        self.assertEqual(u.get("/api/users").status, 403)
        self.gut(Client(basis.panel).anmelden(u.name, u.passwort))  # Passwort blieb dabei gleich

    def test_neues_passwort_beendet_sitzung(self):
        u = self.benutzer()
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "user", "password": "anderes-passwort"}))
        self.assertEqual(u.get("/api/me").status, 401)
        self.gut(Client(basis.panel).anmelden(u.name, "anderes-passwort"))

    def test_loeschen_beendet_sitzung(self):
        u = self.benutzer()
        self.gut(self.admin.post("/api/users", {"name": u.name, "delete": True}))
        self.assertEqual(u.get("/api/me").status, 401)
        # Gleicher Name, neues Konto: die alte Sitzung darf nicht wieder aufleben
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "user", "password": u.passwort}))
        self.assertEqual(u.get("/api/me").status, 401)

    def test_kein_klartext_passwort_in_der_liste(self):
        u = self.benutzer(anmelden=False)
        self.assertNotIn(u.passwort, self.admin.get("/api/users").body.decode())

    def test_kein_klartext_passwort_auf_der_platte(self):
        u = self.benutzer(anmelden=False)
        self.assertEqual(self.auf_platte(u.passwort), [])

    def test_gleichzeitig_anlegen(self):
        namen = [self.kennung("p") for _ in range(8)]
        self.addCleanup(lambda: [self.admin.post("/api/users", {"name": n, "delete": True}) for n in namen])
        self.admin
        with ThreadPoolExecutor(8) as pool: codes = list(pool.map(lambda n: self.admin.post("/api/users", {"name": n, "role": "user", "password": "lang-genug"}).status, namen))
        self.assertEqual((codes, sorted(set(namen) - set(self.liste()))), ([200] * 8, []))

    def test_auslastung_des_rechners(self):
        for c in (self.admin,):
            j = self.gut(c.get("/api/stats")).json
            self.assertTrue(0 <= j["cpu"] <= 100 and j["cores"] >= 1, j)
            for k in ("ram", "disk"): self.assertTrue(0 < j[k][0] <= j[k][1], j)

    def test_spielbilder(self):
        u = self.benutzer()
        self.fehler(Client(basis.panel).get("/img/probe"), 401)
        self.fehler(u.get("/img/gibtsnicht"), 404)
        for p in ("/img/..%2fprobe", "/img/..%2f..%2findex", "/img/%2e%2e"): self.assertIn(u.get(p, roh=True).status, (400, 403, 404), p)
        self.assertIn(b"PNG", self.gut(u.get("/img/probe")).body)


class ZweiFaktor(PanelTest):
    def einschalten(self, c):
        """Mit dem Code des vorigen Zeitschritts, dann bleiben die nächsten beiden für die Tests."""
        s = self.gut(c.post("/api/twofactor", {"do": "begin", "password": c.passwort}))["secret"]
        return s, self.gut(c.post("/api/twofactor", {"do": "confirm", "code": app_code(s, -1)}))["codes"]

    def test_anmelden_mit_code(self):
        u = self.benutzer()
        zweite = Client(basis.panel); self.gut(zweite.anmelden(u.name, u.passwort))
        s, codes = self.einschalten(u)
        self.assertEqual((u.get("/api/me").status, zweite.get("/api/me").status), (200, 401))
        c = Client(basis.panel)
        self.assertEqual(self.gut(c.anmelden(u.name, u.passwort)).json, {"code": True})
        self.assertEqual((c.cookies, c.get("/api/me").status), ({}, 401), "ohne Code keine Sitzung")
        self.fehler(c.anmelden(u.name, u.passwort, app_code(s, 9)), 401, "Der Code ist falsch oder abgelaufen")
        code = app_code(s)
        self.gut(c.anmelden(u.name, u.passwort, code[:3] + " " + code[3:])); self.gut(c.get("/api/me"))
        self.fehler(Client(basis.panel).anmelden(u.name, u.passwort, code), 401, "schon benutzt")
        self.gut(c.anmelden(u.name, u.passwort, codes[3])); self.gut(c.get("/api/me"))
        self.assertEqual(self.gut(c.get("/api/twofactor")).json, {"on": True, "left": 9})
        self.assertEqual([x["twofactor"] for x in self.admin.get("/api/users").json if x["name"] in ("admin", u.name)], [False, True])
        for x in (s, codes[0], codes[0].replace("-", "")): self.assertEqual(self.auf_platte(x), [], "steht lesbar auf der Platte")
        self.gut(c.post("/api/twofactor", {"do": "off", "password": u.passwort, "code": codes[0]}))
        self.gut(c.anmelden(u.name, u.passwort)); self.gut(c.get("/api/me"))

    def test_gleichzeitig_geraten(self):
        u = self.benutzer(); s, _ = self.einschalten(u)
        falsch = next(x for x in ("000000", "111111", "222222", "333333") if x not in [app_code(s, i) for i in range(-2, 4)])
        with ThreadPoolExecutor(5) as pool: codes = list(pool.map(lambda _: Client(basis.panel).anmelden(u.name, u.passwort, falsch).status, range(15)))
        self.assertEqual((codes.count(401), codes.count(429)), (5, 10))
        self.fehler(Client(basis.panel).anmelden(u.name, u.passwort, app_code(s)), 429, "Zu viele falsche Codes. Bitte in 15 Minuten")

    def test_admin_schaltet_aus(self):
        u = self.benutzer(); self.einschalten(u)
        self.fehler(u.post("/api/users/twofactor", {"name": "admin"}), 403)
        self.fehler(self.benutzer("admin").post("/api/users/twofactor", {"name": "admin"}), 403, "Hauptkonto")
        self.gut(self.admin.post("/api/users/twofactor", {"name": u.name}))
        self.gut(Client(basis.panel).anmelden(u.name, u.passwort)); self.assertEqual(u.get("/api/me").status, 401)


class Rettung(PanelTest):
    """Der Befehl am Rechner, während das Panel läuft"""
    def befehl(self, *a, sprache="de_DE.UTF-8", daten=None):
        return subprocess.run([basis.panel.opt["programm"], *a], env={"INSTANCEFORGE_DATA": daten or basis.panel.daten, "LANG": sprache}, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=60)

    def rechte(self): return {n: (os.stat(f"{basis.panel.daten}/{n}").st_mode, os.stat(f"{basis.panel.daten}/{n}").st_uid) for n in ("", "panel.db", "panel.db-wal", "panel.db-shm")}

    def test_neues_passwort(self):
        u = self.benutzer(); vorher = self.rechte()
        s = self.gut(u.post("/api/twofactor", {"do": "begin", "password": u.passwort}))["secret"]
        self.gut(u.post("/api/twofactor", {"do": "confirm", "code": app_code(s, -1)}))
        # Das Panel schreibt dabei die ganze Zeit
        halt, antworten = threading.Event(), []
        def schreiben():
            while not halt.is_set(): antworten.append(self.admin.post("/api/me", {"mode": "", "color": "", "lang": ""}).status)
        t = threading.Thread(target=schreiben); t.start()
        try: laeufe = [self.befehl("reset-password", u.name) for _ in range(3)]
        finally: halt.set(); t.join()
        self.assertEqual([(r.returncode, r.stderr) for r in laeufe], [(0, "")] * 3)
        self.assertEqual(set(antworten), {200})
        self.assertEqual(self.rechte(), vorher)
        self.assertEqual(u.get("/api/me").status, 401)
        neu = [re.search(r"Passwort:  (\w{16})\n", r.stdout)[1] for r in laeufe]
        self.assertIn("--remove-2fa", laeufe[-1].stdout)
        self.fehler(Client(basis.panel).anmelden(u.name, neu[0]), 401)
        self.assertEqual(self.gut(Client(basis.panel).anmelden(u.name, neu[2])).json, {"code": True})
        r = self.befehl("reset-password", "--remove-2fa", u.name, sprache="en_US.UTF-8")
        neu.append(re.search(r"Password:  (\w{16})\n", r.stdout)[1])
        self.gut(Client(basis.panel).anmelden(u.name, neu[3]))
        for x in neu: self.assertEqual(self.auf_platte(x), []); self.assertNotIn(x, basis.panel.logtext())
        zeilen = [x["what"] for x in self.admin.get("/api/audit").json["rows"] if u.name in x["what"] and x["user"] == "(Panel)"]
        self.assertEqual(zeilen, [f"Passwort von {u.name} am Rechner zurückgesetzt und Zwei-Faktor-Anmeldung ausgeschaltet"] + [f"Passwort von {u.name} am Rechner zurückgesetzt"] * 3)

    def test_hilfe_und_falsche_namen(self):
        r = self.befehl("reset-password", "gibtsnicht")
        self.assertEqual(r.returncode, 1); self.assertIn("admin (Hauptkonto)", r.stderr)
        for a, code in ((["--help"], 0), (["reset-password", "-h"], 0), (["quatsch"], 2), (["reset-password", "a", "b"], 2)):
            r = self.befehl(*a, sprache="C"); self.assertEqual(r.returncode, code, a); self.assertIn("Usage: sudo instanceforge", r.stdout + r.stderr)
        leer = basis.panel.opt["ordner"] + "/leer"; os.mkdir(leer)
        self.assertEqual((self.befehl("reset-password", daten=leer).returncode, os.listdir(leer)), (1, []))
