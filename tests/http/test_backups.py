"""Backups"""
import os, tarfile
import basis
from basis import PanelTest


class Backups(PanelTest):
    def bewohnt(self, **f):
        s = self.server("manual", **f)
        for x in ("world", "world_nether", "world_the_end"):
            os.mkdir(f"{s.ordner}/{x}"); s.schreib(x + "/level.dat", x)
        return s

    def stand(self, s): return self.gut(s.get("/backups"))

    def test_sichern_und_zurueck(self):
        s = self.bewohnt()
        j = self.stand(s)
        self.assertEqual((j["minecraft"], j["src"], j["busy"], j["last"], j["list"]), (True, "", False, None, []))
        self.assertTrue(s.backup({"do": "run"})["ok"])
        b = self.stand(s)["list"][0]
        self.assertRegex(b["name"], rf"^{s.name}_\d{{4}}-\d\d-\d\d_\d\d-\d\d-\d\d\.tar\.gz$")
        self.assertTrue(b["size"] > 0 and b["auto"] is False and b["time"] in b["name"], b)
        s.schreib("world/level.dat", "neu"); s.schreib("world_nether/neu.txt", "x")
        r = s.backup({"do": "restore", "file": b["name"]}); self.assertTrue(r["ok"], r)
        self.assertEqual((s.lies("world/level.dat"), s.liste("world_nether")), ("world", ["level.dat"]))
        self.assertEqual(sorted(x["auto"] for x in self.stand(s)["list"]), [False, True], "vor dem Zurückspielen wird gesichert")
        self.assertEqual([x for x in s.liste() if x.startswith(".")], [], "Reste")

    def test_herunterladen_und_loeschen(self):
        s = self.bewohnt(); s.backup({"do": "run"})
        n = self.stand(s)["list"][0]["name"]
        r = self.gut(s.get("/backups/" + n))
        self.assertEqual(r.body[:2], b"\x1f\x8b"); self.assertIn("attachment", r.header["Content-Disposition"])
        p = f"{basis.panel.opt['ordner']}/{self.kennung()}.tar.gz"
        with open(p, "wb") as f: f.write(r.body)
        self.addCleanup(os.remove, p)
        with tarfile.open(p) as t: self.assertLessEqual({"world/level.dat", "world_nether/level.dat", "world_the_end/level.dat"}, set(t.getnames()))
        self.gut(s.post("/backups", {"do": "delete", "file": n}))
        self.assertEqual(self.stand(s)["list"], []); self.fehler(s.get("/backups/" + n), 404, "Backup nicht gefunden")
        self.assertTrue(any(x["what"] == "Backup heruntergeladen: " + n for x in self.admin.get("/api/audit?server=" + s.name)["rows"]))

    def test_boese_namen(self):
        s = self.bewohnt(); n = f"{s.name}_2020-01-01_00-00-00.tar.gz"
        for f in ("../../x", "x", "", None, "../" + n, n + "/../../x", "andere_2020-01-01_00-00-00.tar.gz"):
            for do in ("delete", "restore"):
                with self.subTest((do, f)): self.fehler(s.post("/backups", {"do": do, "file": f}), 400, "Ungültiger Backup-Name")
        self.fehler(s.post("/backups", {"do": "restore", "file": n}), 404, "nicht gefunden")
        self.fehler(s.post("/backups", {"do": "quatsch"}), 400, "Unbekannte Aktion")
        self.assertIn(self.admin.get(s.pfad + "/backups/..%2f..%2fpanel.json", roh=True).status, (400, 404))

    def test_zeitplan_und_obergrenze(self):
        s = self.bewohnt(); j = self.stand(s)
        self.assertEqual((j["every"], j["keep"], j["next"]), (0, 0, None))
        for f in ({"every": 5}, {"every": "x"}, {"every": 60, "keep": 1001}, {"every": -60}):
            with self.subTest(f): self.fehler(s.post("/backups", {"do": "plan", **f}), 400)
        self.gut(s.post("/backups", {"do": "plan", "every": "360", "keep": "2"}))
        self.assertTrue(s.backup({"do": "run"})["ok"]); erstes = self.stand(s)["list"][0]["name"]
        for _ in range(2): self.assertTrue(s.backup({"do": "run"})["ok"])
        j = self.stand(s)
        self.assertEqual((j["every"], j["keep"], len(j["list"])), (360, 2, 2)); self.assertNotIn(erstes, [b["name"] for b in j["list"]])
        self.assertGreater(j["next"], j["list"][0]["time"])

    def test_nichts_zu_sichern(self):
        r = self.server("manual").backup({"do": "run"})
        self.assertFalse(r["ok"]); self.assertIn("Nichts zu sichern", r["text"])

    def test_eigener_pfad(self):
        s, ziel = self.bewohnt(), basis.panel.opt["ordner"] + "/" + self.kennung("bk") + "/mit leer zeichen"
        self.gut(s.post("/backups", {"do": "settings", "path": ziel, "src": "world"}))
        self.assertEqual((self.stand(s)["path"], self.stand(s)["src"]), (ziel, "world"))
        self.assertTrue(s.backup({"do": "run"})["ok"])
        self.assertTrue(os.path.exists(f"{ziel}/{s.name}/{self.stand(s)['list'][0]['name']}"))

    def test_verbotene_pfade(self):
        s, d = self.bewohnt(), basis.panel.daten
        vorher = self.stand(s)["path"]
        for p in ("relativ", d + "/servers", s.ordner, s.ordner + "/world/bk", "/root/bk", "/proc/x", "/a\nb"):
            with self.subTest(p): self.fehler(s.post("/backups", {"do": "settings", "path": p}), 400)
        # In Rust ist ~ im Container der Serverordner selbst, dort sind das harmlose Namen
        for q in ("../x", "/etc", "~/../x", "~/"):
            with self.subTest(q): self.fehler(s.post("/backups", {"do": "settings", "path": "", "src": q}), 400)
        self.assertEqual((self.stand(s)["path"], self.stand(s)["src"]), (vorher, ""))

    def test_beschaedigtes_archiv(self):
        s, ziel = self.bewohnt(), f"{basis.panel.opt['ordner']}/{self.kennung('bk')}"
        self.gut(s.post("/backups", {"do": "settings", "path": ziel}))
        n = f"{s.name}_2020-01-01_00-00-00.tar.gz"
        with open(f"{ziel}/{s.name}/{n}", "w") as f: f.write("kaputt")
        self.assertFalse(s.backup({"do": "restore", "file": n})["ok"])
        self.assertEqual(s.lies("world/level.dat"), "world")
        self.assertEqual([x for x in s.liste() if x.startswith(".")], [], "Reste")

    def test_fremdes_archiv(self):
        # Ein Archiv mit anderen Ordnern darf nichts überschreiben
        s, ziel = self.bewohnt(), f"{basis.panel.opt['ordner']}/{self.kennung('bk')}"
        self.gut(s.post("/backups", {"do": "settings", "path": ziel}))
        n = f"{s.name}_2020-01-01_00-00-00.tar.gz"
        with tarfile.open(f"{ziel}/{s.name}/{n}", "w:gz") as t: t.add(basis.HIER + "/basis.py", "eula.txt")
        r = s.backup({"do": "restore", "file": n})
        self.assertFalse(r["ok"]); self.assertIn("anderen Weltnamen", r["text"]); self.assertIn("eula=true", s.lies("eula.txt"))

    def test_im_laufenden_betrieb(self):
        s = self.server(); s.start()
        r = s.backup({"do": "run"}); self.assertTrue(r["ok"], r)
        s.warte_log("Automatic saving is now enabled")
        l = s.log()
        self.assertTrue(l.index("saving is now disabled") < l.index("Saved the game") < l.index("saving is now enabled"), l)
        self.assertNotIn("Warnung: Server hat", l)
        self.fehler(s.post("/backups", {"do": "restore", "file": self.stand(s)["list"][0]["name"]}), 409, "gestoppt")
        self.assertEqual(s.zustand(), "running")

    def test_im_laufenden_betrieb_paper_26(self):
        s = self.server(version="26.4.1"); s.start()
        self.assertTrue(s.backup({"do": "run"}, sek=5)["ok"])
        self.assertNotIn("Warnung: Server hat", s.log())

    def test_steam_ordner(self):
        s = self.server("steam")
        self.fehler(s.post("/backups", {"do": "run"}), 400, "in welchem Ordner")
        self.assertFalse(self.stand(s)["minecraft"])
        os.mkdir(s.ordner + "/stand"); s.schreib("stand/x.sav", "1")
        self.gut(s.post("/backups", {"do": "settings", "path": "", "src": "stand"}))
        self.assertTrue(s.backup({"do": "run"})["ok"])

    def test_steam_bekannte_spiele(self):
        for spiel, cmd, soll in (("palworld", "./x", "Pal/Saved"), ("valheim", "./x -savedir welt", "welt"), ("valheim", "./x", "~/.config/unity3d/IronGate/Valheim"), ("unbekannt", "env -C Spiel/Binaries/Linux ./x", "Spiel/Saved"), ("unbekannt", "./x", "")):
            with self.subTest((spiel, cmd)): self.assertEqual(self.stand(self.server("steam", game=spiel, cmd=cmd))["src"], soll)
