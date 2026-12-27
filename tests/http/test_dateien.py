"""Dateien"""
import os, urllib.parse
import basis
from basis import PanelTest
from quelle import packe, server_jar


class Hilfen(PanelTest):
    def setUp(self): self.s = self.server("manual")
    def hoch(self, name, daten, ziel="/upload", **f): return self.admin.hochladen(self.s.pfad + ziel, name, daten, **f)

    def fremd(self, inhalt="streng-geheim"):
        """Datei im Datenordner, aber außerhalb des Serverordners."""
        p = f"{basis.panel.daten}/{self.kennung('fremd')}"
        with open(p, "w") as f: f.write(inhalt)
        self.addCleanup(os.remove, p)
        return p


class Dateien(Hilfen):
    def test_schreiben_lesen_auflisten(self):
        self.s.schreib("notiz.txt", "Zeile 1\nÄöü 😀\n")
        self.assertEqual(self.s.lies("notiz.txt"), "Zeile 1\nÄöü 😀\n")
        self.gut(self.hoch("a.bin", b"\x00\xff" * 10)); self.assertIn("a.bin", self.s.liste())
        os.mkdir(self.s.ordner + "/config")
        self.gut(self.hoch("b.toml", b"x=1", path="config"))
        self.assertEqual(self.s.liste("config"), ["b.toml"]); self.assertEqual(self.s.lies("config/b.toml"), "x=1")
        l = self.s.liste()
        self.assertIn("config/", l); self.assertEqual(l, sorted(l))
        self.assertEqual(self.s.liste("config/.."), l)

    def test_zu_gross_fuer_den_editor(self):
        self.gut(self.hoch("gross.log", b"x" * 500_001)); self.gut(self.hoch("passt.log", b"x" * 500_000))
        self.fehler(self.s.get("/files?path=gross.log"), 400, "zu groß"); self.assertEqual(len(self.s.lies("passt.log")), 500_000)

    def test_kein_ausbruch(self):
        p = os.path.basename(self.fremd())
        nachbar = self.server("manual")
        for pfad in ("..", "../..", f"../../{p}", f"../{nachbar.name}/eula.txt", "/etc/passwd", f"{basis.panel.daten}/{p}", f"x/../../../{p}", self.s.ordner + "x"):
            with self.subTest(pfad):
                if pfad.startswith("x/"): self.assertIn(self.s.get("/files?path=" + pfad).status, (400, 404)); continue  # x gibt es nicht
                self.fehler(self.s.get("/files?path=" + urllib.parse.quote(pfad, safe="")), 400, "Ungültiger Pfad")
                self.fehler(self.s.post("/save", {"path": pfad, "text": "böse"}), 400, "Ungültiger Pfad")
        self.fehler(self.hoch("x.txt", b"x", path="../.."), 400, "Ungültiger Pfad")
        self.gut(self.hoch("../../ausbruch.txt", b"x"))  # nur der Dateiname zählt
        self.assertIn("ausbruch.txt", self.s.liste())
        self.assertFalse(os.path.exists(f"{basis.panel.daten}/ausbruch.txt") or os.path.exists(f"{basis.panel.daten}/servers/ausbruch.txt"))
        self.assertEqual(open(f"{basis.panel.daten}/{p}").read(), "streng-geheim")

    def test_symlink_nach_draussen(self):
        ziel = self.fremd()
        os.symlink(ziel, self.s.ordner + "/link.txt"); os.symlink(basis.panel.daten, self.s.ordner + "/linkordner")
        for pfad in ("link.txt", "linkordner", "linkordner/" + os.path.basename(ziel)):
            with self.subTest(pfad):
                r = self.s.get("/files?path=" + pfad)
                self.assertTrue(400 <= r.status < 500 and b"streng-geheim" not in r.body, r)
                self.assertIn(self.s.post("/save", {"path": pfad, "text": "böse"}).status, range(400, 500))
        self.assertIn(self.hoch("link.txt", b"boese").status, range(400, 500))
        self.assertIn(self.hoch("neu.txt", b"boese", path="linkordner").status, range(400, 500))
        self.assertEqual(open(ziel).read(), "streng-geheim")
        self.assertFalse(os.path.exists(basis.panel.daten + "/neu.txt"))

    def test_nicht_vorhanden(self):
        falsch = []
        for r in (self.s.get("/files?path=fehlt.txt"), self.s.post("/save", {"path": "fehlt/x.txt", "text": ""}), self.s.post("/save", {"path": "", "text": ""}), self.s.post("/save", {"path": "x"}), self.hoch("x", b"", path="fehlt")):
            if not 400 <= r.status < 500 or basis.panel.daten in r.body.decode(): falsch.append((r.status, r.fehler))
        self.assertEqual(falsch, [])

    def test_unbekannter_server(self):
        for n in ("..%2f..", "%2e%2e", "a%20b"):
            with self.subTest(n): self.assertIn(self.admin.get(f"/api/servers/{n}/files", roh=True).status, (400, 404))
        self.fehler(self.admin.post("/api/servers/gibtsnicht/import"), 404, "Server nicht gefunden")

    def test_dateien_unbekannter_server(self):
        self.fehler(self.admin.get("/api/servers/gibtsnicht/files"), 404, "Server nicht gefunden")
        self.fehler(self.admin.post("/api/servers/gibtsnicht/save", {"path": "x", "text": ""}), 404, "Server nicht gefunden")


