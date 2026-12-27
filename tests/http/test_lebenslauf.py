"""Serverlebenslauf Minecraft"""
from concurrent.futures import ThreadPoolExecutor
import os, unittest
import basis
from basis import UEBERGANG, PanelTest
from quelle import SPIELE


class Anlegen(PanelTest):
    def anlegen(self, **f): return self.admin.post("/api/servers", {"name": self.kennung(), "type": "paper", "version": "1.21.11", "ram": "1", "eula": True, "port": ""} | f)

    def test_versionslisten(self):
        erwartet = {"paper": SPIELE, "vanilla": SPIELE, "fabric": SPIELE, "forge": ["26.4.1", "1.21.1", "1.20.1"], "neoforge": ["26.4.1", "1.21.11", "1.21.1", "1.20.4"]}
        for art, soll in erwartet.items():
            with self.subTest(art): self.assertEqual(self.gut(self.admin.get("/api/versions/" + art)).json, soll)
        self.assertEqual(self.admin.get("/api/versions/quatsch", roh=True).status, 404)

    def test_ungueltige_angaben(self):
        for text, f in {"Ungültiger Name": {"name": "../x"}, "Unbekannter Typ": {"type": "quatsch"}, "EULA": {"eula": False}, "Version": {"version": "1.21; rm"}, "Port": {"port": "70000"}}.items():
            with self.subTest(text): self.fehler(self.anlegen(**f), 400, text)
        for name in ("", "mit leer", "a/b", "x" * 33, "ä", "a\n", ".."):
            with self.subTest(name): self.fehler(self.anlegen(name=name), 400, "Ungültiger Name")
        for port in ("0", "-1", "abc", "65536", "1.5"):
            with self.subTest(port): self.fehler(self.anlegen(port=port), 400, "Port")

    def test_fehlende_angaben(self):
        falsch = {}
        for f in ({"name": None}, {"type": None}, {"version": None}, {"ram": ""}, {"ram": "abc"}, {"ram": "-1"}, {"port": "²"}):
            n = self.kennung()
            r = self.anlegen(**{"name": n} | f)
            if r.status == 200:
                s = basis.Server(self, n, "paper"); self.addCleanup(s.loeschen)
            if not 400 <= r.status < 500: falsch[str(f)] = r.status
        self.assertEqual(falsch, {})

    def test_name_nur_einmal(self):
        s = self.server("manual")
        self.fehler(self.anlegen(name=s.name), 409, "Name existiert schon")

    def test_eintrag_in_der_liste(self):
        s = self.server(ram="2", cores="3")
        x = s.eintrag()
        self.assertEqual({k: str(x[k]) for k in ("name", "type", "game", "version", "ram", "cores", "state", "cpucores")},
                         {"name": s.name, "type": "paper", "game": "paper", "version": "1.21.11", "ram": "2", "cores": "3", "state": "stopped", "cpucores": "3"})
        self.assertEqual((x["cpu"], x["used"], x["limit"], x["steam"]), (None, None, None, ""))

    def test_installation_fehlgeschlagen(self):
        # Diese Version gibt es bei Paper nicht: der Server bleibt gestoppt und sagt, warum
        s = self.server(version="1.19.99")
        self.assertIn("[Panel] Fehler", s.log())
        self.assertNotIn("Installation fertig", s.log())

    def test_loeschen(self):
        s = self.server()
        self.assertTrue(os.path.isdir(s.ordner))
        self.gut(s.post("/delete"))
        self.fehler(s.get("/log"), 404, "Server nicht gefunden")
        self.assertFalse(os.path.exists(s.ordner))


