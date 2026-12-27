"""Steam-Konto und Steam-Server (mit nachgebautem SteamCMD)"""
import hashlib, os
import basis
from basis import PanelTest


class Hilfen(PanelTest):
    def schritt(self, c, *ziel):
        self.bis(lambda: c.get("/api/steam")["step"] in ziel, f"Steam-Anmeldung kommt nicht zu {ziel}", 12, lambda: c.get("/api/steam"))
        return c.get("/api/steam").json

    def anmelden(self, c, konto="konto", pw="pw-1234"):
        self.gut(c.post("/api/steam", {"user": konto, "password": pw}))

    def mit_konto(self, konto="konto"):
        c = self.benutzer("admin"); self.anmelden(c, konto)
        self.assertEqual(self.schritt(c, "ok", "error")["step"], "ok")
        # Vor dem Löschen des Profils muss sein Konto frei sein
        self.addCleanup(lambda: self.bis(lambda: self.admin.post("/api/users", {"name": c.name, "delete": True}).status == 200, "Profil bleibt belegt"))
        return c


class Konto(Hilfen):
    def test_anmelden_und_abmelden(self):
        c = self.benutzer("admin")
        self.assertEqual((c.get("/api/steam")["user"], c.get("/api/steam")["log"]), (None, ""))
        name = "konto" + self.kennung()[-6:]
        self.anmelden(c, name); j = self.schritt(c, "ok", "error")
        self.assertEqual((j["step"], j["user"]), ("ok", name))
        self.fehler(c.post("/api/steam", {"user": "app", "password": "x"}), 409, "schon mit einem Steam-Konto")
        self.assertTrue(self.auf_platte(f"TOKEN-{name}-"))
        self.gut(c.post("/api/steam/logout"))
        self.assertIsNone(c.get("/api/steam")["user"])
        self.assertEqual(self.auf_platte(f"TOKEN-{name}-"), [], "gespeicherte Anmeldung muss weg sein")
        self.gut(c.post("/api/steam/logout"))  # zweimal schadet nicht

    def test_passwoerter_mit_sonderzeichen(self):
        c = self.benutzer("admin")
        for pw in ('a"b', '""q""', "'; rm -rf / #", "c\\d\\", "$HOME `id` $(id) %s", "ä€ß漢 🔑", " vorn hinten ", "+quit", "x" * 256, "!@#^&*()[]{}<>|~?=,.:-_"):
            with self.subTest(pw[:24]):
                self.anmelden(c, "falsch", pw); j = self.schritt(c, "error")
                self.assertIn(hashlib.sha256(pw.encode()).hexdigest(), j["log"], "kommt nicht unverändert an")
                self.assertNotIn(pw, str(j)); self.assertEqual(self.auf_platte(pw), [])
                if pw != "+quit": self.assertNotIn("BEFEHLSZEILE", j["log"])

    def test_fehlermeldungen(self):
        c = self.benutzer("admin")
        for konto, text in (("falsch", "Accountname oder Passwort ist falsch"), ("limit", "Zu viele Versuche")):
            self.anmelden(c, konto); j = self.schritt(c, "error"); self.assertIn(text, j["error"]); self.assertIsNone(j["user"])

    def test_ungueltige_angaben(self):
        c = self.benutzer("admin")
        for u, p in (("a@b.de", "x"), ("", "x"), ("a b", "x"), ("+quit", "x"), ("gut", ""), ("gut", "a\nb"), ("gut", "a\x00"), ("gut", "x" * 257)):
            with self.subTest((u, p[:5])): self.fehler(c.post("/api/steam", {"user": u, "password": p}), 400)
        self.assertEqual((c.get("/api/steam")["step"], c.get("/api/steam")["log"]), (None, ""))

    def test_code_aus_app_und_mail(self):
        for konto, quelle in (("app", "app"), ("mail", "mail")):
            with self.subTest(konto):
                c = self.benutzer("admin")
                self.anmelden(c, konto)
                self.fehler(c.post("/api/steam/code", {"code": "AB2CD"}), 409, "wartet gerade nicht")
                j = self.schritt(c, "code"); self.assertEqual((j["source"], j["again"]), (quelle, False))
                self.fehler(c.post("/api/steam", {"user": konto, "password": "x"}), 409, "läuft schon")
                for code in ("", "a b c", "zu-lang-12", "a\nb"): self.fehler(c.post("/api/steam/code", {"code": code}), 400)
                self.gut(c.post("/api/steam/code", {"code": "XXXXX"}))
                self.bis(lambda: c.get("/api/steam")["again"], "falscher Code wird nicht noch einmal abgefragt")
                self.schritt(c, "code"); self.gut(c.post("/api/steam/code", {"code": "ab2cd"}))
                j = self.schritt(c, "ok", "error"); self.assertEqual((j["step"], j["user"]), ("ok", konto))

    def test_bestaetigung_am_handy(self):
        c = self.benutzer("admin"); self.anmelden(c, "handy")
        self.schritt(c, "confirm"); self.assertEqual(self.schritt(c, "ok", "error")["step"], "ok")

    def test_qr_code(self):
        c = self.benutzer("admin")
        self.gut(c.post("/api/steam", {"qr": True})); j = self.schritt(c, "qr")
        self.assertEqual((j["qr"], j["user"]), (["10", "01"], None))
        self.assertNotIn("█", j["log"])
        self.fehler(c.post("/api/steam", {"qr": True}), 409, "läuft schon")
        self.assertEqual(self.benutzer("admin").get("/api/steam")["qr"], [], "den Code sieht nur das eigene Profil")
        self.bis(lambda: c.get("/api/steam")["qr"] == ["01", "10"], "neuer Code kommt nicht an")
        j = self.schritt(c, "ok", "error"); self.assertEqual((j["step"], j["user"], j["by_qr"], j["qr"]), ("ok", "qrkonto", True, []))
        s = self.server("steam", wer=c, account=True, beta="test"); log = s.log()
        self.assertIn("Installation fertig", log); self.assertIn("-os linux -branch test -validate", log)
        self.assertRegex(s.info()["ver"], r"^Geladen am \d\d\.\d\d\.\d{4} · Zweig test$")
        self.assertNotIn("Pre-allocating", log)
        # Buchführung aus dem Serverordner zählt nicht, die eigene schon
        os.makedirs(s.ordner + "/.DepotDownloader"); open(s.ordner + "/.DepotDownloader/falle", "w").close()
        self.gut(s.post("/install", wer=c)); s.warte("stopped")
        self.assertIn("Buchführung vorhanden", s.log()); self.assertNotIn("FALLE", s.log())
        self.assertFalse(os.path.exists(s.ordner + "/.DepotDownloader"))
        self.assertIn("besitzt dieses Spiel nicht", self.server("steam", wer=c, account=True, appid="666").log())
        self.gut(c.post("/api/steam/logout")); self.assertEqual((c.get("/api/steam")["user"], self.auf_platte("TOKEN-qrkonto-")), (None, []))

    def test_qr_code_abbrechen(self):
        c = self.benutzer("admin"); self.gut(c.post("/api/steam", {"qr": True})); self.schritt(c, "qr")
        self.gut(c.post("/api/steam/cancel"))
        j = self.schritt(c, "error"); self.assertEqual((j["error"], j["user"], j["qr"]), ("Anmeldung abgebrochen.", None, []))

    def test_abbrechen(self):
        c = self.benutzer("admin"); self.anmelden(c, "mail"); self.schritt(c, "code")
        self.gut(c.post("/api/steam/cancel"))
        j = self.schritt(c, "error"); self.assertEqual((j["error"], j["user"]), ("Anmeldung abgebrochen.", None))

    def test_profile_getrennt(self):
        a, b = self.mit_konto("ersteskonto"), self.benutzer("admin")
        self.assertEqual((b.get("/api/steam")["user"], b.get("/api/steam")["log"]), (None, ""))
        self.anmelden(b, "zweiteskonto"); self.schritt(b, "ok")
        heime = {p.split("/Steam/")[0] for n in ("ersteskonto", "zweiteskonto") for p in self.auf_platte(f"TOKEN-{n}-")}
        self.assertEqual(len(heime), 2, "jedes Profil braucht seinen eigenen Ordner")
        self.gut(b.post("/api/steam/logout"))
        self.assertEqual((a.get("/api/steam")["user"], b.get("/api/steam")["user"]), ("ersteskonto", None))

    def test_fremdes_neues_passwort_loescht_konto(self):
        a = self.mit_konto()
        self.gut(self.admin.post("/api/users", {"name": a.name, "role": "admin", "password": "uebernommen-1"}))
        self.gut(a.anmelden(a.name, "uebernommen-1"))
        self.assertIsNone(a.get("/api/steam")["user"])


