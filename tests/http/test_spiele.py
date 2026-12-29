"""Spielbeschreibungen: Config, Listen, Spielerzahl und Stoppen eines Steam-Servers (nachbau/spiele)"""
import os
import basis
from basis import PanelTest

QUELLE = os.path.dirname(os.path.abspath(__file__)) + "/nachbau/spiele/spiel.pl"
STEAM = "76561198000000001"


class Spiele(PanelTest):
    def spiel(self, **felder):
        s = self.server("steam", game="testspiel", cmd="perl spiel.pl -name 'Mein Server' -query 27999", **felder)
        with open(QUELLE) as f: s.schreib("spiel.pl", f.read())
        return s

    def test_config_gestoppt(self):
        s = self.spiel(); c = s.config()
        self.assertEqual(set(c["xp"]), {"key", "label", "group", "type", "options", "custom", "value", "default", "hint", "pending"})
        self.assertEqual((c["xp"]["type"], c["xp"]["options"], c["xp"]["value"], c["xp"]["default"]), ("float", [0, 10], None, "1"))
        self.assertEqual((c["pvp"]["value"], c["name"]["value"]), ("true", "Mein Server")); self.assertNotIn("port", c)
        self.assertEqual(self.gut(s.post("/config", {"pvp": "false", "xp": "2.5", "passwort": "streng-geheim"})).json, {"restart": False})
        self.assertEqual(s.lies("cfg/spiel.ini"), "; vom Panel angelegt\n[Server]\nPvP=False\nPassword=streng-geheim\nXP=2.5\n")
        self.gut(s.post("/config", {"xp": ""})); self.assertIsNone(s.config()["xp"]["value"])
        for f in ({"xp": "11"}, {"pvp": "ja"}, {"port": "1"}, {"passwort": "a\nXP=9"}, {"name": 'a"b'}, {"name": "a;b"}, {"xp": "3", "name": "x -log"}):
            with self.subTest(f): self.fehler(s.post("/config", f), 400)
        self.assertIsNone(s.config()["xp"]["value"], "alles oder nichts")
        zeilen = str(self.admin.get("/api/audit?server=" + s.name).json)
        self.assertIn("passwort: Passwort geändert", zeilen); self.assertNotIn("streng-geheim", zeilen)

    def test_mods_in_der_config_brauchen_eigenes_recht(self):
        s = self.spiel(); u = self.benutzer(server=[s]); self.zuweisen(u.name, s, rechte=("config",))
        self.gut(s.post("/config", {"mods": "7"}))
        def pruefe():
            for f in ({"mods": "1"}, {"mods": ""}, {"xp": "3", "mods": "1"}, {"karte": "Fremd"}, {"start": "workshop/1"}):
                with self.subTest(f): self.fehler(s.post("/config", f, wer=u), 403, "Mods und Plugins installieren")
            c = s.config(); self.assertEqual((c["mods"]["value"], c["xp"]["value"], c["mods"]["mods"]), ("7", None, "always"))
        pruefe()
        self.gut(s.post("/config", {"mods": "7", "karte": "Berg", "start": "eigene"}, wer=u))
        s.start(); s.warte_log("bereit"); pruefe()
        self.zuweisen(u.name, s, rechte=("config", "mods"))
        self.assertEqual(self.gut(s.post("/config", {"mods": "1", "karte": "Fremd"}, wer=u)).json, {"restart": True})

    def test_startbefehl_bleibt_dicht(self):
        s = self.spiel(); boese = "'; touch gehackt; $(touch gehackt) `touch gehackt` '".replace(";", " &")
        self.gut(s.post("/config", {"name": boese}))
        s.start(); s.warte_log("bereit")
        self.assertIn("Name: " + boese, s.log()); self.assertNotIn("gehackt", s.liste())

    def test_laufend_vorgemerkt_und_sauber_beendet(self):
        s = self.spiel(); s.start(); s.warte_log("bereit")
        self.assertIn(f"Port={s.eintrag()['port']}", s.lies("cfg/spiel.ini"))
        self.assertEqual(self.gut(s.post("/config", {"pvp": "false", "name": "Neu"})).json, {"restart": True})
        c = s.config(); self.assertEqual((c["pvp"]["value"], c["pvp"]["pending"], c["xp"]["pending"]), ("false", True, False))
        self.assertIn("PvP=True", s.lies("cfg/spiel.ini"))
        s.stop(); self.assertIn("beendet", s.log()); self.assertIn("Beendet (Code 0)", s.log())
        self.assertIn("PvP=True", s.lies("cfg/spiel.ini"), "das Spiel hat seinen Stand zurückgeschrieben")
        s.start(); s.warte_log("Name: Neu")
        self.assertIn("PvP=False", s.lies("cfg/spiel.ini")); self.assertFalse(s.config()["pvp"]["pending"])

    def test_waehrend_der_installation_gespeichert(self):
        s = self.server("steam", game="testspiel", appid="777", cmd="perl spiel.pl -name 'Mein Server' -query 27999", warten=False)
        s.warte_log("Connecting anonymously")
        self.assertEqual(self.gut(s.post("/config", {"pvp": "false", "name": "Früh"})).json, {"restart": False})
        self.assertEqual((s.info()["state"], s.config()["pvp"]["pending"]), ("installing", True))
        self.gut(s.post("/kill")); s.warte("stopped", sek=10)
        with open(QUELLE) as f: s.schreib("spiel.pl", f.read())
        self.gut(s.post("/port", {"port": str(s.eintrag()["port"]), "autoupdate": False}))
        s.start(); s.warte_log("Name: Früh"); self.assertIn("PvP=False", s.lies("cfg/spiel.ini"))

    def test_spielerzahl_ohne_freigegebenen_port(self):
        s = self.spiel(); self.assertIsNone(s.info()["players"])
        s.start()
        self.bis(lambda: s.info()["players"], "keine Spielerzahl", 25, s.log)
        soll = {"online": 1, "max": 10, "map": "Insel", "name": "Mein Server", "names": ["Kim"]}
        self.assertEqual((s.info()["players"], s.eintrag()["players"]), (soll, soll))
        s.stop(); self.assertIsNone(s.info()["players"])

    def test_beschreibung_und_listen(self):
        s = self.spiel(); u = self.benutzer(server=[s])
        g = self.gut(s.get("/game")).json
        self.assertEqual(g, {"checked": "docs", "notes": [], "commands": [{"label": "Nachricht", "cmd": "say {text}"}], "lists": [{"key": "admins", "label": "Admins", "id": "steamid64"}], "saves": "welt", "stop": True, "mods": None, "has_config": True})
        g = self.gut(s.get("/game", wer=u)).json; self.assertEqual((g["commands"], g["lists"], g["saves"]), ([], [], "welt"))
        self.fehler(s.get("/lists", wer=u), 403); self.fehler(s.post("/lists", {"list": "admins", "value": STEAM}, wer=u), 403)
        s.schreib("admins.txt", "// Kommentar\n")
        self.assertEqual(self.gut(s.post("/lists", {"list": "admins", "value": STEAM})).json, {"restart": False})
        self.assertEqual(s.lies("admins.txt"), f"// Kommentar\n{STEAM}\n")
        self.assertEqual(self.gut(s.get("/lists")).json, {"admins": {"label": "Admins", "id": "steamid64", "entries": [STEAM]}})
        self.fehler(s.post("/lists", {"list": "admins", "value": STEAM}), 409); self.fehler(s.post("/lists", {"list": "admins", "value": "1234"}), 400)
        self.gut(s.post("/lists", {"list": "admins", "value": STEAM, "remove": True})); self.assertEqual(s.lies("admins.txt"), "// Kommentar\n")
        self.assertEqual(self.gut(s.get("/backups")).json["src"], "welt")

    def test_eigener_stoppbefehl_braucht_recht(self):
        s = self.spiel(); u = self.benutzer(server=[s]); self.zuweisen(u.name, s, rechte=("console", "command"))
        s.start(); s.warte_log("bereit")
        self.fehler(s.post("/cmd", {"cmd": "ende"}, wer=u), 403); self.gut(s.post("/cmd", {"cmd": "hallo"}, wer=u)); s.warte_log("Eingabe: hallo")

    def test_ohne_beschreibung(self):
        s = self.server("steam")
        self.assertEqual((self.gut(s.get("/config")).json, self.gut(s.get("/lists")).json), ([], {}))
        self.fehler(s.post("/config", {"motd": "x"}), 400, "Unbekannte Einstellung")
        g = self.gut(s.get("/game")).json; self.assertEqual((g["checked"], g["stop"], g["has_config"]), (None, False, False))
