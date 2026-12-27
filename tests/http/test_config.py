"""Config (server.properties)"""
import os
import basis
from basis import PanelTest

SCHWIERIG = "Grüße: 1=2 \\ §a😀 #!"
SPIELREGELN = {"pvp", "allow-nether", "spawn-monsters", "enable-command-block"}


class Config(PanelTest):
    def test_vorgaben_und_aufbau(self):
        s = self.server()
        c = s.config()
        self.assertEqual(set(c["max-players"]), {"key", "label", "type", "options", "value", "hint", "pending"})
        self.assertEqual((c["max-players"]["type"], c["max-players"]["value"], c["max-players"]["options"], c["max-players"]["pending"]), ("int", "20", [1, 100000], False))
        self.assertEqual((c["gamemode"]["type"], c["gamemode"]["options"]), ("select", ["survival", "creative", "adventure", "spectator"]))
        self.assertEqual((c["online-mode"]["type"], c["motd"]["type"]), ("bool", "text"))
        self.assertIsNone(c["white-list"]["value"], "noch nicht entschieden")

    def test_spielregeln_nur_bei_alten_versionen(self):
        self.assertFalse(SPIELREGELN & set(self.server(version="1.21.11").config()))
        self.assertLessEqual(SPIELREGELN, set(self.server(version="1.20.4").config()))

    def test_gestoppt_sofort_gespeichert(self):
        s = self.server()
        s.schreib("server.properties", "# Kommentar\neigenes=bleibt\nmotd=alt\n")
        self.assertEqual(self.gut(s.post("/config", {"max-players": "7", "motd": SCHWIERIG, "white-list": "false"})).json, {"restart": False})
        c = s.config()
        self.assertEqual((c["max-players"]["value"], c["motd"]["value"], c["white-list"]["value"]), ("7", SCHWIERIG, "false"))
        text = s.lies("server.properties")
        self.assertIn("eigenes=bleibt", text); self.assertEqual(text.count("motd="), 1)

    def test_minecraft_liest_dasselbe(self):
        # Der Nachbau liest und schreibt mit Javas Properties: Sonderzeichen müssen den Umweg überstehen
        s = self.server()
        self.gut(s.post("/config", {"motd": SCHWIERIG, "level-seed": " vorn"}))
        s.start()
        self.assertEqual(s.config()["motd"]["value"], SCHWIERIG)

    def test_ungueltige_werte(self):
        s = self.server()
        for f in ({"max-players": "0"}, {"max-players": "5\nx"}, {"max-players": "²"}, {"max-players": "-1"}, {"max-players": ""}, {"motd": "a\nop=1"}, {"motd": "x" * 301}, {"rcon.password": "x"}, {"gamemode": "x"},
                  {"hardcore": "ja"}, {"view-distance": "33"}, {"server-port": "1"}, {"motd": "gut", "level-name": "../x"}):
            with self.subTest(f): self.fehler(s.post("/config", f), 400)
        self.assertNotEqual(s.config()["motd"]["value"], "gut", "alles oder nichts")

    def test_laufend_erst_nach_neustart(self):
        s = self.server()
        s.start()
        self.assertEqual(self.gut(s.post("/config", {"max-players": "9", "allow-flight": "true"})).json, {"restart": True})
        c = s.config()
        self.assertEqual((c["max-players"]["value"], c["max-players"]["pending"], c["motd"]["pending"]), ("9", True, False))
        self.assertIn("max-players=20", s.lies("server.properties"))
        self.gut(s.post("/restart")); s.warte("running")
        c = s.config()
        self.assertEqual((c["max-players"]["value"], c["max-players"]["pending"]), ("9", False))
        self.assertIn("max-players=9", s.lies("server.properties")); self.assertIn("allow-flight=true", s.lies("server.properties"))

    def test_laufend_zurueckgenommen(self):
        s = self.server()
        s.start()
        self.gut(s.post("/config", {"max-players": "9"}))
        self.assertEqual(self.gut(s.post("/config", {"max-players": "20"})).json, {"restart": False})
        self.assertFalse(s.config()["max-players"]["pending"])

    def test_whitelist_laufend_umschalten(self):
        s = self.server()
        s.start()
        self.assertEqual(self.gut(s.post("/config", {"white-list": "true"})).json, {"restart": False})
        self.assertIn("white-list=true", s.lies("server.properties"))
        self.assertIn("Whitelist is now turned on", s.log())
        self.assertIs(self.gut(s.get("/players"))["enabled"], True)

    def test_symlink_nach_draussen(self):
        s = self.server("manual")
        ziel = os.path.dirname(os.path.dirname(s.ordner)) + "/" + self.kennung("fremd")
        with open(ziel, "w") as f: f.write("motd=streng-geheim\n")
        self.addCleanup(os.remove, ziel)
        os.symlink(ziel, s.ordner + "/server.properties")
        self.assertNotIn("streng-geheim", s.get("/config").body.decode())
