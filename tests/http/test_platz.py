"""Speicherplatz: Grenze je Server, mit echten Containern"""
import os, time
from basis import PanelTest


class Platz(PanelTest):
    def test_grenze(self):
        s = self.server("steam", disk="1", autoupdate=False, cmd="bash -c 'fallocate -l 950M a; until [ -e weiter ]; do sleep .1; done; fallocate -l 200M b; sleep 60'")
        self.assertEqual(s.eintrag()["disk"], 1)
        self.gut(s.post("/port", {"port": s.eintrag()["port"], "ram": "", "cores": "", "disk": "1", "autoupdate": False}))
        s.start()
        s.warte_log("Speicherplatz dieses Servers ist zu 9", 10)
        self.assertIn("% voll", s.info()["warning"])
        s.schreib("weiter", "")
        s.warte("stopped", sek=20)
        j = s.info()
        self.assertTrue(j["no_room"]); self.assertIn("erlaubt sind 1 GB", j["problem"]); self.assertGreater(j["stored"], j["stored_limit"])
        for a in ("/start", "/restart"): self.fehler(s.post(a), 507, "erlaubt sind 1 GB")
        self.fehler(self.admin.hochladen(s.pfad + "/upload", "x", b"x" * 1000), 507, "Speicherplatz dieses Servers")
        self.gut(s.post("/remove", {"path": "a"}))
        self.assertNotIn("a", s.liste())
        self.gut(s.post("/start")); s.warte("running")
        self.assertIsNone(s.info()["problem"])

    def test_laden_bricht_ab(self):
        """SteamCMD füllt den Platz: kein Rest, kein laufender Container, danach geht es weiter"""
        s = self.server("steam", disk="1", appid="888", warten=False)
        s.warte_log("Abgebrochen, weil der Speicherplatz nicht reicht", 20)
        s.warte("stopped")
        self.assertFalse(os.path.exists(s.ordner + "/steamapps/downloading"))
        self.assertNotIn("Installation fertig", s.log())
        # Bis neu gezählt ist, geht die Meldung über den vollen Platz vor
        ende = time.monotonic() + 15
        while "Laden wurde abgebrochen" not in (s.info()["problem"] or "") and time.monotonic() < ende: time.sleep(.2)
        self.assertIn("Laden wurde abgebrochen", s.info()["problem"])
        self.gut(s.post("/port", {"port": s.eintrag()["port"], "ram": "", "cores": "", "disk": ""}))
        self.gut(s.post("/install")); s.warte("stopped", sek=30)
        self.assertIn("Installation fertig", s.log()); self.assertIsNone(s.info()["problem"])
