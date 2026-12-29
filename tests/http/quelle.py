"""Nachgebaute Gegenstellen (PaperMC, Mojang, Fabric, Forge, NeoForge, Modrinth, CurseForge).

Das Panel erreicht sie über einen Proxy (HTTPS_PROXY), dessen Zertifikate von einer eigens erzeugten
Test-Zertifizierungsstelle stammen (SSL_CERT_FILE). So bleiben Python- und Rust-Fassung unverändert,
und kein schneller Test spricht mit dem Internet. Unbekannte Rechner sind nicht erreichbar.
"""
import functools, hashlib, http.server, io, json, os, re, ssl, subprocess, threading, urllib.parse, zipfile

HIER = os.path.dirname(os.path.abspath(__file__))
SPIELE = ["26.4.1", "1.21.11", "1.21.1", "1.20.4", "1.20.1", "1.18.2"]  # was die Versionslisten zeigen sollen
ALT = ["1.17.1", "1.16.5"]
CF_SCHLUESSEL = "cf-test-schluessel-123"
SPIELER = {"notch": "Notch", "jeb_": "jeb_", "dinnerbone": "Dinnerbone", "grumm": "Grumm"}
HOSTS = ["fill.papermc.io", "fill-data.papermc.io", "api.papermc.io", "meta.fabricmc.net", "piston-meta.mojang.com", "launchermeta.mojang.com", "piston-data.mojang.com",
         "files.minecraftforge.net", "maven.minecraftforge.net", "maven.neoforged.net", "api.mojang.com", "api.minecraftservices.com", "api.modrinth.com", "cdn.modrinth.com",
         "api.curseforge.com", "edge.forgecdn.net", "mediafilez.forgecdn.net", "github.com", "api.github.com", "pack.test", "boese.test"]


