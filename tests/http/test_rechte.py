"""Rechte und Serverzuweisung"""
import io, zipfile
import basis
from basis import PanelTest

# Ohne eigenes Recht, auch in Rust nur für Admins
OHNE_RECHT = ("delete", "install", "port", "version", "steam", "modpack")
NUR_ADMIN_POST = ("kill", "delete", "install", "port", "version", "cmd", "steam", "config", "players", "save", "upload", "import", "mods", "modpack", "backups")
NUR_ADMIN_GET = ("config", "players", "files", "mods", "backups", "backups/x")
KEIN_RECHT = "Dafür fehlt dir auf diesem Server die Berechtigung"


class Rechte(PanelTest):
    def namen(self, c): return [x["name"] for x in self.gut(c.get("/api/servers")).json]

    def test_jeder_sieht_nur_zugewiesene(self):
        a, b = self.server(), self.server()
        lena, tom = self.benutzer(), self.benutzer()
        self.assertEqual((self.namen(lena), self.namen(tom)), ([], []))
        self.zuweisen(lena.name, a); self.zuweisen(tom.name, b)
        self.assertEqual((self.namen(lena), self.namen(tom)), ([a.name], [b.name]))
        self.assertLessEqual({a.name, b.name}, set(self.namen(self.admin)))
        zugriff = {x["name"]: x["servers"] for x in self.admin.get("/api/users").json}
        self.assertEqual((zugriff[lena.name], zugriff[tom.name]), ([a.name], [b.name]))

    def test_fremder_server_wie_nicht_vorhanden(self):
        s, u = self.server(), self.benutzer()
        self.assertEqual((u.get(s.pfad + "/log").status, u.get(s.pfad + "/log").json), (404, u.get("/api/servers/gibtsnicht/log").json))
        for a in ("start", "stop", "restart", "kill", "delete", "cmd", "config"):
            with self.subTest(a): self.fehler(s.post("/" + a, wer=u), 404, "Server nicht gefunden")
        for a in NUR_ADMIN_GET:
            with self.subTest(a): self.fehler(s.get("/" + a, wer=u), 404, "Server nicht gefunden")
        self.assertEqual(s.zustand(), "stopped")

    def test_zugewiesen_heisst_nur_bedienen(self):
        s = self.server()
        u = self.benutzer(server=[s])
        s.start(wer=u)
        self.assertIn("Done", self.gut(s.get("/log", wer=u))["log"])
        self.gut(s.post("/restart", wer=u)); s.warte("running")
        text = lambda a: "Admin" if a in OHNE_RECHT else KEIN_RECHT
        for a in NUR_ADMIN_POST:
            with self.subTest("POST " + a): self.fehler(s.post("/" + a, {"cmd": "stop", "do": "run"}, wer=u), 403, text(a))
        for a in NUR_ADMIN_GET:
            with self.subTest("GET " + a): self.fehler(s.get("/" + a, wer=u), 403, text(a))
        self.assertEqual(s.zustand(), "running")
        self.gut(s.post("/stop", wer=u)); s.warte("stopped")

    def test_admin_seiten_gesperrt(self):
        u = self.benutzer()
        for p in ("/api/audit", "/api/users", "/api/steam", "/api/stats", "/api/curseforge", "/api/modpacks", "/api/modpacks/loader?id=x", "/api/update", "/api/versions/paper"):
            with self.subTest("GET " + p): self.fehler(u.get(p), 403, "Admin")
        for p in ("/api/users", "/api/servers", "/api/steam", "/api/steam/code", "/api/steam/cancel", "/api/steam/logout", "/api/curseforge", "/api/modpacks"):
            with self.subTest("POST " + p): self.fehler(u.post(p, {"name": u.name, "servers": [], "role": "admin"}), 403, "Admin")
        self.assertEqual(u.get("/api/me")["role"], "user")

    def test_nichts_vertrauliches_fuer_benutzer(self):
        s = self.server("manual", cmd="echo geheimer-startbefehl")
        u = self.benutzer(server=[s])
        self.assertEqual(s.eintrag()["cmd"], "echo geheimer-startbefehl")
        x = s.eintrag(u)
        self.assertFalse({"cmd", "backup_path", "backup_src", "steam"} & set(x), x)
        self.assertEqual(x["state"], "stopped")

    def test_entzug_wirkt_sofort(self):
        s = self.server()
        u = self.benutzer(server=[s])
        s.start(wer=u)
        self.zuweisen(u.name)
        self.assertEqual(self.namen(u), [])
        self.fehler(s.post("/stop", wer=u), 404)
        self.assertEqual(s.zustand(), "running")

    def test_neuer_benutzer_gleichen_namens_erbt_nichts(self):
        s = self.server("manual")
        u = self.benutzer(server=[s])
        self.gut(self.admin.post("/api/users", {"name": u.name, "delete": True}))
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "user", "password": u.passwort}))
        self.gut(u.anmelden(u.name, u.passwort))
        self.assertEqual(self.namen(u), [])

    def test_neuer_server_gleichen_namens_erbt_nichts(self):
        s = self.server("manual")
        u = self.benutzer(server=[s])
        self.gut(s.post("/delete"))
        self.server("manual", name=s.name)
        self.assertEqual(self.namen(u), [])

    def test_befoerdert_und_zurueck_erbt_nichts(self):
        s = self.server("manual")
        u = self.benutzer(server=[s])
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "admin"}))
        self.neu_anmelden(u)
        self.assertIn(s.name, self.namen(u))
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "user"}))
        self.neu_anmelden(u)
        self.assertEqual(self.namen(u), [])


