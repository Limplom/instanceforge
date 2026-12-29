"""Modpacks, auch bösartige"""
import json, os
import basis
from basis import PanelTest
from quelle import CF_SCHLUESSEL, packe, sha

FABRIC = {"minecraft": "26.4.1", "fabric-loader": "0.20.1"}


def index(dateien=(), deps=FABRIC, name="Testpaket"): return {"formatVersion": 1, "game": "minecraft", "name": name, "versionId": "1.0", "files": list(dateien), "dependencies": deps}


class Hilfen(PanelTest):
    def hoch(self, inhalt, name="a.mrpack"): return self.admin.hochladen("/api/modpacks", name, inhalt if isinstance(inhalt, bytes) else packe(inhalt))
    def hoch_id(self, inhalt): return self.gut(self.hoch(inhalt))["id"]

    def datei(self, pfad, daten=b"mod", url=None, **f):
        url = basis.quelle.datei(url or f"https://cdn.modrinth.com/data/{self.kennung()}/x.jar", daten)
        return {"path": pfad, "downloads": [url], "hashes": {"sha1": sha("sha1", daten), "sha512": sha("sha512", daten)}, "fileSize": len(daten)} | f

    def bewohnt(self, typ="fabric", version="26.4.1"):
        """Server mit Mod und Welt, die ein misslungenes Modpack nicht verändern darf."""
        s = self.server(typ, version=version)
        os.makedirs(s.ordner + "/world"); os.makedirs(s.ordner + "/mods")
        s.schreib("world/level.dat", "welt"); s.schreib("mods/alt.jar", "alt")
        return s

    def einbauen(self, s, pack):
        self.gut(s.post("/modpack", {"id": pack}))
        s.warte("stopped", sek=30)
        return s.log()

    def unberuehrt(self, s, typ="fabric"):
        self.assertEqual((s.liste("mods"), s.lies("mods/alt.jar"), s.lies("world/level.dat"), s.eintrag()["type"]), (["alt.jar"], "alt", "welt", typ))
        self.assertEqual([x for x in s.liste() if "modpack" in x], [], "Reste")
        self.assertFalse(s.eintrag().get("pack"))


class Hochladen(Hilfen):
    def test_erkennt_formate(self):
        self.gut(self.admin.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        self.addCleanup(self.admin.post, "/api/curseforge", {"key": ""})
        cf = {"name": "CF Paket", "version": "2", "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.0", "primary": True}]}, "files": [{"projectID": 1, "fileID": 2}], "overrides": "overrides"}
        for inhalt, soll in (
            ({"modrinth.index.json": index(name="Mein Päck: Freunde!")}, ("Mein Päck: Freunde!", "mein-p-ck-freunde", "26.4.1", ["Fabric"])),
            ({"manifest.json": cf}, ("CF Paket", "cf-paket", "1.20.1", ["Forge"])),
            ({"Prisma/mmc-pack.json": {"components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.neoforged", "version": "21.1.77"}]}, "Prisma/instance.cfg": "[General]\nname=Prisma Paket\n"}, ("Prisma Paket", "prisma-paket", "1.21.1", ["NeoForge"]))):
            with self.subTest(soll[0]):
                j = self.gut(self.hoch(inhalt)).json
                self.assertRegex(j["id"], r"^upload:[0-9a-f]{16}$")
                self.assertEqual((j["title"], j["slug"], j["game"], j["loaders"]), soll)

    def test_abgelehnt(self):
        for name, inhalt, text in (
            ("kein ZIP", b"abc", "Archiv ist beschädigt"), ("leer", {"a": "b"}, "Unbekanntes Format"), ("kaputtes JSON", {"modrinth.index.json": "{"}, "beschädigt"), ("Liste", {"modrinth.index.json": "[]"}, "beschädigt"),
            ("Quilt", {"modrinth.index.json": index(deps={"minecraft": "1.21.1", "quilt-loader": "1"})}, "Quilt"), ("ohne Loader", {"modrinth.index.json": index(deps={"minecraft": "1.21.1"})}, "weder Fabric"),
            ("zu alt", {"modrinth.index.json": index(deps={"minecraft": "1.16.5", "fabric-loader": "0.20.1"})}, "zu alt"), ("Vorabversion", {"modrinth.index.json": index(deps={"minecraft": "26w01a", "fabric-loader": "0.20.1"})}, "Vorabversion"),
            ("böse Loader-Version", {"modrinth.index.json": index(deps={"minecraft": "26.4.1", "fabric-loader": "../../x"})}, "beschädigt"), ("Technic", {"bin/modpack.jar": "x"}, "Technic"),
            ("CurseForge ohne Schlüssel", {"manifest.json": {"minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.0", "primary": True}]}, "files": [{"projectID": 1, "fileID": 2}]}}, "API-Schlüssel")):
            with self.subTest(name): self.fehler(self.hoch(inhalt), 400, text)

    def test_links(self):
        q = basis.quelle
        paket = packe({"modrinth.index.json": index(name="Verlinkt")})
        q.projekt("LINKPACK", "Linkpaket", "modpack", fassungen=[{"nummer": "2.0-beta", "typ": "beta", "daten": b"kaputt", "dateiname": "b.mrpack"}, {"nummer": "1.0", "daten": paket, "dateiname": "a.mrpack"}])
        direkt = q.datei("https://pack.test/mein pack.zip", paket)
        q.datei("https://pack.test/weg.zip", (410, {}, b""))
        for url in ("https://modrinth.com/modpack/linkpaket", "https://www.modrinth.com/modpack/linkpaket/version/1.0", direkt):
            with self.subTest(url): self.assertEqual(self.gut(self.admin.post("/api/modpacks", {"url": url}))["title"], "Verlinkt")
        for url, text in (("https://pack.test/weg.zip", "Fehler 410"), ("https://gibt-es-nicht.invalid/a.zip", "nicht erreichbar"), ("file:///etc/passwd", "https://"), ("ftp://x/y", "https://"), ("quatsch", "https://"), ("", "https://"),
                          ("https://modrinth.com/modpack/linkpaket/version/9.9", "kein Modpack"), ("https://www.curseforge.com/minecraft/modpacks/xy", "API-Schlüssel"), ("https://www.curseforge.com/minecraft/mc-mods/xy", "kein Link zu einem CurseForge-Modpack"), ("curseforge://install?addonId=x", "unvollständig")):
            gegenseite = ".zip" in url  # Störungen der Gegenseite sind dort 502
            with self.subTest(url): self.fehler(self.admin.post("/api/modpacks", {"url": url}), 502 if gegenseite else 400, text)

    def test_suche(self):
        q, t = basis.quelle, self.kennung("Pack")
        for i, (l, v, seite) in enumerate((("fabric", "26.4.1", "required"), ("forge", "1.20.1", "optional"), ("fabric", "26.4.1", "unsupported"), ("quilt", "26.4.1", "required"))): q.projekt(f"{t}{i}", f"{t} {i}", "modpack", [l], [v], seite)
        namen = lambda mehr: [x["title"][-1] for x in self.gut(self.admin.get(f"/api/modpacks?q={t}{mehr}"))["hits"]]
        self.assertEqual((namen(""), namen("&loader=forge"), namen("&version=26.4.1")), (["0", "1"], ["1"], ["0"]))