class Lebenslauf(PanelTest):
    def test_start_stopp(self):
        s = self.server()
        self.assertIn("Installation fertig", s.log())
        self.assertEqual(s.start(), ["starting", "running"])
        self.assertIn("Starting minecraft server version 1.21.11", s.log())
        self.fehler(s.post("/start"), 409)
        self.fehler(s.post("/delete"), 409, "gestoppt")
        self.fehler(s.post("/install"), 409, "gestoppt")
        self.assertEqual(s.stop(), ["stopping", "stopped"])
        self.assertIn("Beendet (Code 0)", s.log())
        self.assertIn(f"server-port={s.eintrag()['port']}", s.lies("server.properties"))
        self.gut(s.post("/stop"))  # zweimal stoppen schadet nicht
        self.assertEqual(s.zustand(), "stopped")

    def test_version_und_auslastung(self):
        s = self.server(ram="1", cores="1")
        self.assertEqual(s.info()["ver"], "Paper 1.21.11 · Build 77")
        s.start()
        self.assertEqual(s.info()["ver"], "Paper 1.21.11 · Build 77")
        self.assertRegex(s.log(), r"heap=(9[5-9]\d|10[0-2]\d)M")
        self.bis(lambda: s.info()["cpu"] is not None, "keine CPU-Messung")
        i = s.info()
        self.assertTrue(0 <= i["cpu"] <= 100 and 0 < i["used"] < i["limit"], i)
        self.assertEqual((i["limit"], i["cpucores"]), (2 * 1024**3, 1))

    def test_konsole(self):
        s = self.server()
        s.start()
        s.befehl("say Grüße äöü €")
        s.warte_log("[Server] Grüße äöü €")
        s.befehl("stop")
        self.assertEqual(s.warte("stopped"), ["stopping", "stopped"])

    def test_neustart(self):
        s = self.server()
        s.start()
        self.gut(s.post("/restart"))
        folge = s.warte("running")
        self.assertEqual((folge[0], folge[-1], "stopped" in folge), ("restarting", "running", False), folge)
        self.assertEqual(s.log().count("Done ("), 2)

    def test_neustart_aus_dem_stand(self):
        s = self.server()
        s.platz_nehmen()
        self.gut(s.post("/restart")); s.warte("running")

    def test_stopp_bricht_neustart_ab(self):
        s = self.server()
        s.start()
        self.gut(s.post("/restart")); self.gut(s.post("/stop"))
        self.assertEqual(s.warte("stopped")[-1], "stopped")
        with self.assertRaises(AssertionError): s.warte(*UEBERGANG, "running", sek=1.2)

    def test_abwuergen(self):
        s = self.server()
        s.start()
        s.befehl("klemmen"); s.warte_log("Klemmt")
        self.gut(s.post("/stop"))
        with self.assertRaises(AssertionError): s.warte("stopped", sek=.6)
        self.assertEqual(s.zustand(), "stopping")
        self.gut(s.post("/kill")); s.warte("stopped", sek=10)

    def test_absturz(self):
        s = self.server()
        s.start()
        s.befehl("absturz"); s.warte("stopped")
        self.assertIn("Beendet (Code 3)", s.log())
        s.start()

    def test_gleichzeitig_gestartet(self):
        s = self.server()
        s.platz_nehmen()
        with ThreadPoolExecutor(5) as pool: codes = sorted(pool.map(lambda _: s.post("/start").status, range(5)))
        self.assertEqual(codes, [200] + [409] * 4)
        s.warte("running")
        self.assertEqual(s.log().count("Starting minecraft server"), 1)

    def test_einstellungen(self):
        s = self.server()
        self.gut(s.post("/port", {"port": "28298", "ram": "2", "cores": ""}))
        x = s.eintrag()
        self.assertEqual((str(x["port"]), str(x["ram"]), x["cores"] or None), ("28298", "2", None))
        for f in ({"port": "0"}, {"port": "x"}, {"ram": "0"}, {"ram": "viel"}, {"ram": ""}, {"cores": "-1"}, {"cores": "1.5"}):
            with self.subTest(f): self.fehler(s.post("/port", {"port": "28298", "ram": "2", "cores": "1"} | f), 400)
        self.assertEqual(str(s.eintrag()["ram"]), "2")

    def test_andere_version(self):
        s = self.server()
        for v in ("1.17.1", "9.9.9", "", "../x"):
            with self.subTest(v): self.fehler(s.post("/version", {"version": v}), 400, "Version nicht verfügbar")
        self.gut(s.post("/version", {"version": "1.20.4"}))
        s.warte("stopped")
        self.assertEqual((s.eintrag()["version"], s.info()["ver"]), ("1.20.4", "Paper 1.20.4 · Build 77"))
        s.start()
        self.assertIn("server version 1.20.4", s.log())
        self.fehler(s.post("/version", {"version": "1.21.11"}), 409, "gestoppt")

    def test_neu_installieren_behaelt_die_welt(self):
        s = self.server()
        s.schreib("eigenes.txt", "bleibt")
        os.remove(s.ordner + "/server.jar")
        self.gut(s.post("/install")); s.warte("stopped")
        self.assertIn("server.jar", s.liste()); self.assertEqual(s.lies("eigenes.txt"), "bleibt")

    def test_unbekannte_aktion(self):
        s = self.server("manual")
        self.assertIn(s.post("/quatsch", roh=True).status, (400, 404, 405))

    def test_konsole_gestoppt(self):
        self.fehler(self.server("manual").post("/cmd", {"cmd": "say x"}), 409)


class Arten(PanelTest):
    """Jede Serverart einmal installieren, starten und stoppen."""
    def lauf(self, typ, version, ver):
        s = self.server(typ, version=version)
        self.assertEqual(s.info()["ver"], ver, s.log())
        s.start()
        self.assertIn("server version " + version, s.log())
        s.stop()

    def test_vanilla(self): self.lauf("vanilla", "1.21.1", "Vanilla 1.21.1")
    def test_fabric(self): self.lauf("fabric", "26.4.1", "Fabric 26.4.1 · Loader 0.20.1")
    def test_forge(self): self.lauf("forge", "1.20.1", "Forge 1.20.1 · Loader 47.4.0")
    def test_neoforge(self): self.lauf("neoforge", "26.4.1", "NeoForge 26.4.1 · Loader 26.4.1.12")
    def test_neoforge_alt(self): self.lauf("neoforge", "1.21.1", "NeoForge 1.21.1 · Loader 21.1.77")

    def test_eigene_jar(self):
        s = self.server("manual")
        self.assertEqual(s.info()["ver"], "Version noch unbekannt")
        self.fehler(s.post("/start"), 400, "server.jar fehlt")
        self.assertEqual(s.zustand(), "stopped")
        self.stelle_jar(s, "1.20.4")
        self.assertEqual(s.info()["ver"], "Minecraft 1.20.4")
        s.start()
        s.stop()

    def test_eigener_startbefehl(self):
        s = self.server("manual", cmd="java -Xmx512M -jar mein.jar --port {PORT}")
        self.stelle_jar(s)
        self.gut(self.admin.hochladen(s.pfad + "/upload", "mein.jar", open(s.ordner + "/server.jar", "rb").read()))
        s.start(); s.warte_log("Done (")
        self.assertRegex(s.log(), r"heap=(4[5-9]\d|5[01]\d)M")
        s.stop()