class Steamserver(Hilfen):
    def test_ungueltige_angaben(self):
        for f in ({"appid": ""}, {"appid": "x"}, {"appid": "1; rm"}, {"cmd": " "}, {"beta": "a b"}, {"mod": "+quit"}):
            with self.subTest(f): self.fehler(self.admin.post("/api/servers", {"name": self.kennung(), "type": "steam", "appid": "1", "cmd": "x", "port": ""} | f), 400)

    def test_anonym_mit_und_ohne_update(self):
        s = self.server("steam", beta="test")
        self.assertRegex(s.info()["ver"], r"^Build 17654321 \(geladen am \d\d\.\d\d\.2025\) · Zweig test$")
        zeile = next(z for z in s.log().splitlines() if "+app_update 1 -beta test validate" in z)
        self.assertIn("+login anonymous", zeile)
        folge = s.start(); self.assertEqual((folge[0], folge[-1]), ("updating", "running"))
        s.stop()
        self.gut(s.post("/port", {"port": "28297", "autoupdate": False}))
        self.assertNotIn("updating", s.start())
        self.gut(s.post("/restart")); folge = s.warte("running"); self.assertNotIn("updating", folge)
        s.stop()

    def test_port_im_startbefehl(self):
        s = self.server("steam", cmd="echo port={PORT} && sleep 60", port="")
        self.gut(s.post("/port", {"port": "", "autoupdate": False}))
        self.fehler(s.post("/start"), 400, "Port speichern")
        self.gut(s.post("/port", {"port": "28296", "autoupdate": False}))
        s.start(); s.warte_log("port=28296")

    def test_installation_fehlgeschlagen(self):
        text = "nur mit einem Konto heraus, das es besitzt"
        self.assertIn(text, self.server("steam", appid="666").log())

    def test_zweiter_versuch_nach_abbruch_durch_steam(self):
        log = self.server("steam", appid="602").log()
        self.assertIn("zweiter Versuch", log); self.assertIn("Installation fertig", log)

    def test_laden_abbrechen(self):
        s = self.server("steam", appid="777", warten=False)
        s.warte_log("Connecting anonymously")
        self.gut(s.post("/kill")); s.warte("stopped", sek=10)
        self.assertIn("Laden abgebrochen", s.log())
        self.gut(s.post("/port", {"port": str(s.eintrag()["port"]), "autoupdate": False}))  # wieder frei
        self.gut(s.post("/kill"))  # nichts mehr zu tun

    def test_laden_mit_eigenem_konto(self):
        a, b = self.mit_konto("eigeneskonto"), self.benutzer("admin")
        s = self.server("steam", wer=a, account=True)
        self.assertIn("Installation fertig", s.log())
        self.assertFalse("eigeneskonto" in s.log() or "12345678" in s.log(), "Kontoname und Steam-ID sehen auch andere")
        u = self.benutzer(server=[s])
        self.assertEqual((s.eintrag(a)["steam"], s.eintrag(b)["steam"], s.eintrag(u).get("steam")), ("own", "other", None))
        self.fehler(s.post("/install", wer=b), 403, "Steam-Konto eines anderen Admins")
        # Ein anderer startet ohne Update, der Besitzer mit
        s.start(wer=b); self.assertIn("Update übersprungen", s.log()); s.stop()
        s.start(wer=a); self.assertIn("Suche nach Updates", s.log()); s.stop()

    def test_uebernehmen_und_loesen(self):
        a, b = self.mit_konto("erster"), self.mit_konto("zweiter")
        s = self.server("steam", wer=a, account=True)
        self.gut(s.post("/steam", {"use": True}, wer=b)); self.assertEqual((s.eintrag(a)["steam"], s.eintrag(b)["steam"]), ("other", "own"))
        self.fehler(s.post("/install", wer=a), 403)
        self.gut(self.admin.post("/api/users", {"name": b.name, "delete": True}))
        self.fehler(s.post("/install", wer=a), 403)  # erst wieder ladbar, wenn ihn jemand übernimmt
        self.gut(s.post("/steam", {"use": False}, wer=a)); self.gut(s.post("/install", wer=a)); s.warte("stopped")
        self.assertEqual(s.eintrag(a)["steam"], "")
        self.fehler(self.server("manual").post("/steam", {"use": True}), 400, "Nur für Steam")

    def test_ohne_konto(self):
        s = self.server("steam", account=True)
        self.assertIn("kein Steam-Konto angemeldet", s.log())

    def test_abgelaufene_anmeldung(self):
        a = self.mit_konto("ablauf")
        for p in self.auf_platte("TOKEN-ablauf-"): os.remove(f"{basis.panel.daten}/{p}")
        self.assertIn("Anmeldung bei Steam ist abgelaufen", self.server("steam", wer=a, account=True).log())

    def test_gesperrt_waehrend_des_ladens(self):
        a = self.mit_konto("langsam")
        s = self.server("steam", wer=a, account=True, warten=False)
        self.fehler(a.post("/api/steam/logout"), 409, "Bitte warten")
        self.fehler(self.admin.post("/api/users", {"name": a.name, "delete": True}), 409, "gerade benutzt")
        self.fehler(s.post("/start"), 409); self.fehler(s.post("/delete"), 409)
        s.warte("stopped")

    def test_zuordnung_nicht_im_serverordner(self):
        a, b = self.mit_konto(), self.benutzer("admin")
        s = self.server("steam", wer=a, account=True)
        self.gut(b.post(s.pfad + "/save", {"path": "account.json", "text": '{"account":true,"owner":"' + b.name + '"}'}))
        for ort, _, namen in os.walk(s.ordner):
            for n in namen: self.assertNotIn(a.name, open(f"{ort}/{n}", errors="replace").read())
        self.assertEqual(s.eintrag(a)["steam"], "own")