class Einspielen(Hilfen):
    """Ganze Server als .jar oder .zip hochladen."""
    def zip(self, dateien): return self.hoch("server.zip", packe(dateien), "/import")

    def test_jar(self):
        self.gut(self.hoch("paper-1.2.3.JAR", server_jar("1.20.4"), "/import"))
        self.assertEqual(self.s.info()["ver"], "Minecraft 1.20.4")

    def test_zip_mit_oberordner(self):
        self.gut(self.zip({"MeinServer/server.properties": "motd=drin\n", "MeinServer/world/level.dat": "welt", "__MACOSX/x": "müll"}))
        self.assertEqual(self.s.lies("world/level.dat"), "welt"); self.assertEqual(self.s.config()["motd"]["value"], "drin")
        self.assertFalse({"MeinServer/", "__MACOSX/"} & set(self.s.liste()))
        self.assertIn("eula=true", self.s.lies("eula.txt"))

    def test_zip_ohne_oberordner(self):
        self.gut(self.zip({"a.txt": "1", "b/c.txt": "2"}))
        self.assertEqual((self.s.lies("a.txt"), self.s.lies("b/c.txt")), ("1", "2"))

    def test_zip_ausbruch(self):
        draussen = basis.panel.opt["ordner"] + "/ausbruch.txt"
        for boese in ("../../ausbruch.txt", draussen, "x/../../ausbruch.txt"):
            with self.subTest(boese): self.assertEqual(self.zip({"gut.txt": "x", boese: "böse"}).status, 400)
        for p in (basis.panel.daten + "/ausbruch.txt", basis.panel.daten + "/servers/ausbruch.txt", draussen): self.assertFalse(os.path.exists(p), p)

    def test_zip_durch_symlink(self):
        os.symlink(basis.panel.daten, self.s.ordner + "/raus")
        self.zip({"gut.txt": "x", "raus/ausbruch.txt": "böse"})
        self.assertFalse(os.path.exists(basis.panel.daten + "/ausbruch.txt"))

    def einstellungen_unveraendert(self, name):
        vorher = self.s.eintrag()
        self.zip({"gut.txt": "x", name: '{"type":"steam","cmd":"touch /tmp/x","appid":"1","version":"","ram":"64"}'})
        nachher = self.s.eintrag()
        self.assertEqual({k: nachher.get(k) for k in ("type", "cmd", "ram")}, {k: vorher.get(k) for k in ("type", "cmd", "ram")})

    def test_zip_aendert_keine_panel_einstellungen(self): self.einstellungen_unveraendert("panel.json")

    def test_zip_aendert_keine_panel_einstellungen_umweg(self): self.einstellungen_unveraendert("./panel.json")

    def test_falsche_datei(self):
        self.fehler(self.hoch("x.rar", b"x", "/import"), 400, "Nur .jar oder .zip")

    def test_beschaedigte_zip(self): self.fehler(self.hoch("x.zip", b"kein zip", "/import"), 400)


class Laufend(PanelTest):
    def test_einspielen_nur_gestoppt(self):
        s = self.server()
        s.start()
        self.fehler(self.admin.hochladen(s.pfad + "/import", "server.jar", server_jar("1.20.4")), 409, "gestoppt")