class Einrichten(Hilfen):
    def test_neuer_server_aus_modrinth(self):
        paket = packe({"modrinth.index.json": index([self.datei("mods/a.jar")]), "overrides/config/a.txt": "eigene"})
        p = basis.quelle.projekt("NEUPACK", "Neupaket", "modpack", fassungen=[{"nummer": "3.1", "daten": paket, "dateiname": "neu.mrpack"}])
        s = self.server("vanilla", version="", pack=p)
        x = s.eintrag()
        self.assertEqual((x["type"], x["version"], x["pack"]["title"], x["pack"]["version"], x["pack"]["slug"]), ("fabric", "26.4.1", "Neupaket", "3.1", "neupaket"))
        self.assertEqual((s.liste("mods"), s.lies("config/a.txt")), (["a.jar"], "eigene"))
        self.assertEqual(s.info()["ver"], "Fabric 26.4.1 · Loader 0.20.1")
        s.start()

    def test_unbekanntes_paket(self):
        for p, code in (("upload:" + "0" * 16, 404), ("../x", 400), ("upload:../../x", 400)):
            n = self.kennung()
            with self.subTest(p): self.fehler(self.admin.post("/api/servers", {"name": n, "type": "fabric", "ram": "1", "eula": True, "pack": p}), code)
            self.assertEqual(self.admin.get(f"/api/servers/{n}/log").status, 404, "kein halber Server")

    def test_schuetzt_panel_und_welt(self):
        s = self.bewohnt()
        s.schreib("server.properties", "level-name=world\nmotd=meins\n")
        log = self.einbauen(s, self.hoch_id({"modrinth.index.json": index([self.datei("mods/a.jar"), self.datei("mods/client.jar", env={"client": "required", "server": "unsupported"})]),
            "overrides/panel.json": '{"type":"steam","cmd":"x"}', "overrides/eula.txt": "x", "overrides/server.jar": "böse", "overrides/server.properties": "motd=fremd", "overrides/world/level.dat": "böse", "overrides/world_nether/x": "neu",
            "overrides/config/a": "1", "server-overrides/config/a": "2", "client-overrides/nur-client": "x"}))
        self.assertIn("ist eingerichtet", log)
        self.assertEqual((s.liste("mods"), s.lies("config/a"), s.lies("world/level.dat"), s.config()["motd"]["value"]), (["a.jar"], "2", "welt", "meins"))
        self.assertEqual((s.eintrag()["type"], s.eintrag().get("cmd")), ("fabric", None))
        self.assertNotIn("nur-client", s.liste()); self.assertIn("eula=true", s.lies("eula.txt"))
        alt = [x for x in s.liste() if x.startswith("vor-modpack-")]
        self.assertEqual(s.lies(alt[0] + "mods/alt.jar"), "alt", "bisherige Mods bleiben aufgehoben")

    def test_boesartige_pakete(self):
        draussen = basis.panel.opt["ordner"] + "/ausbruch.jar"
        for name, dateien, extra in (
            ("Ausbruch über Datei", [self.datei("../../../ausbruch.jar")], {}), ("Ausbruch mit Rückstrich", [self.datei("..\\..\\..\\ausbruch.jar")], {}), ("absoluter Pfad", [self.datei(draussen)], {}),
            ("Ausbruch über Override", [], {"overrides/../../../ausbruch.jar": "x"}), ("fremder Rechner", [self.datei("mods/a.jar", url="https://boese.test/a.jar")], {}), ("ohne TLS", [self.datei("mods/a.jar", url="http://cdn.modrinth.com/a.jar")], {}),
            ("lokale Datei", [self.datei("mods/a.jar", url="file:///etc/passwd")], {}), ("falsche Prüfsumme", [self.datei("mods/a.jar", hashes={"sha1": "0" * 40, "sha512": "0" * 128})], {}), ("ohne Prüfsumme", [self.datei("mods/a.jar", hashes={})], {})):
            with self.subTest(name):
                s = self.bewohnt()
                vorher = len(basis.quelle.aufrufe)
                paket = {"modrinth.index.json": index(dateien), **extra}
                if (r := self.hoch(paket)).status != 200: self.assertEqual(r.status, 400, r)  # prüft schon beim Hochladen
                else: self.assertIn("Modpack fehlgeschlagen", self.einbauen(s, self.hoch_id(paket)))
                self.unberuehrt(s)
                self.assertFalse(any("boese.test" in u for _, u in basis.quelle.aufrufe[vorher:]))
                s.loeschen()
        for p in (draussen, basis.panel.daten + "/ausbruch.jar", basis.panel.daten + "/servers/ausbruch.jar"): self.assertFalse(os.path.exists(p), p)

    def test_verfaelschtes_paket(self):
        p = basis.quelle.projekt("FALSCHPACK", "Falschpaket", "modpack", fassungen=[{"daten": packe({"modrinth.index.json": index()}), "dateiname": "x.mrpack", "pruefsummen": {"sha1": "0" * 40, "sha512": "0" * 128}}])
        s = self.bewohnt()
        self.assertIn("Prüfsumme", self.einbauen(s, p)); self.unberuehrt(s)

    def test_andere_version_gefaehrdet_welt(self):
        s = self.bewohnt()
        p = self.hoch_id({"modrinth.index.json": index(deps={"minecraft": "1.21.1", "fabric-loader": "0.20.1"})})
        self.fehler(s.post("/modpack", {"id": p}), 409, "Welt nicht beschädigt")
        self.unberuehrt(s)

    def test_nur_mit_loader_und_gestoppt(self):
        self.fehler(self.server("manual").post("/modpack", {"id": "x"}), 400, "nur mit Fabric")
        s = self.server("fabric", version="26.4.1"); s.start()
        self.fehler(s.post("/modpack", {"id": "x"}), 409, "gestoppt")

    def test_prism_ohne_client_teile(self):
        q = basis.quelle
        q.projekt("NURCLIENT", "Nurclient", loader=["neoforge"], spiele=["1.21.1"], server="unsupported", fassungen=[{"daten": b"nur client"}])
        w = "Welt/.minecraft/"
        s = self.server("vanilla", version="", pack=self.hoch_id({"Welt/mmc-pack.json": {"components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.neoforged", "version": "21.1.77"}]}, "Welt/instance.cfg": "name=Prisma\n",
            w + "mods/gut.jar": "gut", w + "mods/sodium.jar": "nur client", w + "mods/.index/x.toml": "x", w + "config/a.toml": "a", w + "options.txt": "x", w + "saves/W/level.dat": "x", w + "screenshots/1.png": "x"}))
        self.assertEqual((s.liste("mods"), s.liste("mods-nur-client"), s.lies("config/a.toml")), (["gut.jar"], ["sodium.jar"], "a"))
        self.assertFalse({"options.txt", "saves/", "screenshots/"} & set(s.liste()))
        self.assertEqual((s.eintrag()["type"], s.info()["ver"]), ("neoforge", "NeoForge 1.21.1 · Loader 21.1.77"))


