"""Echte Minecraft-Server aus dem Internet (nur mit --echt, dauert mehrere Minuten)"""
import time, urllib.parse
import basis
from basis import PanelTest


class Echt(PanelTest):
    def bereit(self, typ, version, **f):
        s = self.server(typ, version=version, ram="2", cores="4", warten=False, **f)
        s.warte("stopped", sek=300); self.assertIn("Installation fertig", s.log())
        return s

    def hoch(self, s):
        s.platz_nehmen(); self.gut(s.post("/start"))
        return s.warte("running", "stopped", sek=240)

    def paper(self, version):
        s = self.bereit("paper", version)
        self.assertEqual("pvp" in s.config(), version == "1.20.4")
        motd = "Grüße: 1=2 \\ §a😀"
        self.gut(s.post("/config", {"max-players": "7", "motd": motd, "white-list": "false"}))
        self.gut(s.post("/players", {"list": "whitelist", "name": "notch"}))
        self.fehler(s.post("/players", {"list": "whitelist", "name": "zzqqxx_nope1"}), 404)
        self.assertEqual(self.hoch(s), ["starting", "running"], s.log()[-1500:])
        self.assertIn("Paper " + version, s.info()["ver"])
        c = s.config(); self.assertEqual((c["motd"]["value"], c["max-players"]["value"]), (motd, "7"))
        self.assertIn(f"server-port={s.eintrag()['port']}", s.lies("server.properties"))
        self.assertEqual([x["name"] for x in s.get("/players")["whitelist"]], ["Notch"])
        for f in ({"list": "whitelist", "name": "Dinnerbone"}, {"list": "whitelist", "name": "notch", "remove": True}, {"list": "banned", "name": "Grumm", "reason": "böse"}):
            r = s.post("/players", f)
            self.assertEqual(r.status, 200, f"{f}: {r}\n{s.log()[-1200:]}")
        self.assertEqual([x["name"] for x in s.get("/players")["whitelist"]], ["Dinnerbone"])
        self.assertEqual(self.gut(s.post("/config", {"max-players": "9"})).json, {"restart": True})
        self.assertEqual(self.gut(s.post("/config", {"white-list": "true"})).json, {"restart": False})
        self.assertTrue(s.backup({"do": "run"}, sek=150)["ok"])
        self.assertNotIn("Warnung: Server hat", s.log())
        self.gut(s.post("/restart")); folge = s.warte("running", sek=240)
        self.assertEqual((folge[0], "stopped" in folge), ("restarting", False), folge); self.assertEqual(s.config()["max-players"]["value"], "9")
        s.befehl("stop"); self.assertEqual(s.warte("stopped", sek=60), ["stopping", "stopped"])
        self.assertTrue(s.backup({"do": "restore", "file": s.get("/backups")["list"][0]["name"]})["ok"])
        self.assertEqual(self.hoch(s)[-1], "running", s.log()[-1500:])
        self.gut(s.post("/kill")); s.warte("stopped", sek=20)

    def test_paper_neu_backup_im_betrieb(self):
        s = self.bereit("paper", "26.4.1")
        self.assertEqual(self.hoch(s)[-1], "running", s.log()[-1500:])
        self.assertTrue(s.backup({"do": "run"}, sek=40)["ok"]); self.assertNotIn("Warnung: Server hat", s.log())

    def test_paper_alt(self): self.paper("1.20.4")
    def test_paper_neu(self): self.paper("26.4.1")

    def ohne_java(self, typ, liste):
        """Bedrock und Pumpkin: laden, einstellen, starten, abfragen, im Betrieb sichern, sauber beenden"""
        version = self.gut(self.admin.get("/api/versions/" + typ)).json[0]
        s = self.bereit(typ, version)
        self.gut(s.post("/config", {"max-players" if typ == "bedrock" else "max_players": "7"}))
        self.assertEqual(self.hoch(s), ["starting", "running"], s.log()[-1500:])
        self.assertIn(version, s.info()["ver"])
        for _ in range(40):
            if s.info()["players"]: break
            time.sleep(1)
        self.assertEqual([s.info()["players"][k] for k in ("online", "max")], [0, 7], s.log()[-1500:])
        self.assertTrue(s.backup({"do": "run"}, sek=60)["ok"]); self.assertNotIn("Warnung", s.log())
        if liste:
            self.assertEqual(self.gut(s.post("/lists", {"list": liste, "value": "Kim Test"})).json, {"restart": False})
            self.assertEqual(s.get("/lists")[liste]["entries"], ["Kim Test"])
        s.befehl("stop"); self.assertEqual(s.warte("stopped", sek=30), ["stopping", "stopped"])
        self.assertTrue(s.backup({"do": "restore", "file": s.get("/backups")["list"][0]["name"]})["ok"])
        self.assertEqual(self.hoch(s)[-1], "running", s.log()[-1500:])
        self.gut(s.post("/stop")); s.warte("stopped", sek=30)

    def test_bedrock(self): self.ohne_java("bedrock", "allowlist")
    def test_pumpkin(self): self.ohne_java("pumpkin", None)

    def test_forge_mit_mod(self):
        s = self.bereit("forge", "1.20.1")
        i = next(x for x in self.gut(s.get("/mods?q=chunky"))["hits"] if x["slug"] == "chunky")
        self.gut(s.post("/mods", {"id": i["id"]})); self.assertTrue(any("hunky" in x for x in s.liste("mods")))
        self.assertEqual(self.hoch(s)[-1], "running", s.log()[-2500:]); s.stop()

    def test_modpack(self):
        i = next(x for x in self.gut(self.admin.get("/api/modpacks?q=adrenaline"))["hits"] if x["slug"] == "adrenaline")
        s = self.bereit("fabric", "", pack=i["id"])
        self.assertEqual((s.eintrag()["type"], s.eintrag()["pack"]["slug"]), ("fabric", "adrenaline"))
        self.assertEqual(self.hoch(s)[-1], "running", s.log()[-2500:]); s.stop()
