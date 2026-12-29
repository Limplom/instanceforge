"""Protokoll"""
import threading, time
import basis
from basis import PanelTest
from panel import Client


class Protokoll(PanelTest):
    def zeilen(self, **q):
        return self.gut(self.admin.get("/api/audit?" + "&".join(f"{k}={v}" for k, v in q.items())))["rows"]

    def test_ablauf_am_server(self):
        s = self.server()
        u = self.benutzer(server=[s])
        s.start(wer=u)
        s.befehl("say hallo")
        self.gut(s.post("/port", {"port": "28299", "ram": "2", "cores": "1"}))
        self.gut(s.post("/config", {"max-players": "7"}))
        self.gut(s.post("/kill")); s.warte("stopped")
        self.assertEqual(s.post("/delete", wer=u).status, 403)
        z = [(x["user"], x["what"], bool(x["error"])) for x in reversed(self.zeilen(server=s.name))]
        self.assertEqual(z[0][:1] + z[0][2:], ("admin", False))
        self.assertTrue(z[0][1].startswith("Server erstellt"), z)
        self.assertIn((u.name, "Server gestartet", False), z)
        self.assertIn(("admin", "Konsolenbefehl: say hallo", False), z)
        self.assertTrue(any("RAM: 1 → 2" in w for _, w, _ in z), z)
        self.assertTrue(any(w.startswith("Config geändert") and "max-players" in w and "→ 7" in w for _, w, _ in z), z)
        self.assertIn(("admin", "Server abgewürgt", False), z)
        self.assertEqual(z[-1], (u.name, "Server gelöscht", True), "auch Abgelehntes gehört ins Protokoll")

    def test_eintraege_haben_zeit_und_reihenfolge(self):
        u = self.benutzer()
        self.gut(u.post("/api/logout"))
        z = self.zeilen(user=u.name)
        self.assertEqual([x["what"] for x in z], ["Vom Panel abgemeldet", "Am Panel angemeldet"])
        self.assertTrue(all(abs(time.time() - x["t"]) < 60 for x in z), z)
        self.assertEqual(set(z[0]), {"t", "user", "server", "what", "error", "n", "last"})

    def test_benutzerverwaltung(self):
        s = self.server("manual")
        u = self.benutzer(server=[s])
        self.gut(self.admin.post("/api/users", {"name": u.name, "delete": True}))
        z = [x for x in self.zeilen(user="admin") if u.name in x["what"]]
        w = [x["what"] for x in z]
        self.assertEqual(len(w), 3, w)
        self.assertIn("gelöscht", w[0]); self.assertIn("angelegt", w[2])
        self.assertEqual((z[1]["server"], w[1]), (s.name, f"Zugriff für {u.name} eingerichtet: Starten, Stoppen, Neu starten, Konsole ansehen"))

    def test_filter_und_seiten(self):
        s = self.server("manual")
        for i in range(105): self.assertEqual(s.post("/version", {"version": f"1.{i}"}).status, 400)
        j = self.gut(self.admin.get("/api/audit?server=" + s.name)).json
        self.assertEqual((len(j["rows"]), j["total"], j["next"]), (100, 106, 100))
        k = self.gut(self.admin.get(f"/api/audit?server={s.name}&offset=100")).json
        self.assertEqual((len(k["rows"]), k["next"]), (6, None))
        self.assertTrue(k["rows"][-1]["what"].startswith("Server erstellt"))
        self.assertEqual({x["server"] for x in j["rows"] + k["rows"]}, {s.name})
        self.assertIn(s.name, j["servers"]); self.assertIn("admin", j["users"])
        self.assertEqual(self.zeilen(server=s.name, user="gibtsnicht"), [])

    def test_gleiche_werden_zusammengefasst(self):
        s = self.server("manual"); u = self.benutzer(server=[s])
        for _ in range(40): self.assertEqual(s.post("/delete", wer=u).status, 403)
        z = self.zeilen(server=s.name, user=u.name)
        self.assertEqual([x["n"] for x in z], [36, 1, 1, 1, 1])
        self.assertTrue(z[0]["last"] >= z[0]["t"] >= z[4]["t"], z)
        self.assertEqual(self.admin.get("/api/audit?user=" + u.name)["total"], 6, "mit der Anmeldung")

    def test_fluten_wird_gebremst(self):
        s = self.server("manual"); u = self.benutzer(server=[s]); andere = self.benutzer(server=[s])
        for i in range(1005): self.assertEqual(s.post("/version", {"version": f"1.{i}"}, wer=u).status, 403)
        t = time.monotonic(); s.post("/version", {"version": "x"}, wer=u)
        self.assertGreater(time.monotonic() - t, .1, "nacheinander: langsamer, aber nie abgewiesen")
        codes = []
        def viele():
            for _ in range(3): codes.append(s.post("/version", {"version": "x"}, wer=u).status)
        faeden = [threading.Thread(target=viele) for _ in range(80)]
        for f in faeden: f.start()
        t = time.monotonic()
        self.gut(u.get("/api/servers")); s.post("/version", {"version": "x"}, wer=andere)
        self.assertLess(time.monotonic() - t, 2, "Ansehen und andere Benutzer bleiben schnell")
        for f in faeden: f.join()
        self.assertEqual(set(codes), {403, 429})
        self.assertIn("Sehr viele Aktionen in kurzer Zeit, das Panel bremst", [x["what"] for x in self.zeilen(user=u.name)])

    def test_ueberlebt_geloeschte(self):
        s = self.server("manual"); u = self.benutzer()
        self.gut(s.post("/delete")); self.gut(self.admin.post("/api/users", {"name": u.name, "delete": True}))
        self.assertEqual(self.zeilen(server=s.name)[0]["what"], "Server gelöscht")
        self.assertEqual(self.zeilen(user=u.name)[0]["what"], "Am Panel angemeldet")

    def test_keine_geheimnisse(self):
        geheim = "GEHEIM-" + self.kennung()
        u = self.benutzer("admin", anmelden=False)
        self.gut(self.admin.post("/api/users", {"name": u.name, "role": "admin", "password": geheim}))
        Client(basis.panel).anmelden(u.name, geheim + "-falsch")
        Client(basis.panel).anmelden(geheim, "x")  # Passwort versehentlich ins Namensfeld getippt
        c = Client(basis.panel); self.gut(c.anmelden(u.name, geheim))
        c.post("/api/password", {"old": geheim, "new": geheim + "-2"})
        text = str(self.zeilen())
        self.assertNotIn(geheim, text)
        self.assertIn("unbekannt", {x["user"] for x in self.zeilen()})
        self.assertIn("neues Passwort", text)
        self.assertNotIn(geheim, basis.panel.logtext())

    def test_keine_kontogeheimnisse(self):
        geheim = "GEHEIM-" + self.kennung()
        c = self.benutzer("admin")
        self.assertEqual(c.post("/api/steam", {"user": "falsch", "password": geheim}).status, 200)
        self.assertEqual(c.post("/api/curseforge", {"key": geheim}).status, 400)
        z = self.zeilen(user=c.name)
        self.assertTrue(any("Steam" in x["what"] for x in z) and any("CurseForge" in x["what"] for x in z), z)
        self.assertNotIn("GEHEIM", str(z)); self.assertNotIn("falsch", str(z))
        self.bis(lambda: c.get("/api/steam")["step"] == "error", "Steam-Anmeldung endet nicht")

    def test_nur_fuer_admins(self):
        self.fehler(self.benutzer().get("/api/audit"), 403)
