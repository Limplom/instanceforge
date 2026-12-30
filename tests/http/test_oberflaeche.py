"""Oberfläche im echten Browser: Fremder Text bleibt Text. Braucht Playwright für Python mit Chromium, sonst wird übersprungen."""
import http.server, io, json, os, re, threading, time, unittest, zipfile
import basis
from basis import PanelTest
from panel import ADMIN_PASSWORT, Client, app_code
from quelle import CF_SCHLUESSEL
try: from playwright.sync_api import sync_playwright
except ImportError: sync_playwright = None
try: import zxingcpp, PIL.Image
except ImportError: zxingcpp = None

HTML = '<img src=x onerror=window.boese=1><script>window.boese=1</script><a href="javascript:window.boese=1">x</a>'
DREH = "\u202e"  # kehrt die Anzeige des Rests um
PIXEL = bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010806000000" "1f15c4890000000d49444154789c6360606060000000050001a5f645400000000049454e44ae426082")
BILDER = ["https://cdn.modrinth.com/a.png", "https://oxidemodusercontent.com/a.png", "https://ccdn.thunderstore.io/a.png", "https://images.steamusercontent.com/a.png",
          "https://steamuserimages-a.akamaihd.net/a.png", "https://cdn.cloudflare.steamstatic.com/a.jpg", "https://shared.akamai.steamstatic.com/a.jpg", "https://media.forgecdn.net/a.png"]


