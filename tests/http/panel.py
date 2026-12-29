"""Startet ein Panel in einem eigenen Ordner und spricht mit ihm über HTTP."""
import base64, hashlib, hmac, http.client, json, os, random, shutil, signal, socket, subprocess, time, unittest, urllib.parse, uuid

HIER = os.path.dirname(os.path.abspath(__file__))
WURZEL = os.path.dirname(os.path.dirname(HIER))
ADMIN_PASSWORT = "admin-testpasswort"


class FehltNoch(unittest.SkipTest):
    """Der Endpunkt ist im geprüften Programm noch nicht vorhanden."""


class Antwort:
    def __init__(self, status, header, body):
        self.status, self.header, self.body = status, header, body
        try: self.json = json.loads(body)
        except ValueError: self.json = None
    def __getitem__(self, k): return self.json[k]
    @property
    def fehler(self): return self.json.get("error", "") if isinstance(self.json, dict) else ""
    def __repr__(self): return f"<{self.status} {self.body[:600].decode('utf-8', 'replace')}>"


class Client:
    """Ein Browser mit eigenem Cookie. Pfade gehen unverändert auf die Leitung, auch mit .. darin."""
    def __init__(self, panel):
        self.panel, self.cookies, self.name, self.passwort = panel, {}, None, None
        self.set_cookie, self.schluessel = "", ""
        # Jeder Browser hat eine eigene Adresse, sonst sperrt das Panel nach den falschen Anmeldungen alle Tests aus
        self.adresse = f"2001:db8:{random.randrange(65536):x}:{random.randrange(65536):x}::1"

    def anfrage(self, methode, pfad, body=None, header=None, roh=False, x_panel=True, timeout=60):
        h = {"Cookie": "; ".join(f"{k}={v}" for k, v in self.cookies.items())} if self.cookies else {}
        h["X-Forwarded-For"] = self.adresse
        if self.schluessel: h["X-Key"] = self.schluessel
        if methode != "GET" and x_panel: h["X-Panel"] = "1"
        if body is not None and not isinstance(body, bytes):
            body, h["Content-Type"] = json.dumps(body).encode(), "application/json"
        c = http.client.HTTPConnection("127.0.0.1", self.panel.port, timeout=timeout)
        try:
            c.request(methode, pfad, body, h | (header or {}))
            r = c.getresponse()
            a = Antwort(r.status, r.headers, r.read())
        finally: c.close()
        for x in r.headers.get_all("Set-Cookie") or []:
            self.set_cookie = x
            k, v = x.split(";")[0].split("=", 1)
            if v.strip('"') and "max-age=0" not in x.lower(): self.cookies[k.strip()] = v
            else: self.cookies.pop(k.strip(), None)
        if pfad == "/api/login" and a.status == 200: self.schluessel = a.json.get("key", "")  # fehlt, solange ein Code nötig ist
        # Eigene Fehler des Panels haben immer {"error": …}. Eine leere 404 oder 405 kommt vom Rahmenwerk: den Weg gibt es nicht.
        if not roh and (a.status == 501 or a.status in (404, 405) and not a.fehler):
            raise FehltNoch(f"{methode} {self.panel.muster(pfad)}")
        return a

    def get(self, pfad, **k): return self.anfrage("GET", pfad, **k)
    def post(self, pfad, body=None, **k): return self.anfrage("POST", pfad, {} if body is None else body, **k)

    def hochladen(self, pfad, name, daten, **felder):
        g = uuid.uuid4().hex
        teile = [f'--{g}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in felder.items()]
        teile.append(f'--{g}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\nContent-Type: application/octet-stream\r\n\r\n'.encode() + daten + b"\r\n")
        return self.anfrage("POST", pfad, b"".join(teile) + f"--{g}--\r\n".encode(), {"Content-Type": f"multipart/form-data; boundary={g}"})

    def anmelden(self, name, passwort, code=""):
        self.name, self.passwort = name, passwort
        return self.post("/api/login", {"name": name, "password": passwort, "code": code})


def app_code(schluessel, versatz=0):
    """Was eine App zu diesem Schlüssel zeigt (RFC 6238), auf Wunsch einige Zeitschritte daneben."""
    schluessel = schluessel.replace(" ", "")
    mac = hmac.new(base64.b32decode(schluessel), (int(time.time()) // 30 + versatz).to_bytes(8, "big"), hashlib.sha1).digest()
    ab = mac[-1] & 15
    return f"{(int.from_bytes(mac[ab:ab + 4], 'big') & 0x7fffffff) % 1000000:06}"


def frei(port):
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try: s.bind(("127.0.0.1", port))
        except OSError: return False
        return True


class Panel:
    """opt: ordner, zert, panelports, spielports, programm, name"""
    def __init__(self, opt, quelle):
        self.opt, self.quelle, self.prozess = opt, quelle, None
        self.daten, self.logdatei = opt["ordner"] + "/daten", opt["ordner"] + "/panel.log"
        os.makedirs(self.daten)
        kandidaten, self.spielports = opt["panelports"], opt["spielports"]
        self.umgebung = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
        if quelle:
            proxy = f"http://127.0.0.1:{quelle.port}"
            self.umgebung |= {"SSL_CERT_FILE": opt["zert"] + "/ca.pem", "HTTPS_PROXY": proxy, "https_proxy": proxy, "HTTP_PROXY": proxy, "http_proxy": proxy}
        self.vorbereiten()
        for self.port in kandidaten:
            if frei(self.port) and self.versuch(): return
        self.beenden()
        raise RuntimeError(f"Panel startet nicht, siehe {self.logdatei}:\n{self.logtext()[-1500:]}")

    def muster(self, pfad):
        t = pfad.split("?")[0].split("/")
        if t[1:3] == ["api", "servers"] and len(t) > 3: t[3] = "{n}"
        if t[1:3] == ["api", "versions"]: t[3] = "{kind}"
        if len(t) > 5: t[5] = "{file}"
        return "/".join(t)

    def logtext(self):
        try:
            with open(self.logdatei, errors="replace") as f: return f.read()
        except OSError: return ""

    def vorbereiten(self):
        os.makedirs(self.daten + "/img")
        with open(self.daten + "/img/probe.png", "wb") as f: f.write(b"\x89PNG\r\n\x1a\nprobe")
        # SteamCMD liegt im Image. Immer setzen, damit die Tests nie beim echten Steam landen
        self.umgebung["INSTANCEFORGE_STEAM_IMAGE"] = self.opt["steam_image"]
        self.umgebung["INSTANCEFORGE_GAMES"] = HIER + "/nachbau/spiele"

    def versuch(self):
        env = self.umgebung | {"INSTANCEFORGE_DATA": self.daten, "INSTANCEFORGE_LISTEN": f"127.0.0.1:{self.port}", "INSTANCEFORGE_ADMIN_PASSWORD": ADMIN_PASSWORT}
        with open(self.logdatei, "a") as log: self.prozess = subprocess.Popen([self.opt["programm"]], env=env, cwd=self.opt["ordner"], stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        ende = time.time() + 15
        while time.time() < ende and self.laeuft():
            try:
                if Client(self).get("/", roh=True).status == 200:
                    time.sleep(.3)  # hat ein anderer den Port, beendet sich unseres in dieser Zeit
                    return self.laeuft() or self.beenden()
            except OSError: time.sleep(.05)
        self.beenden()
        return False

    def laeuft(self):
        return self.prozess is not None and self.prozess.poll() is None

    def beenden(self):
        if self.prozess and self.prozess.poll() is None:
            self.prozess.terminate()
            try: self.prozess.wait(15)
            except subprocess.TimeoutExpired: pass
        if self.prozess:
            try: os.killpg(self.prozess.pid, signal.SIGKILL)
            except ProcessLookupError: pass
        self.prozess = None
        container_entfernen(self.daten)
        netz_entfernen(self.daten)

    def spielport(self):
        random.shuffle(self.spielports)
        return next(p for p in self.spielports if frei(p))


def container_entfernen(ordner):
    """Liegen gebliebene Container dieses Testlaufs entfernen: nur solche, die etwas aus unserem Ordner einhängen."""
    if not shutil.which("docker"): return
    ids = subprocess.run(["docker", "ps", "-aq"], capture_output=True, text=True).stdout.split()
    if not ids: return
    r = subprocess.run(["docker", "inspect", *ids], capture_output=True, text=True)
    try: alle = json.loads(r.stdout)
    except ValueError: return
    for c in alle:
        if any(m.get("Source", "").startswith(ordner + "/") for m in c.get("Mounts") or []):
            subprocess.run(["docker", "rm", "-f", c["Id"]], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def netz_entfernen(ordner):
    """Jedes Panel legt ein eigenes Docker-Netz an, und Docker hat nur Platz für rund 30."""
    try:
        with open(ordner + "/instance") as f: name = f.read().strip()
    except OSError: return
    if name and shutil.which("docker"): subprocess.run(["docker", "network", "rm", name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