class EinzelneRechte(PanelTest):
    """Rechte je Benutzer und Server. Jedes Recht gegen jeden Endpunkt prüft der Einheitentest `auth/rights_tests.rs`."""
    ALLE = ["start", "stop", "restart", "kill", "console", "command", "config", "players", "mods", "backup", "restore", "files"]

    def vergeben(self, s, u, *rechte): return self.gut(s.post("/users", {"name": u.name, "rights": list(rechte)})).json
    def nein(self, r): return self.fehler(r, 403, KEIN_RECHT)

    def test_nur_starten(self):
        s, u = self.server(), self.benutzer()
        self.vergeben(s, u, "start")
        s.start(wer=u)
        for a in ("stop", "restart", "kill"):
            with self.subTest(a): self.nein(s.post("/" + a, wer=u))
        self.nein(s.post("/cmd", {"cmd": "stop"}, wer=u))
        self.assertEqual((s.eintrag(u)["rights"], s.eintrag()["rights"]), (["start"], self.ALLE))
        j = self.gut(s.get("/log", wer=u)).json
        self.assertEqual((j["log"], j["rights"], j["state"]), ("", ["start"], "running"))
        self.vergeben(s, u, "stop")
        self.gut(s.post("/stop", wer=u)); s.warte("stopped")
        self.nein(s.post("/start", wer=u))

    def test_konsole(self):
        s, u = self.server(), self.benutzer()
        self.vergeben(s, u, "command")
        s.start()
        self.assertEqual(self.gut(s.get("/log", wer=u))["rights"], ["console", "command"])
        self.gut(s.post("/cmd", {"cmd": "say hallo"}, wer=u)); s.warte_log("hallo")
        for c in ("stop", "/stop", "  stop ", "/ stop", "STOP", "minecraft:stop", "execute run stop"):
            with self.subTest(c): self.nein(s.post("/cmd", {"cmd": c}, wer=u))
        self.assertEqual(s.zustand(), "running")
        self.vergeben(s, u, "command", "stop")
        self.gut(s.post("/cmd", {"cmd": "/stop"}, wer=u)); s.warte("stopped")

    def test_whitelist_ohne_config(self):
        s, u = self.server(), self.benutzer()
        self.vergeben(s, u, "players")
        self.gut(s.get("/players", wer=u)); self.nein(s.get("/config", wer=u))
        self.gut(s.post("/config", {"white-list": "true"}, wer=u))
        self.assertTrue(self.gut(s.get("/players", wer=u))["enabled"])
        for j in ({"motd": "x"}, {"white-list": "false", "motd": "x"}, {}):
            with self.subTest(j): self.nein(s.post("/config", j, wer=u))
        self.assertTrue(self.gut(s.get("/players", wer=u))["enabled"])

    def test_dateien_und_backups(self):
        s, u = self.server("manual"), self.benutzer()
        self.vergeben(s, u, "files", "backup")
        welt = io.BytesIO()
        with zipfile.ZipFile(welt, "w") as z: z.writestr("world/level.dat", "neu"); z.writestr("b.txt", "b")
        self.gut(u.hochladen(s.pfad + "/import", "welt.zip", welt.getvalue()))
        self.gut(s.post("/save", {"path": "world/level.dat", "text": "alt"}, wer=u))
        self.gut(u.hochladen(s.pfad + "/upload", "a.txt", b"a", path="world"))
        self.gut(s.post("/backups", {"do": "run"}, wer=u))
        self.bis(lambda: not s.get("/backups")["busy"], "Backup wird nicht fertig")
        j = self.gut(s.get("/backups", wer=u)).json
        self.assertEqual((j["path"], j["src"], j["last"]["ok"], len(j["list"])), ("", "", True, 1), j)
        self.assertTrue(s.get("/backups")["path"])
        datei = j["list"][0]["name"]
        self.gut(s.get("/backups/" + datei, wer=u))
        for d in ("restore", "delete"): self.nein(s.post("/backups", {"do": d, "file": datei}, wer=u))
        self.fehler(s.post("/backups", {"do": "settings", "path": "/tmp"}, wer=u), 403, "Admin")
        self.vergeben(s, u, "restore")
        self.gut(s.post("/backups", {"do": "delete", "file": datei}, wer=u))
        self.nein(s.get("/files", wer=u)); self.nein(u.hochladen(s.pfad + "/upload", "b.txt", b"b"))

    def test_vergeben_und_entziehen(self):
        s, u, a = self.server("manual"), self.benutzer(), self.benutzer("admin")
        vor = self.gut(s.get("/users")).json
        self.assertIn(u.name, vor["available"]); self.assertNotIn(a.name, vor["available"])
        nach = self.vergeben(s, u)
        self.assertEqual(nach["users"], [{"name": u.name, "rights": []}]); self.assertNotIn(u.name, nach["available"])
        self.assertEqual(s.eintrag(u)["rights"], [])
        for r in (s.get("/users", wer=u), s.post("/users", {"name": u.name, "rights": self.ALLE}, wer=u)): self.fehler(r, 403, "Admin")
        for j in ({"name": u.name, "rights": ["admin"]}, {"name": u.name}, {"name": "gibtsnicht", "rights": []}, {"name": a.name, "rights": []}):
            with self.subTest(j): self.fehler(s.post("/users", j), 400)
        self.vergeben(s, u, *self.ALLE)
        for w in OHNE_RECHT:
            with self.subTest(w): self.fehler(s.post("/" + w, wer=u), 403, "Admin")
        self.assertEqual(self.gut(s.post("/users", {"name": u.name, "remove": True})).json, vor)
        self.fehler(s.get("/log", wer=u), 404, "Server nicht gefunden")