def zertifikate(ordner):
    """Test-Zertifizierungsstelle und ein Zertifikat für alle nachgebauten Rechner anlegen."""
    def ssl_(*a): subprocess.run(["openssl", *a], cwd=ordner, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    ssl_("req", "-x509", *ec, "-keyout", "ca.key", "-out", "ca.pem", "-days", "30", "-subj", "/CN=InstanceForge Tests",
         "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    ssl_("req", *ec, "-keyout", "host.key", "-out", "host.csr", "-subj", "/CN=gegenstelle.test")
    with open(ordner + "/host.ext", "w") as f:
        f.write("basicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=" + ",".join("DNS:" + h for h in HOSTS))
    ssl_("x509", "-req", "-in", "host.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "30", "-extfile", "host.ext", "-out", "host.pem")


def packe(dateien):
    """ZIP aus {Name: str, bytes oder JSON-Wert}."""
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w") as z:
        for k, v in dateien.items(): z.writestr(k, v if isinstance(v, (str, bytes)) else json.dumps(v))
    return b.getvalue()


# Einmal je Version: Im ZIP steht die Uhrzeit, sonst passt die Prüfsumme aus einer späteren Anfrage nicht
@functools.lru_cache(None)
def server_jar(version, installer=""):
    with open(HIER + "/nachbau/Nachbau.class", "rb") as f: klasse = f.read()
    return packe({"META-INF/MANIFEST.MF": "Manifest-Version: 1.0\nMain-Class: Nachbau\n\n", "Nachbau.class": klasse, "version.json": {"id": version}, "installer.txt": installer})


def sha(algo, data): return hashlib.new(algo, data).hexdigest()


class Quelle:
    def __init__(self, zert):
        self.aufrufe = []   # (Methode, URL) aller Anfragen des Panels
        self.dateien = {}   # URL -> bytes oder (Status, Header, bytes)
        self.projekte = {}  # Modrinth
        self.cf_mods, self.cf_dateien = {}, {}
        for i in range(30): self.projekt(f"FUELL{i:03}", f"Füllmod {i:02}", loader=["fabric"], spiele=SPIELE)
        quelle = self
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(zert + "/host.pem", zert + "/host.key")

        class Anfrage(http.server.BaseHTTPRequestHandler):
            protocol_version, basis = "HTTP/1.1", ""
            def log_message(self, *a): pass
            def do_CONNECT(self):
                host, port = self.path.rsplit(":", 1)
                if host not in HOSTS or port != "443":
                    quelle.aufrufe.append(("CONNECT", self.path))
                    return self.send_error(502)
                self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
                self.basis = "https://" + host
                self.connection = ctx.wrap_socket(self.connection, server_side=True)
                self.rfile, self.wfile = self.connection.makefile("rb"), self.connection.makefile("wb", buffering=0)
                self.close_connection = False
            def antworte(self):
                url = self.basis + self.path
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                quelle.aufrufe.append((self.command, url))
                try: res = quelle.antwort(self.command, url, self.headers, body)
                except (KeyError, IndexError, StopIteration, TypeError): res = None
                if res is None: res = (404, {}, b'{"error":"not found"}')
                elif isinstance(res, bytes): res = (200, {"Content-Type": "application/octet-stream"}, res)
                elif not isinstance(res, tuple): res = (200, {"Content-Type": "application/json"}, json.dumps(res).encode())
                self.send_response(res[0])
                for k, v in res[1].items(): self.send_header(k, v)
                self.send_header("Content-Length", str(len(res[2])))
                self.end_headers()
                if self.command != "HEAD": self.wfile.write(res[2])
            do_GET = do_POST = do_HEAD = antworte

        class Server(http.server.ThreadingHTTPServer):
            daemon_threads = True
            def handle_error(self, *a): pass  # abgebrochene Verbindungen sind hier normal
        self.server = Server(("127.0.0.1", 0), Anfrage)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def datei(self, url, data):
        self.dateien[url] = data
        return url

    def projekt(self, pid, titel, art="mod", loader=("fabric",), spiele=("26.4.1",), server="required", fassungen=None, client="optional"):
        """Modrinth-Projekt anlegen. fassungen: Liste von dict(nummer, dateiname, daten, typ, braucht)."""
        slug = titel.lower().replace(" ", "-")
        versionen = []
        for f in fassungen or [{"daten": titel.encode()}]:
            name, daten = f.get("dateiname", slug + ".jar"), f["daten"]
            url = self.datei(f"https://cdn.modrinth.com/data/{pid}/versions/{len(versionen)}/{urllib.parse.quote(name)}", daten)
            versionen.append({"id": f"{pid}v{len(versionen)}", "project_id": pid, "version_number": f.get("nummer", "1.0"), "version_type": f.get("typ", "release"),
                "loaders": list(f.get("loader", loader)), "game_versions": list(f.get("spiele", spiele)), "date_published": "2026-01-01T00:00:00Z",
                "dependencies": [{"project_id": x, "version_id": None, "dependency_type": "required"} for x in f.get("braucht", ())]
                    + [{"project_id": x, "version_id": None, "dependency_type": "optional"} for x in f.get("wahlweise", ())],
                "files": [{"primary": True, "filename": name, "url": url, "size": len(daten), "hashes": {"sha1": sha("sha1", daten), "sha512": sha("sha512", daten)} | f.get("pruefsummen", {})}]})
        self.projekte[pid] = {"id": pid, "slug": slug, "title": titel, "project_type": art, "server_side": server, "client_side": client, "versions": versionen, "loader": list(loader), "spiele": list(spiele)}
        return pid

    def antwort(self, methode, url, header, body):
        ohne = url.split("?")[0]
        for x in (url, urllib.parse.unquote(url), ohne):
            if x in self.dateien: return self.dateien[x]
        u = urllib.parse.urlparse(url)
        fn = getattr(self, "h_" + re.sub(r"\W", "_", u.hostname or ""), None)
        return fn and fn(methode, urllib.parse.unquote(u.path), dict(urllib.parse.parse_qsl(u.query)), header, body)

    # ---------- Minecraft ----------
    def h_fill_papermc_io(self, m, pfad, q, h, b):
        if pfad == "/v3/projects/paper":
            gruppen = {}
            for v in ["26.5-rc-1", *SPIELE, *ALT]: gruppen.setdefault(".".join(v.split("-")[0].split(".")[:2]), []).append(v)
            return {"project": {"id": "paper", "name": "Paper"}, "versions": gruppen}
        x = re.fullmatch(r"/v3/projects/paper/versions/([^/]+)/builds(/latest)?", pfad)
        if x[1] not in SPIELE: return None
        jar = server_jar(x[1])
        build = {"id": 77, "channel": "STABLE", "downloads": {"server:default": {"name": f"paper-{x[1]}-77.jar", "size": len(jar), "checksums": {"sha256": sha("sha256", jar)},
                 "url": self.datei(f"https://fill-data.papermc.io/v1/objects/paper-{x[1]}-77.jar", jar)}}}
        return build if x[2] else [build]

    def h_piston_meta_mojang_com(self, m, pfad, q, h, b):
        if pfad.endswith("version_manifest_v2.json"):
            return {"latest": {"release": SPIELE[0]}, "versions": [{"id": "26w01a", "type": "snapshot", "url": "https://piston-meta.mojang.com/v1/26w01a.json"}]
                    + [{"id": v, "type": "release", "url": f"https://piston-meta.mojang.com/v1/{v}.json"} for v in SPIELE + ALT]}
        v = pfad.split("/")[-1].removesuffix(".json")
        jar = server_jar(v)
        return {"id": v, "downloads": {"server": {"sha1": sha("sha1", jar), "size": len(jar), "url": self.datei(f"https://piston-data.mojang.com/v1/objects/{v}/server.jar", jar)}}}
    h_launchermeta_mojang_com = h_piston_meta_mojang_com

    def h_meta_fabricmc_net(self, m, pfad, q, h, b):
        p = pfad.strip("/").split("/")
        if p == ["v2", "versions", "game"]: return [{"version": v, "stable": v != "26w01a"} for v in ["26w01a", *SPIELE, *ALT]]
        if p == ["v2", "versions", "loader"]: return [{"version": "0.21.0-beta", "stable": False}, {"version": "0.20.1", "stable": True}, {"version": "0.19.0", "stable": False}]
        if p == ["v2", "versions", "installer"]: return [{"version": "1.2.0", "stable": True}]
        if len(p) == 4: return [{"loader": {"version": "0.20.1", "stable": True}}]
        if p[-2:] == ["server", "jar"] and p[5] == "1.2.0": return server_jar(p[3])

    def h_files_minecraftforge_net(self, m, pfad, q, h, b):
        return {"promos": {"26.4.1-latest": "68.0.2", "1.21.1-latest": "52.1.1", "1.20.1-recommended": "47.4.0", "1.20.1-latest": "47.4.9", "1.16.5-latest": "36.0", "1.7.10_pre4-latest": "10.12"}}

    def h_maven_minecraftforge_net(self, m, pfad, q, h, b):
        v = re.search(r"/forge/([^/]+)/forge-\1-installer\.jar(\.sha1|\.sha256)?$", pfad)
        jar = server_jar(v[1].split("-")[0], f"libraries/net/minecraftforge/forge/{v[1]}/unix_args.txt")
        return sha(v[2][1:], jar).encode() if v[2] else jar

    def h_maven_neoforged_net(self, m, pfad, q, h, b):
        if pfad.startswith("/api/maven/versions"): return {"isSnapshot": False, "versions": ["20.4.100", "21.1.9", "21.1.77", "21.1.200-beta", "21.11.3-beta", "26.4.1.5", "26.4.1.12", "0.25w14craftmine.3-beta"]}
        x = re.search(r"/neoforge/([^/]+)/neoforge-\1-installer\.jar(\.sha1|\.sha256)?$", pfad)
        a = x[1].split("-")[0].split(".")
        spiel = ".".join(a[:3]) if len(a) == 4 else f"1.{a[0]}.{a[1]}"
        jar = server_jar(spiel, f"libraries/net/neoforged/neoforge/{x[1]}/unix_args.txt")
        return sha(x[2][1:], jar).encode() if x[2] else jar

    def h_api_mojang_com(self, m, pfad, q, h, b):
        name = pfad.split("/")[-1].lower()
        if name == "kaputt": return 503, {}, b"{}"
        return {"id": sha("md5", name.encode()), "name": SPIELER[name]}
    h_api_minecraftservices_com = h_api_mojang_com

    # ---------- Modrinth ----------
    def h_api_modrinth_com(self, m, pfad, q, h, b):
        if pfad == "/v2/search":
            hits = []
            for p in self.projekte.values():
                hat = {"project_type": [p["project_type"]], "categories": p["loader"], "versions": p["spiele"], "server_side": [p["server_side"]], "client_side": [p["client_side"]]}
                if all(any(f.split(":", 1)[1] in hat[f.split(":", 1)[0]] for f in gruppe) for gruppe in json.loads(q.get("facets", "[]"))) and q.get("query", "").lower() in p["title"].lower():
                    hits.append({"project_id": p["id"], "slug": p["slug"], "title": p["title"], "description": "Beschreibung", "icon_url": None, "author": "tester", "downloads": 5,
                                 "categories": p["loader"], "server_side": p["server_side"], "client_side": p["client_side"], "project_type": p["project_type"]})
            o, n = int(q.get("offset", 0)), int(q.get("limit", 10))
            return {"hits": hits[o:o + n], "offset": o, "limit": n, "total_hits": len(hits)}
        if pfad == "/v2/version_files":
            alle = {f["hashes"]["sha1"]: v for p in self.projekte.values() for v in p["versions"] for f in v["files"]}
            return {x: alle[x] for x in json.loads(b)["hashes"] if x in alle}
        kurz = lambda p: {k: p[k] for k in ("id", "slug", "title", "server_side", "project_type")}
        if pfad == "/v2/projects": return [kurz(self.projekte[x]) for x in json.loads(q["ids"]) if x in self.projekte]
        x = re.fullmatch(r"/v2/project/([^/]+)(/version)?", pfad)
        p = next(p for p in self.projekte.values() if x[1] in (p["id"], p["slug"]))
        if not x[2]: return kurz(p)
        passt = lambda v, k, feld: k not in q or set(json.loads(q[k])) & set(v[feld])
        return [v for v in p["versions"] if passt(v, "loaders", "loaders") and passt(v, "game_versions", "game_versions")]

    # ---------- GitHub ----------
    def h_api_github_com(self, m, pfad, q, h, b): return {"tag_name": "v99.1.0"}

    # ---------- CurseForge ----------
    def cf_mod(self, mod, datei, name, klasse=6, daten=b"mod", gesperrt=False, bekannt=True):
        self.cf_mods[mod] = {"id": mod, "name": name, "classId": klasse, "slug": name.lower(), "mainFileId": datei, "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/" + name.lower()}}
        url = self.datei(f"https://edge.forgecdn.net/files/{datei}/{name}.jar", daten)
        if bekannt: self.cf_dateien[datei] = {"id": datei, "modId": mod, "fileName": name + ".jar", "downloadUrl": None if gesperrt else url, "hashes": [{"algo": 1, "value": sha("sha1", daten).upper()}, {"algo": 2, "value": "x"}]}

    def cf_paket(self, mod, datei, name, daten, spiel="1.20.1", loader=1, gesperrt=False):
        self.cf_mod(mod, datei, name, klasse=4471, daten=daten, gesperrt=gesperrt)
        self.cf_mods[mod] |= {"summary": "Beschreibung", "downloadCount": 1234, "authors": [{"name": "tester"}], "logo": None, "allowModDistribution": not gesperrt,
                              "latestFilesIndexes": [{"gameVersion": spiel, "fileId": datei, "releaseType": 1, "modLoader": loader}]}

    def h_api_curseforge_com(self, m, pfad, q, h, b):
        if h.get("x-api-key") != CF_SCHLUESSEL: return 403, {}, b"{}"
        j = json.loads(b) if b else {}
        if pfad == "/v1/games/432": return {"data": {"id": 432, "name": "Minecraft"}}
        if pfad == "/v1/mods/files": return {"data": [self.cf_dateien[x] for x in j["fileIds"] if x in self.cf_dateien]}
        if pfad == "/v1/mods": return {"data": [self.cf_mods[x] for x in j["modIds"] if x in self.cf_mods]}
        if pfad == "/v1/mods/search" and "slug" not in q:
            l = [x for x in self.cf_mods.values() if x["classId"] == int(q["classId"]) and q.get("searchFilter", "").lower() in x["name"].lower()
                 and ("gameVersion" not in q or any(f["gameVersion"] == q["gameVersion"] and str(f["modLoader"]) == q.get("modLoaderType", str(f["modLoader"])) for f in x["latestFilesIndexes"]))]
            o, n = int(q["index"]), int(q["pageSize"])
            return {"data": l[o:o + n], "pagination": {"index": o, "pageSize": n, "resultCount": len(l[o:o + n]), "totalCount": len(l)}}
        if pfad == "/v1/mods/search": return {"data": [x for x in self.cf_mods.values() if x["slug"] == q.get("slug")]}
        x = re.fullmatch(r"/v1/mods/(\d+)/files/(\d+)", pfad)
        return {"data": self.cf_dateien[int(x[2])]}