class CurseForge(Hilfen):
    def test_schluessel_je_profil(self):
        a, b = self.benutzer("admin"), self.benutzer("admin")
        self.assertEqual(self.gut(a.get("/api/curseforge")).json, {"set": False, "end": ""})
        for falsch, text in (("kurz", "sieht nicht"), ("mit leerzeichen drin", "sieht nicht"), ("falscherschluessel123", "lehnt den API-Schlüssel ab")): self.fehler(a.post("/api/curseforge", {"key": falsch}), 400, text)
        self.gut(a.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        r = a.get("/api/curseforge")
        self.assertEqual((r.json, b.get("/api/curseforge").json), ({"set": True, "end": CF_SCHLUESSEL[-4:]}, {"set": False, "end": ""}))
        self.assertNotIn(CF_SCHLUESSEL.encode(), r.body)
        self.gut(a.post("/api/curseforge", {"key": ""}))
        self.assertEqual(a.get("/api/curseforge").json, {"set": False, "end": ""})

    def test_fremdes_neues_passwort_loescht_schluessel(self):
        a = self.benutzer("admin")
        self.gut(a.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        self.gut(self.admin.post("/api/users", {"name": a.name, "role": "admin", "password": "uebernommen-1"}))
        self.gut(a.anmelden(a.name, "uebernommen-1"))
        self.assertEqual(a.get("/api/curseforge").json, {"set": False, "end": ""})

    def test_suche(self):
        q, t, a = basis.quelle, self.kennung("Cfp").lower(), self.benutzer("admin")
        self.fehler(a.get("/api/modpacks?source=curseforge"), 400, "API-Schlüssel")
        self.fehler(a.get("/api/modpacks?source=x"), 400, "Unbekannte Quelle")
        self.gut(a.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        manifest = {"name": "Gefunden", "version": "2", "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.0", "primary": True}]}, "files": [], "overrides": "overrides"}
        q.cf_paket(7001, 7101, t + "-a", packe({"manifest.json": manifest, "overrides/mods/a.jar": "x"})); q.cf_paket(7002, 7102, t + "-b", b"x", "1.21.1", 6, gesperrt=True)
        for i in range(25): q.cf_paket(7100 + i, 7200 + i, f"{t}-viele{i}", b"x", "1.21.1", 4)
        suche = lambda mehr: self.gut(a.get(f"/api/modpacks?source=curseforge&q={t}{mehr}")).json
        self.assertEqual([x["title"] for x in suche("&loader=forge&version=1.20.1")["hits"]], [t + "-a"])
        self.assertEqual([(x["blocked"], x["link"]) for x in suche("-b")["hits"]], [(True, None)])
        j = suche(""); self.assertEqual((len(j["hits"]), j["total"], j["next"]), (24, 27, 24))
        j = suche("&offset=24"); self.assertEqual((len(j["hits"]), j["next"]), (3, None))
        self.fehler(a.get("/api/modpacks?source=curseforge&offset=9990"), 400, "Ungültige Seite")
        x = suche("-a")["hits"][0]
        self.assertEqual((x["loaders"], x["url"]), (["Forge"], f"https://www.curseforge.com/minecraft/modpacks/{t}-a"))
        self.assertEqual(self.gut(a.post("/api/modpacks", {"url": x["link"]}))["title"], "Gefunden")

    def test_paket(self):
        q = basis.quelle
        q.cf_mod(1, 11, "gut mod[1]"); q.cf_mod(2, 12, "gesperrt", gesperrt=True); q.cf_mod(3, 13, "textur", klasse=12); q.cf_mod(4, 14, "weg", bekannt=False)
        dateien = [{"projectID": a, "fileID": b, "required": r} for a, b, r in ((1, 11, True), (2, 12, True), (3, 13, True), (4, 14, True), (9, 19, False))]
        a = self.benutzer("admin"); self.gut(a.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        paket = packe({"manifest.json": {"name": "CF Paket", "version": "2", "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.0", "primary": True}]}, "files": dateien, "overrides": "overrides"}, "overrides/config/c.toml": "x", "overrides/options.txt": "x"})
        r = self.gut(a.hochladen("/api/modpacks", "cf.zip", paket))
        s = self.server("vanilla", wer=a, version="", pack=r["id"])
        self.assertEqual((s.liste("mods"), s.lies("config/c.toml")), (["gut mod[1].jar"], "x"), s.log())
        self.assertNotIn("options.txt", s.liste())
        x = s.eintrag()
        self.assertEqual((x["type"], x["pack"]["missing"]), ("forge", [{"name": "gesperrt.jar", "url": "https://www.curseforge.com/minecraft/mc-mods/gesperrt/files/12"}, {"name": "weg", "url": "https://www.curseforge.com/minecraft/mc-mods/weg/files/14"}]))
        self.assertIn("bitte von Hand", s.log()); self.assertNotIn(CF_SCHLUESSEL, s.log())