class Oberflaeche(PanelTest):
    @classmethod
    def setUpClass(cls):
        if not sync_playwright: raise unittest.SkipTest("Playwright für Python fehlt")
        cls.pw = sync_playwright().start()
        cls.addClassCleanup(cls.pw.stop)
        try: cls.browser = cls.pw.chromium.launch()
        except Exception as e: raise unittest.SkipTest(f"Chromium startet nicht: {str(e).splitlines()[0]}")
        cls.addClassCleanup(cls.browser.close)

    def seite(self, sprache="de-DE", ersatz={}, name="admin", passwort=ADMIN_PASSWORT, code=None):
        """Angemeldeter Browser. ersatz: Teil der Adresse -> Antwort als JSON. Nichts davon verlässt den Rechner."""
        c = self.browser.new_context(locale=sprache, viewport={"width": 1200, "height": 800})
        self.addCleanup(c.close)
        s = c.new_page()
        s.set_default_timeout(15000)
        s.fremd, s.fehler, s.wurzel = [], [], f"http://127.0.0.1:{basis.panel.port}"
        def weg(route):
            url = route.request.url
            for k, v in ersatz.items():
                if "/api/" in url and k in url: return route.fulfill(json=v)
            if url.startswith((s.wurzel, "data:")): return route.continue_()
            s.fremd.append((url, route.request.headers.get("referer")))
            route.fulfill(body=PIXEL, content_type="image/png")
        c.route("**/*", weg)
        c.add_init_script("window.csp=[];addEventListener('securitypolicyviolation',e=>csp.push(e.violatedDirective+' '+e.blockedURI))")
        s.on("pageerror", lambda e: s.fehler.append(str(e)))
        s.goto(s.wurzel)
        s.fill("[name=name]", name); s.fill("[name=password]", passwort); s.click("#login button")
        if code: s.fill("[name=code]", code); s.click("#login button")
        s.wait_for_selector("#app:not([hidden])")
        return s

    def geh(self, s, pfad, warte="#page > *"):
        s.evaluate("p=>{location.hash=p}", pfad)
        s.wait_for_selector(warte, state="attached")
        s.wait_for_load_state("networkidle")

    def sauber(self, s, csp=()):
        self.assertIsNone(s.evaluate("window.boese ?? null"), "fremder Code lief")
        self.assertEqual(s.evaluate("document.querySelectorAll('script:not([src=\"/app.js\"]),[onerror],a[href^=\"javascript:\"]').length"), 0, "fremdes HTML in der Seite")
        self.assertEqual((s.evaluate("csp"), s.fehler), (list(csp), []))

    def test_fremder_text_bleibt_text(self):
        """Modrinth, Dateinamen und -inhalte, Konsole, Protokoll, Gründe von Sperren: auch auf Englisch mit Übersetzung"""
        p = basis.quelle.projekt("OBERFL", HTML, spiele=["26.4.1"])
        self.addCleanup(basis.quelle.projekte.pop, p)
        s = self.server("fabric", version="26.4.1")
        with open(f"{s.ordner}/{HTML.replace('/', '')}", "w") as f: f.write(HTML)
        with open(s.ordner + "/banned-players.json", "w") as f: json.dump([{"uuid": "x", "name": HTML, "reason": HTML}], f)
        s.post("/save", {"path": HTML.replace("/", ""), "text": HTML})
        st = self.server("steam", cmd="echo '[Panel] " + HTML + "'; sleep 60")
        self.gut(st.post("/start")); st.warte_log("onerror")
        for sprache in ("de-DE", "en-US"):
            b = self.seite(sprache)
            self.geh(b, f"/server/{s.name}/mods", ".hit"); b.fill(".finder input", "onerror"); b.wait_for_selector(".hit:has-text('onerror')"); self.assertIn(HTML, b.inner_text(".hit"))
            self.geh(b, f"/server/{s.name}/dateien", ".entry"); b.click(".entry:has-text('onerror')"); self.assertEqual(b.input_value("textarea"), HTML)
            self.geh(b, f"/server/{s.name}/spieler", ".line"); self.assertIn(HTML, b.inner_text("#page"))
            self.geh(b, f"/server/{st.name}/konsole", ".console"); b.wait_for_selector(".console:has-text('onerror')")
            self.geh(b, "/einstellungen/protokoll", "tbody tr"); self.assertIn("onerror", b.inner_text("tbody"))
            self.sauber(b)

    def test_fremder_text_bei_mods_fuer_steam(self):
        lang = "W" * 300
        mod = {"id": "1", "title": HTML, "author": HTML, "url": "https://steamcommunity.com/x", "icon": BILDER[3], "version": HTML, "missing": False, "update": True, "needs": [HTML], "note": HTML, "parts": [{"id": "a", "name": HTML, "on": False}, {"id": "b", "name": lang, "on": False}]}
        treffer = {"id": "2", "title": HTML, "desc": HTML, "author": HTML, "icon": BILDER[2], "url": "https://thunderstore.io/x", "downloads": 1, "players": True}
        st = self.server("steam")
        b = self.seite(ersatz={"/addons/search": {"hits": [treffer], "total": 1, "next": None}, "/addons": {"items": [mod, mod | {"title": lang}]}, f"/{st.name}/game": {"mods": "thunderstore"}})
        self.geh(b, f"/server/{st.name}/mods", ".hit")
        self.assertIn(HTML, b.inner_text(".addon")); self.assertIn(HTML, b.inner_text(".hit"))
        b.click(".addon button"); self.assertIn(HTML, b.inner_text("#ask"))
        b.keyboard.press("Escape")
        b.locator(".addon button").nth(1).click()
        self.assertTrue(b.evaluate("(d=>d.scrollWidth<=d.clientWidth)(document.querySelector('#ask'))"), "ein langer Name schiebt die Rückfrage auseinander")
        b.keyboard.press("Escape")
        b.evaluate("async x=>(await import('/ui.js')).toast(x,true)", lang)
        self.assertLessEqual(b.evaluate("document.querySelector('.toast').getBoundingClientRect().width"), 420)
        self.assertEqual({r for _, r in b.fremd}, {None}, "fremde Rechner erfahren die Adresse des Panels")
        self.sauber(b)

    def test_richtungszeichen_sind_sichtbar(self):
        """Sonst zeigt die Liste „Pluginsj.exe“ an, wo etwas anderes liegt"""
        s = self.server("fabric", version="26.4.1")
        name = f"Bild{DREH}gnp.jar"
        with open(f"{s.ordner}/{name}", "w") as f: f.write("x")
        s.post("/save", {"path": name, "text": "y"})
        p = basis.quelle.projekt("DREH", "Mod" + DREH + "dom", spiele=["26.4.1"])
        self.addCleanup(basis.quelle.projekte.pop, p)
        b = self.seite()
        self.geh(b, f"/server/{s.name}/dateien", ".entry")
        eintrag = b.locator(".entry", has_text="gnp.jar")
        self.assertEqual(eintrag.inner_text(), "Bild\ufffdgnp.jar")
        eintrag.click(); self.assertEqual(b.input_value("textarea"), "y", "geöffnet wird trotzdem die richtige Datei")
        self.geh(b, "/einstellungen/protokoll", "tbody tr")
        self.assertNotIn(DREH, b.inner_text("tbody"))
        self.geh(b, f"/server/{s.name}/mods", ".hit"); b.fill(".finder input", DREH); b.wait_for_selector(".hit:has-text('dom')"); self.assertNotIn(DREH, b.evaluate("document.querySelector('#page').innerHTML"))

    def test_konsole_haelt_den_browser_nicht_an(self):
        """Jede Zeile mit [Panel] geht durch die Übersetzung, auch wenn ein Plugin sie schreibt"""
        st = self.server("steam", cmd="head -c 4000 /dev/zero | tr '\\0' . | sed 's/^/[Panel] /'; echo; echo fertig; sleep 60")
        self.gut(st.post("/start")); st.warte_log("fertig")
        b = self.seite("en-US")
        start = time.monotonic()
        self.geh(b, f"/server/{st.name}/konsole", ".console"); b.wait_for_selector(".console:has-text('fertig')")
        self.assertLess(time.monotonic() - start, 10)  # der Fehler von damals hielt ihn Minuten an

    def test_uebersetzung_mit_eingesetzten_werten(self):
        b = self.seite("en-US")
        tr = lambda x: b.evaluate("async x=>(await import('/i18n.js')).tr(x)", x)
        for de, en in {"Zugriff für a.b eingerichtet: Starten, Stoppen": "Access set up for a.b: Start, Stop", "02.03.2026, 14:05 Uhr": "2026-03-02, 14:05", "3 von 20 Spielern": "3 of 20 players",
                       "  Starten ": "  Start ", "Version geändert: 1 → 2 → 3": "Version changed: 1 → 2 → 3", "„$& {0} {1}“ entfernen?": None, "von  bis ": None}.items():
            if en: self.assertEqual(tr(de), en)
            else: self.assertNotIn("undefined", tr(de))
        self.assertIn("$& {0} {1}", tr("„$& {0} {1}“ entfernen?"))
        for boese in ("." * 8000 + ", ", "[Panel] " + "." * 8000, "a: " * 2700, "a: b, " * 1500 + "x", "a → " * 2500, "constructor", "__proto__"):
            ms = b.evaluate("async x=>{const{tr}=await import('/i18n.js'),t=performance.now();tr(x);return performance.now()-t}", boese)
            self.assertLess(ms, 400, boese[:20])

    def test_namen_aus_javascript(self):
        """Ein Server darf heißen wie eine eingebaute Eigenschaft, und Adressen damit führen nirgends hin"""
        for name in ("constructor", "__proto__"):
            st = self.server("steam", name=name, game="test", appid="999999")
            erwartet = self.gut(st.get("/game")).json
            b = self.seite(ersatz={f"/{name}/game": erwartet | {"mods": "thunderstore"}, "/addons/search": {"hits": [], "total": 0, "next": None}, "/addons": {"items": []}})
            self.geh(b, f"/server/{name}/mods", ".hero"); self.assertIn("Mods", b.inner_text(".tabs")); self.sauber(b)
            for ziel in (f"/{name}", f"/einstellungen/{name}"): self.geh(b, ziel); self.sauber(b)

    def test_richtlinie(self):
        """Ohne unsafe-inline und nur mit Bildern bekannter Quellen: keine Seite verstößt dagegen, der Rest wird abgewiesen"""
        s = self.server("fabric", version="26.4.1"); st = self.server("steam")
        csp = self.admin.get("/").header["content-security-policy"]
        self.assertNotIn("unsafe", csp); self.assertNotRegex(csp, r"https:(;| )")
        b = self.seite()
        for pfad in ("/", "/neu", "/konto", *("/einstellungen/" + x for x in ("benutzer", "zugriff", "netzschutz", "steam", "curseforge", "protokoll")),
                     *(f"/server/{s.name}/{x}" for x in ("konsole", "config", "spieler", "mods", "backups", "dateien", "einstellungen")), f"/server/{st.name}/einstellungen"): self.geh(b, pfad)
        self.geh(b, "/neu", ".game"); b.click(".game:has-text('Paper')"); b.wait_for_selector(".new")
        self.geh(b, "/einstellungen/benutzer", ".panel:has-text('Benutzer anlegen') form")
        self.assertEqual(b.eval_on_selector(".panel:has-text('Benutzer anlegen') form", "e=>getComputedStyle(e).marginTop"), "14px", "Abstände aus style gelten weiter")
        self.sauber(b)
        laden = "u=>new Promise(r=>{const i=new Image();i.onload=()=>r(true);i.onerror=()=>r(false);i.src=u})"
        for u in BILDER: self.assertTrue(b.evaluate(laden, u), u)
        self.sauber(b)
        for u in ("https://fremd.example/zaehler.png?wer=admin", "https://thunderstore.io.fremd.example/a.png"): self.assertFalse(b.evaluate(laden, u), u)
        self.assertFalse(any("fremd.example" in u for u, _ in b.fremd))
        self.assertEqual(b.evaluate("(()=>{const e=document.createElement('p');e.innerHTML='<b style=\"position:fixed\">x</b>';document.body.append(e);return getComputedStyle(e.firstChild).position})()"), "static")

    def test_netzschutz(self):
        """Der Stand kommt vom Hilfsdienst des Installers: aktiv, ausgefallen, ohne Installer"""
        self.assertEqual(self.admin.get("/api/netguard").json, {"available": False})
        an = {"available": True, "on": True, "error": "", "open": ["192.168.1.10:3306/tcp"], "skipped": ["4"]}
        for stand, da, weg in (
                (an, ("Aktiv", "192.168.1.10:3306/tcp", "übergangen: 4"), ("Nicht aktiv", "journalctl")),
                (an | {"skipped": ["0"]}, ("Sie muss root gehören",), ("übergangen: 0",)),
                (an | {"on": False, "error": "Der Hilfsdienst läuft nicht", "open": []}, ("Nicht aktiv", "Der Hilfsdienst läuft nicht", "journalctl", "nichts freigegeben"), ()),
                ({"available": False}, ("Nicht aktiv", "nicht mit dem Installer"), ("Ausnahmen", "journalctl"))):
            b = self.seite(ersatz={"/api/netguard": stand}); self.geh(b, "/einstellungen/netzschutz", ".panel")
            text = b.inner_text("#page")
            for x in da: self.assertIn(x, text)
            for x in weg: self.assertNotIn(x, text)
            self.sauber(b)

    def test_webseite_eines_spielservers(self):
        """Dieselbe Adresse, anderer Port: Sie bekommt das Cookie, kommt damit aber nicht ins Panel"""
        gesehen = []
        class Fremd(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                gesehen.append(self.headers.get("Cookie") or "")
                self.send_response(200); self.send_header("Content-Type", "text/html"); self.end_headers()
                self.wfile.write(b"<script>document.title=JSON.stringify(Object.keys(localStorage))</script>")
            def log_message(self, *_): pass
        fremd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fremd)
        self.addCleanup(fremd.server_close); self.addCleanup(fremd.shutdown)
        threading.Thread(target=fremd.serve_forever, daemon=True).start()
        s = self.seite()
        s.context.unroute("**/*")
        s.goto(f"http://127.0.0.1:{fremd.server_port}/")
        self.assertEqual(s.title(), "[]", "der zweite Schlüssel ist dort nicht zu sehen")
        self.assertIn("instanceforge_session=", gesehen[0])
        c = Client(basis.panel); c.cookies = dict(x.split("=", 1) for x in gesehen[0].split("; "))
        self.assertEqual(c.get("/api/me").status, 401)
        s.goto(s.wurzel); s.wait_for_selector("#app:not([hidden])")
        self.assertEqual(s.fehler, [])

    def test_reiter_ohne_java(self):
        for typ, version, spieler in (("bedrock", "1.26.71.1", True), ("pumpkin", "0.3.1", False)):
            zeile = {"name": typ, "type": typ, "game": typ, "state": "stopped", "ver": "", "version": version, "port": 1, "rights": ["console", "config", "players", "backup", "files"], "players": None}
            eintrag = self.server("vanilla").eintrag() | zeile
            spiel = {"has_config": True, "lists": [{"key": "a"}] if spieler else [], "commands": [], "notes": []}
            s = self.seite(ersatz={"/game": spiel, typ + "/log": {"log": "", "state": "stopped"}, "/api/servers": [eintrag]}); s.goto(f"{s.wurzel}/#/server/{typ}")
            s.wait_for_selector("text=Konsole")
            self.assertEqual([s.get_by_role("link", name=n, exact=True).count() for n in ("Config", "Spieler")], [1, int(spieler)], typ)

    def test_mods_nur_fuer_den_server(self):
        t = self.kennung("Haken")
        for name, client in (("Leistung", "optional"), ("Inhalt", "required")): basis.quelle.projekt(t + name, f"{t} {name}", client=client)
        s = self.seite(); srv = self.server("fabric", version="26.4.1")
        self.geh(s, f"/server/{srv.name}/mods", ".hit"); s.fill("[type=search]", t)
        s.wait_for_selector(".hits > .hit:only-child:has-text('Leistung')")
        self.assertIn("Leistung", s.inner_text(".hit"))
        s.check("input[type=checkbox]"); s.wait_for_selector(".hit:has-text('Inhalt')")
        self.assertIn("auch für alle Spieler nötig", s.inner_text(".hits"))
        if b := os.environ.get("MODBILD"): s.screenshot(path=b)
        self.sauber(s)

    def test_felder_fuer_mods_ohne_recht(self):
        """Mit Config allein sind sie sichtbar, aber gesperrt; die Rechtevergabe nennt die Folgen"""
        s = self.server("steam", game="testspiel", cmd="perl spiel.pl -name x -query 27999"); self.gut(s.post("/config", {"mods": "7", "karte": "Berg"}))
        b = self.seite(); self.geh(b, f"/server/{s.name}/config", ".settings"); self.assertTrue(b.is_enabled(".field:has-text('Mods') input")); self.assertNotIn("Gesperrt", b.inner_text("#page"))
        u = self.benutzer(server=[s]); self.zuweisen(u.name, s, rechte=("config",))
        b = self.seite(name=u.name, passwort=u.passwort); self.geh(b, f"/server/{s.name}/config", ".settings")
        self.assertTrue(b.is_disabled(".field:has-text('Gesperrt') input")); self.assertEqual(b.input_value(".field:has-text('Gesperrt') input"), "7")
        self.assertEqual(b.eval_on_selector_all(".field:has-text('Eigene Werte') select option", "l=>l.map(o=>o.value)"), ["Insel", "Berg"])
        self.assertTrue(b.is_enabled(".field:has-text('Workshop') input"))
        gesendet = []; b.on("request", lambda r: r.method == "POST" and gesendet.append(r.post_data_json))
        b.fill(".field:has-text('Servername') input", "Neu"); b.click("text=Config speichern"); b.wait_for_selector("text=Gespeichert.")
        self.assertEqual(gesendet, [{"name": "Neu"}], "nur Geändertes")
        if os.environ.get("BILDER"): b.screenshot(path=os.environ["BILDER"] + "/config.png", full_page=True)
        self.sauber(b)
        b = self.seite(); self.geh(b, f"/server/{s.name}/einstellungen", ".person"); b.click(".person summary")
        text = b.inner_text(".rights")
        for t in ("Admin-Liste", "fremde Karten laden", "Auch Passwörter"): self.assertIn(t, text)
        if os.environ.get("BILDER"): b.screenshot(path=os.environ["BILDER"] + "/rechte.png", full_page=True)
        self.sauber(b)

    def test_dateien_herunterladen(self):
        """Der Browser speichert Dateien und Ordner, statt sie anzuzeigen"""
        s = self.server("paper")
        name = "ü <b>50% #1?.html"
        s.schreib(name, HTML); os.makedirs(s.ordner + "/config/tief"); s.schreib("config/tief/a.toml", "x=1")
        b = self.seite()
        self.geh(b, f"/server/{s.name}/dateien", ".entry")
        zeile = lambda n: b.locator(".file-row", has=b.locator(f".entry:has-text({json.dumps(n)})")).get_by_text("Herunterladen")
        with b.expect_download() as d: zeile("#1?.html").click()
        with open(d.value.path(), "rb") as f: self.assertEqual(f.read(), HTML.encode())
        self.assertTrue(d.value.suggested_filename.startswith("ü ") and d.value.suggested_filename.endswith(".html"), d.value.suggested_filename)
        with b.expect_download() as d: zeile("config").click()
        self.assertEqual(d.value.suggested_filename, "config.zip")
        with zipfile.ZipFile(d.value.path()) as z: self.assertEqual((z.testzip(), z.read("config/tief/a.toml")), (None, b"x=1"))
        if os.environ.get("BILDER"): b.screenshot(path=os.environ["BILDER"] + "/dateien.png")
        # Am Handy bleibt Platz für den Namen
        b.set_viewport_size({"width": 360, "height": 740})
        self.assertGreater(b.locator(".file-row .entry").first.bounding_box()["width"], 200)
        self.assertLessEqual(b.evaluate("document.documentElement.scrollWidth"), 360)
        if os.environ.get("BILDER"): b.screenshot(path=os.environ["BILDER"] + "/dateien-handy.png")
        b.set_viewport_size({"width": 1200, "height": 800})
        b.click(".entry:has-text('#1?.html')"); b.wait_for_selector("textarea")
        with b.expect_download() as d: b.locator(".actions").get_by_text("Herunterladen").click()
        # Schon gelöscht: Meldung in der Oberfläche statt einer nackten Fehlerseite
        self.geh(b, f"/server/{s.name}/konsole"); self.geh(b, f"/server/{s.name}/dateien", ".entry")
        os.remove(s.ordner + "/" + name); zeile("#1?.html").click()
        b.wait_for_selector("text=Datei nicht gefunden")
        self.assertEqual(b.evaluate("location.pathname"), "/")
        self.sauber(b)

    def test_backup_herunterladen(self):
        srv = self.server("vanilla")
        self.gut(self.admin.hochladen(srv.pfad + "/upload", "welt.txt", b"x")); self.gut(srv.post("/backups", {"do": "settings", "path": "", "src": "welt.txt"}))
        self.assertTrue(srv.backup({"do": "run"})["ok"])
        s = self.seite(); s.goto(f"{s.wurzel}/#/server/{srv.name}/backups")
        with s.expect_download() as d: s.get_by_role("button", name="Herunterladen").first.click()
        self.assertTrue(d.value.suggested_filename.endswith(".tar.gz")); self.assertGreater(os.path.getsize(d.value.path()), 0)

    def test_curseforge_schluessel(self):
        """Hinterlegt: Statt des leeren Felds steht da, welcher Schlüssel es ist"""
        a = self.benutzer("admin")
        s = self.seite(name=a.name, passwort=a.passwort)
        self.geh(s, "/einstellungen/curseforge", "input[type=password]")
        s.fill("#page input[type=password]", CF_SCHLUESSEL); s.click("#page form button")
        s.wait_for_selector(f"text=API-Schlüssel hinterlegt, er endet auf {CF_SCHLUESSEL[-4:]}")
        s.reload(); s.wait_for_selector("text=er endet auf")
        self.assertEqual(s.locator("#page input").count(), 0)
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/curseforge.png")
        s.click("#page button:has-text('Entfernen')"); s.click("dialog button:has-text('Entfernen')")
        s.wait_for_selector("text=Noch kein Schlüssel hinterlegt."); s.wait_for_selector("#page input[type=password]")
        self.sauber(s)

    def test_version(self):
        """Steht unten im Menü, auch auf dem Handy"""
        s = self.seite(); v = s.locator("#side .version")
        self.assertEqual(v.inner_text(), "Version " + self.admin.get("/api/me")["version"]); self.assertTrue(v.is_visible())
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/version.png")
        s.set_viewport_size({"width": 390, "height": 800}); s.click("#burger"); v.scroll_into_view_if_needed(); self.assertTrue(v.is_visible())
        self.sauber(s)

    def test_logo(self):
        """Menü, Kopfzeile auf dem Handy, Anmeldeseite und Browser-Tab zeigen das Logo wirklich an"""
        s = self.seite(); bild = os.environ.get("BILDER")
        def da(wo): s.wait_for_selector(wo); self.assertTrue(s.eval_on_selector(wo, "async e => { await e.decode(); return e.naturalWidth > 0 && e.alt == 'InstanceForge' }"), wo)
        da("#side .brand img")
        if bild: s.screenshot(path=bild + "/logo-menue.png")
        self.assertEqual(self.admin.get(s.get_attribute("link[rel=icon]", "href"), roh=True).header["content-type"], "image/svg+xml")
        s.set_viewport_size({"width": 390, "height": 800}); da("#bar img")
        if bild: s.screenshot(path=bild + "/logo-handy.png")
        s.click("#burger"); s.click("#side button:has-text('Abmelden')"); s.wait_for_selector("#login:visible"); da("#login img")
        if bild: s.screenshot(path=bild + "/logo-anmelden-handy.png"); s.set_viewport_size({"width": 1280, "height": 800}); s.screenshot(path=bild + "/logo-anmelden.png")

    def test_neue_version(self):
        """Admins sehen den Hinweis mit dem Befehl, andere nicht"""
        s = self.seite(); s.click("#side .update:has-text('Version 99.1.0 verfügbar')")
        self.assertIn("releases/latest/download/install.sh | sudo bash", s.locator("dialog input").input_value())
        self.assertTrue(s.locator("dialog a").get_attribute("href").endswith("/releases/tag/v99.1.0"))
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/update.png")
        s.click("dialog button:has-text('Schließen')"); self.sauber(s)
        u = self.benutzer("user"); s = self.seite(name=u.name, passwort=u.passwort)
        s.wait_for_selector("#side .version"); s.wait_for_load_state("networkidle"); self.assertEqual(s.locator("#side .update").count(), 0)

    def test_server_loeschen(self):
        """Erst der eingetippte Name gibt den Knopf frei, auch die Eingabetaste umgeht das nicht"""
        srv = self.server("vanilla"); s = self.seite()
        auf = lambda: s.click("#page button:text-is('Server löschen')")
        da = lambda: srv.name in [x["name"] for x in self.gut(self.admin.get("/api/servers")).json]
        self.geh(s, f"/server/{srv.name}/einstellungen", "text=Löscht den Server samt Welt"); auf()
        knopf = s.locator("dialog button.danger"); self.assertTrue(knopf.is_disabled())
        s.fill("dialog input", srv.name[:-1]); s.press("dialog input", "Enter"); self.assertTrue(knopf.is_disabled())
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/loeschen.png")
        s.click("dialog button:has-text('Abbrechen')"); self.assertTrue(da()); auf()
        self.assertTrue(knopf.is_disabled()); s.fill("dialog input", srv.name); knopf.click()
        s.wait_for_selector("h1:text-is('Server')"); self.assertFalse(da())
        self.sauber(s)

    def test_modpack_bild(self):
        """Mehrere Loader: Das Bild zeigt den, der wirklich installiert wird. RAM ist leer und Pflicht"""
        t = self.kennung("Mehrere")
        p = basis.quelle.projekt(t.upper(), t, "modpack", ["forge", "neoforge"], ["1.21.1"], fassungen=[{"nummer": "1", "loader": ["neoforge"], "daten": b"x", "dateiname": "a.mrpack"}])
        self.addCleanup(basis.quelle.projekte.pop, p)
        s = self.seite(); self.geh(s, "/neu", ".game"); s.click(".tabs button:has-text('Minecraft-Modpacks')")
        s.fill("input[type=search]", t); s.wait_for_selector("text=1 Modpacks auf Modrinth"); s.click(".hit button")
        s.wait_for_selector(".new .cover img"); s.wait_for_load_state("networkidle")
        self.assertEqual(s.locator(".new .cover img").get_attribute("src"), s.evaluate("async()=>(await import('/games.js')).art('neoforge')"))
        ram = s.get_by_label("RAM in GB"); self.assertEqual(ram.input_value(), "")
        s.check(".new input[type=checkbox]"); s.click("button:has-text('Server erstellen')")
        self.assertTrue(ram.evaluate("e=>e.validity.valueMissing")); self.assertIn("/neu", s.url)
        self.sauber(s)

    def test_curseforge_suche(self):
        """Quelle wechseln: ohne Schlüssel ein Hinweis, mit Schlüssel Treffer bis zur Einrichtung"""
        a, t = self.benutzer("admin"), self.kennung("Cfs").lower()
        manifest = {"name": "Himmel", "version": "1", "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.4.0", "primary": True}]}, "files": [], "overrides": "overrides"}
        z = io.BytesIO()
        with zipfile.ZipFile(z, "w") as f: f.writestr("manifest.json", json.dumps(manifest)); f.writestr("overrides/mods/a.jar", "x")
        basis.quelle.cf_paket(8001, 8101, t + "-gut", z.getvalue()); basis.quelle.cf_paket(8002, 8102, t + "-zu", b"x", gesperrt=True)
        s = self.seite(name=a.name, passwort=a.passwort)
        def auf():
            self.geh(s, "/neu", ".game"); s.click(".tabs button:has-text('Minecraft-Modpacks')"); s.click(".sources button:has-text('CurseForge')")
        auf(); s.wait_for_selector("text=Für die Suche bei CurseForge brauchst du")
        self.gut(a.post("/api/curseforge", {"key": CF_SCHLUESSEL}))
        self.geh(s, "/konto"); auf()
        s.fill("input[type=search]", t); s.wait_for_selector("text=2 Modpacks auf CurseForge")
        self.assertEqual(s.locator(".hit button").count(), 1); self.assertEqual(s.locator(".hit .need").count(), 1)
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/cf-suche.png")
        s.click(".hit button"); s.wait_for_selector("h1:has-text('Himmel')"); s.wait_for_selector("text=Das Modpack nutzt Forge für Minecraft 1.20.1.")
        s.wait_for_load_state("networkidle"); bild = s.locator(".new .cover img").get_attribute("src")
        self.assertEqual(bild, s.evaluate("async()=>(await import('/games.js')).art('forge')"))  # nicht das von Fabric
        if os.environ.get("BILDER"): s.screenshot(path=os.environ["BILDER"] + "/cf-setup.png")
        srv = self.server("forge", version="1.20.1")
        self.geh(s, f"/server/{srv.name}/mods", ".tabs"); s.click("#page button:text-is('Modpacks')")
        s.fill("input[type=search]", t); s.wait_for_selector("text=2 Modpacks für Forge 1.20.1")
        s.click(".hit button"); s.wait_for_selector("dialog:has-text('Himmel')"); s.click("dialog button:has-text('Abbrechen')")
        s.click(".sources button:has-text('Modrinth')"); s.wait_for_selector("text=Nichts Passendes gefunden.")
        self.sauber(s)

    def test_zwei_faktor(self):
        """Einschalten, abmelden, mit Code und Notfallcode anmelden, ausschalten"""
        u = self.benutzer("admin", anmelden=False)
        s = self.seite(name=u.name, passwort=u.passwort)
        self.geh(s, "/konto", "text=Zwei-Faktor-Anmeldung")
        teil = s.locator("section.panel", has=s.get_by_role("heading", name="Zwei-Faktor-Anmeldung"))
        bild = lambda n: (o := os.environ.get("BILDER")) and s.screenshot(path=f"{o}/{n}.png", full_page=True)
        bild("aus")
        teil.locator("input").fill(u.passwort); teil.get_by_role("button", name="Einrichten").click()
        schluessel = teil.locator(".key").inner_text()
        bild("einrichten")
        if zxingcpp:  # unabhängig zurückgelesen, so wie der Browser ihn zeichnet
            gelesen = zxingcpp.read_barcodes(PIL.Image.open(io.BytesIO(teil.locator("svg.qr").screenshot())))
            self.assertEqual([x.text for x in gelesen], [f"otpauth://totp/InstanceForge:{u.name}?secret={schluessel.replace(' ', '')}&issuer=InstanceForge"])
        teil.get_by_label("Code aus der App").fill("12"); teil.get_by_role("button", name="Einschalten").click()
        s.wait_for_selector(".toast:has-text('falsch oder abgelaufen')")
        teil.get_by_label("Code aus der App").fill(app_code(schluessel, -1)); teil.get_by_role("button", name="Einschalten").click()
        codes = teil.locator(".codes").inner_text().split()
        self.assertEqual(len(codes), 10)
        bild("codes")
        with s.expect_download() as d: teil.get_by_role("button", name="Als Datei speichern").click()
        with open(d.value.path()) as f: self.assertEqual(f.read().split(), codes)
        teil.get_by_role("button", name="Ich habe sie gesichert").click()
        teil.get_by_text("Noch 10 Notfallcodes übrig.").wait_for()
        bild("an")

        def anmelden(code, uhr=0):
            s.get_by_role("button", name="Abmelden").click(); s.wait_for_selector("#login:not([hidden])")
            self.assertFalse(s.locator("[name=code]").is_visible())
            s.fill("[name=name]", u.name); s.fill("[name=password]", u.passwort); s.click("#login button")
            s.wait_for_selector("[name=code]"); self.assertTrue(s.evaluate("document.activeElement.name=='code'"))
            if uhr: s.evaluate("ms=>{const f=Date.now;Date.now=()=>f()+ms}", uhr)
            s.keyboard.type("abc"); s.keyboard.press("Enter"); s.wait_for_selector("#login .error:not([hidden])")
            fehler = s.inner_text("#login .error"); bild(f"anmelden{uhr}")
            s.keyboard.type(code); s.keyboard.press("Enter"); s.wait_for_selector("#app:not([hidden])")
            return fehler
        self.assertEqual(anmelden(app_code(schluessel)), "Der Code ist falsch oder abgelaufen.")
        self.assertIn("Die Uhren gehen auseinander", anmelden(codes[0].lower(), 600000))
        self.geh(s, "/konto", "text=Noch 9 Notfallcodes übrig.")
        chef = self.seite()
        self.geh(chef, "/einstellungen/benutzer", ".tag.on")
        if o := os.environ.get("BILDER"): chef.screenshot(path=o + "/benutzer.png")
        chef.get_by_role("button", name="Zwei-Faktor ausschalten").click(); self.assertIn(u.name, chef.inner_text("#ask")); chef.keyboard.press("Escape")

        teil.get_by_label("Passwort").fill(u.passwort); teil.locator("input").nth(1).fill(app_code(schluessel, 1)); teil.get_by_role("button", name="Neue Notfallcodes").click()
        neu = teil.locator(".codes").inner_text().split(); self.assertFalse(set(neu) & set(codes))
        teil.get_by_role("button", name="Ich habe sie gesichert").click()
        teil.get_by_label("Passwort").fill(u.passwort); teil.locator("input").nth(1).fill(neu[0]); teil.get_by_role("button", name="Ausschalten").click()
        s.locator("#ask").get_by_role("button", name="Ausschalten").click()
        teil.get_by_role("button", name="Einrichten").wait_for()
        self.seite(name=u.name, passwort=u.passwort)
        self.sauber(s); self.sauber(chef)
