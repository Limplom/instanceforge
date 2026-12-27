"""Spielerlisten (Whitelist, Blacklist)"""
import json
import basis
from basis import PanelTest


class Spielerlisten(PanelTest):
    def setze(self, s, liste, name, **f): return s.post("/players", {"list": liste, "name": name} | f)
    def namen(self, s, liste): return [x["name"] for x in self.gut(s.get("/players"))[liste]]

    def test_gestoppt(self):
        s = self.server()
        self.assertEqual(self.gut(s.get("/players")).json, {"enabled": None, "whitelist": [], "banned": []})
        self.gut(self.setze(s, "whitelist", "notch"))
        self.gut(self.setze(s, "banned", "jeb_", reason="Zeile 1\nZeile 2"))
        self.assertEqual(self.gut(s.get("/players")).json, {"enabled": None, "whitelist": [{"name": "Notch", "reason": ""}], "banned": [{"name": "jeb_", "reason": "Zeile 1 Zeile 2"}]})
        # Schreibweise und UUID kommen von Mojang, sonst erkennt Minecraft den Spieler nicht
        w, b = json.loads(s.lies("whitelist.json")), json.loads(s.lies("banned-players.json"))
        self.assertEqual((w[0]["name"], len(w[0]["uuid"]), w[0]["uuid"].count("-")), ("Notch", 36, 4))
        self.assertEqual(set(b[0]), {"uuid", "name", "created", "source", "expires", "reason"})
        self.fehler(self.setze(s, "whitelist", "NOTCH"), 409, "schon auf der Liste")
        self.gut(self.setze(s, "whitelist", "NOTCH", remove=True))
        self.assertEqual(self.namen(s, "whitelist"), [])
        self.fehler(self.setze(s, "whitelist", "notch", remove=True), 409, "nicht auf der Liste")

    def test_ungueltig(self):
        s = self.server("manual")
        for name in ("", "a b", "a\nop b", "x" * 17, "ä", "../x"):
            with self.subTest(name): self.fehler(self.setze(s, "banned", name), 400, "Spielername")
        self.fehler(self.setze(s, "ops", "notch"), 400, "Unbekannte Liste")
        self.fehler(self.setze(s, "whitelist", "gibtsnicht"), 404, "keinen Minecraft-Spieler")
        self.fehler(self.setze(s, "whitelist", "kaputt"), 502, "Mojang")

    def test_offline_modus(self):
        s = self.server()
        self.gut(s.post("/config", {"online-mode": "false"}))
        self.gut(self.setze(s, "whitelist", "Eigener"))
        self.assertEqual(json.loads(s.lies("whitelist.json")), [{"name": "Eigener", "uuid": "bdef3484-b81b-3fd1-8fad-f8ab0a826b8c"}])

    def test_schalter(self):
        s = self.server()
        for w in ("true", "false"):
            self.gut(s.post("/config", {"white-list": w}))
            self.assertIs(self.gut(s.get("/players"))["enabled"], w == "true")

    def test_laufend(self):
        s = self.server()
        self.gut(self.setze(s, "whitelist", "notch")); self.gut(self.setze(s, "banned", "jeb_"))
        s.start()
        self.gut(self.setze(s, "whitelist", "Dinnerbone")); self.gut(self.setze(s, "whitelist", "notch", remove=True))
        self.gut(self.setze(s, "banned", "Grumm", reason="böse Absicht")); self.gut(self.setze(s, "banned", "jeb_", remove=True))
        self.assertEqual(self.gut(s.get("/players")).json, {"enabled": False, "whitelist": [{"name": "Dinnerbone", "reason": ""}], "banned": [{"name": "Grumm", "reason": "böse Absicht"}]})
        self.fehler(self.setze(s, "whitelist", "zz_unbekannt"), 502, "nicht übernommen")

    def test_waehrend_des_starts_gesperrt(self):
        s = self.server()
        s.start(warten=False)
        if s.zustand() == "starting": self.fehler(self.setze(s, "whitelist", "notch"), 409, "Bitte warten")
        s.warte("running")

    def test_beschaedigte_liste(self):
        s = self.server()
        for text in ("kein json", "{}", '[1, null, {"name": ""}, {"uuid": "x"}]'):
            with self.subTest(text):
                s.schreib("whitelist.json", text)
                self.assertEqual(self.namen(s, "whitelist"), [])

    def test_nicht_bei_steam(self):
        s = self.server("steam")
        self.fehler(s.get("/players"), 400, "Nur für Minecraft"); self.fehler(self.setze(s, "banned", "notch"), 400, "Nur für Minecraft")
