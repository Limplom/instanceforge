"""Mods und Plugins"""
import os, urllib.parse
import basis
from basis import PanelTest


class Mods(PanelTest):
    def pid(self): return "M" + self.kennung().replace("-", "")
    def suche(self, s, q="", **k): return self.gut(s.get("/mods?" + urllib.parse.urlencode({"q": q, **k}))).json

    def test_suche_passt_zum_server(self):
        q, t = basis.quelle, self.kennung("Such")
        for name, art, loader, spiel, seite in (("Mod", "mod", ["fabric", "forge"], "26.4.1", "optional"), ("Client", "mod", ["fabric"], "26.4.1", "unsupported"), ("Alt", "mod", ["fabric"], "1.20.4", "required"), ("Plugin", "plugin", ["paper"], "26.4.1", "unknown")):
            q.projekt(self.pid(), f"{t} {name}", art, loader, [spiel], seite)
        treffer = lambda typ: [x["title"] for x in self.suche(self.server(typ, version="26.4.1"), t)["hits"]]
        self.assertEqual((treffer("fabric"), treffer("paper")), ([t + " Mod"], [t + " Plugin"]))
        for typ in ("vanilla", "manual"):
            s = self.server(typ)
            self.fehler(s.get("/mods?q="), 400, "weder Mods noch Plugins"); self.fehler(s.post("/mods", {"id": "x"}), 400, "weder Mods noch Plugins")

    def test_nur_was_auf_dem_server_reicht(self):
        q, t = basis.quelle, self.kennung("Seite")
        for name, client, server in (("Leistung", "optional", "optional"), ("Nurserver", "unsupported", "required"), ("Inhalt", "required", "required"), ("Karte", "required", "optional"), ("Grafik", "required", "unsupported")):
            q.projekt(self.pid(), f"{t} {name}", server=server, client=client)
        s = self.server("fabric", version="26.4.1")
        treffer = lambda **k: {x["title"].split()[-1]: x["both"] for x in self.suche(s, t, **k)["hits"]}
        self.assertEqual(treffer(), {"Leistung": False, "Nurserver": False})
        self.assertEqual(treffer(all=1), {"Leistung": False, "Nurserver": False, "Inhalt": True})

    def test_felder_und_seiten(self):
        s = self.server("fabric", version="26.4.1")
        a = self.suche(s, "Füllmod")
        self.assertEqual(set(a["hits"][0]), {"id", "title", "desc", "icon", "author", "downloads", "slug", "loaders", "both"})
        self.assertEqual((len(a["hits"]), a["total"], a["next"], a["hits"][0]["loaders"]), (24, 30, 24, ["Fabric"]))
        b = self.suche(s, "Füllmod", offset=a["next"])
        self.assertEqual((len(b["hits"]), b["next"]), (6, None))
        self.assertFalse({x["id"] for x in a["hits"]} & {x["id"] for x in b["hits"]})
        self.fehler(s.get("/mods?q=&offset=x"), 400, "Ungültige Seite")

    def test_installieren_mit_abhaengigkeiten(self):
        q = basis.quelle
        haupt, braucht, tief, wahl, fehlt = (self.pid() for _ in range(5))
        q.projekt(tief, "Tief " + tief, fassungen=[{"daten": b"tief", "dateiname": "tief.jar", "braucht": [haupt]}])  # Kreis
        q.projekt(braucht, "Braucht " + braucht, fassungen=[{"daten": b"braucht", "dateiname": "braucht.jar", "braucht": [tief]}])
        q.projekt(wahl, "Wahl " + wahl, fassungen=[{"daten": b"wahl", "dateiname": "wahl.jar"}])
        q.projekt(fehlt, "Fehlt hier", spiele=["1.20.4"])
        q.projekt(haupt, "Haupt " + haupt, fassungen=[{"daten": b"haupt", "dateiname": "haupt.jar", "braucht": [braucht, fehlt], "wahlweise": [wahl]}])
        s = self.server("fabric", version="26.4.1")
        self.assertEqual(self.gut(s.post("/mods", {"id": haupt})).json, {"missing": ["Fehlt hier"]})
        self.assertEqual(s.liste("mods"), ["braucht.jar", "haupt.jar", "tief.jar"]); self.assertEqual(s.lies("mods/haupt.jar"), "haupt")

    def test_plugin(self):
        p = basis.quelle.projekt(self.pid(), "Plugin", "plugin", ["paper"], ["1.21.11"], fassungen=[{"daten": b"plugin", "dateiname": "p.jar"}])
        s = self.server()
        self.gut(s.post("/mods", {"id": p}))
        self.assertEqual(s.liste("plugins"), ["p.jar"])

    def test_keine_passende_version(self):
        p = basis.quelle.projekt(self.pid(), "Andere", spiele=["1.20.4"])
        self.fehler(self.server("fabric", version="26.4.1").post("/mods", {"id": p}), 404, "Keine passende Version")

    def test_boeser_dateiname(self):
        p = basis.quelle.projekt(self.pid(), "Böse", fassungen=[{"daten": b"x", "dateiname": "../../ausbruch.jar"}])
        s = self.server("fabric", version="26.4.1")
        s.post("/mods", {"id": p})
        self.assertNotIn("ausbruch.jar", s.liste()); self.assertFalse(os.path.exists(basis.panel.daten + "/servers/ausbruch.jar"))

    def test_falsche_pruefsumme(self):
        p = basis.quelle.projekt(self.pid(), "Verfälscht", fassungen=[{"daten": b"x", "dateiname": "falsch.jar", "pruefsummen": {"sha1": "0" * 40, "sha512": "0" * 128}}])
        s = self.server("fabric", version="26.4.1")
        r = s.post("/mods", {"id": p})
        self.assertNotEqual(r.status, 200); self.assertNotIn("falsch.jar", s.liste("mods") if "mods/" in s.liste() else [])

    def test_symlink_nach_draussen(self):
        p = basis.quelle.projekt(self.pid(), "Link", fassungen=[{"daten": b"ueberschrieben", "dateiname": "link.jar"}])
        s = self.server("fabric", version="26.4.1")
        ziel = f"{basis.panel.daten}/{self.kennung('fremd')}"
        with open(ziel, "w") as f: f.write("unverändert")
        self.addCleanup(os.remove, ziel)
        os.makedirs(s.ordner + "/mods", exist_ok=True); os.symlink(ziel, s.ordner + "/mods/link.jar")
        s.post("/mods", {"id": p})
        self.assertEqual(open(ziel).read(), "unverändert")
