<h1 align="center"><img src="web/logo.svg" alt="InstanceForge" width="300"></h1>

*[English](README.md)*

Ein offenes Web-Panel für eigene Spielserver: Minecraft und über 100 Steam-Spiele. Jeder Server läuft in einem eigenen Container.

> **Früher Stand.** Das Panel funktioniert, ist aber jung und wurde noch nicht unabhängig auf Sicherheitslücken geprüft. Stell es nicht offen ins Internet und behalte eigene Backups.

![Übersicht](docs/images/overview.de.png)

## Warum es InstanceForge gibt
Wir sind ein paar Freunde und haben lange nach einem Ort gesucht, an dem mehrere Spielserver gleichzeitig laufen, ohne dafür zu bezahlen. Gefunden haben wir keinen, der uns gefiel, also bauen wir ihn selbst.

Der Name sagt, worum es geht: Hier schmiedest du dir deine Server selbst, und jeder läuft als eigene Instanz in seinem Container. Mit Minecraft Forge und CurseForge hat das Projekt nichts zu tun, es unterstützt sie nur.

## Was es kann
- **Minecraft**: Paper, Vanilla, Fabric, Forge und NeoForge, Bedrock Edition und als Experiment [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin). Mods, Plugins und Modpacks von Modrinth suchen und installieren, Modpacks mit eigenem API-Schlüssel auch von CurseForge. Modpacks gehen außerdem per Link, als Datei oder als fertiges Server-Pack.
- **Steam-Spiele**: laden, aktualisieren und starten, mit eigenen Einstellungen je Spiel statt Config-Dateien von Hand.
- **Mods für Steam-Spiele**: Garry's Mod, Project Zomboid, ARK, Arma 3 und DayZ (Workshop), Valheim (Thunderstore), Rust (uMod).
- **Betrieb**: Konsole, Auslastung, Grenze für den Speicherplatz je Server, Dateimanager, Backups von Hand und nach Zeitplan mit Obergrenze, Whitelist und Bannlisten.
- **Mehrere Benutzer**: Rechte je Benutzer und Server, Zwei-Faktor-Anmeldung, dazu ein Protokoll, wer was gemacht hat.
- **Oberfläche**: Deutsch, Englisch, Französisch, Spanisch, Polnisch und Türkisch, mehrere Farben, auch am Handy.

![Mods für Rust](docs/images/mods.de.png)

## Installieren
Du brauchst einen Rechner oder eine VM mit Linux (Intel oder AMD, 64 Bit) und mindestens 6 GB freien Platz, dazu den Platz für deine Spiele.

| Komplett getestet | |
|---|---|
| Debian | 12, 13 |
| Ubuntu | 22.04, 24.04, 26.04 |
| Fedora | 45 |
| AlmaLinux | 9, 10 |
| openSUSE Leap | 16, vorher `sudo zypper install grub2-compat-ia32` und neu starten: SteamCMD braucht 32-Bit-Programme |
| Arch Linux | Stand Dezember 2026, vorher das System aktualisieren |

Verwandte Systeme wie Linux Mint, Rocky Linux oder Manjaro sollten genauso gehen, sind aber nicht ausprobiert. Nötig sind systemd und glibc ab 2.31. Nicht möglich: ARM (Raspberry Pi) und Alpine.

```bash
curl -fsSL https://github.com/Limplom/instanceforge/releases/latest/download/install.sh | sudo bash
```

Das richtet Docker ein, falls es fehlt, baut die Images für die Spielserver und startet das Panel als Dienst, der nach einem Neustart von selbst wieder da ist. Am Ende stehen Adresse und Passwort im Terminal. Im Heimnetz ist das Panel für alle Geräte erreichbar, auf einem Server mit öffentlicher Adresse nur über einen SSH-Tunnel.

**Von außen erreichbar machen:** im Panel unter **Einstellungen**, **Zugriff von außen** einen Namen eintragen, der auf deine öffentliche Adresse zeigt. Auf einem Server ohne Heimnetz geht das auch gleich bei der Installation: `… | sudo bash -s -- --domain panel.example.org`

Dazu kommt [Caddy](https://caddyserver.com) auf den Rechner, holt ein HTTPS-Zertifikat von Let's Encrypt und erneuert es von selbst. Zu Hause brauchst du außerdem:
- einen Namen. Ohne eigene Domain und ohne feste Adresse reicht ein DynDNS-Dienst, viele Router haben das eingebaut.
- im Router eine Freigabe der Ports **80 und 443 (TCP)** auf diesen Rechner, für Mitspieler auch die Ports der Spielserver. Port 8080 bleibt zu.
- eine eigene öffentliche IPv4-Adresse. Bei manchen Anschlüssen (DS-Lite, CGNAT) fehlt sie, dort hilft nur ein VPN oder ein gemieteter Server.

**Aktualisieren:** denselben Befehl noch einmal ausführen, er holt immer das neueste [Release](https://github.com/Limplom/instanceforge/releases). Von selbst aktualisiert sich das Panel nicht, es fragt aber einmal am Tag bei GitHub nach und zeigt Admins unten im Menü, wenn es eine neuere Version gibt. Zum Abschalten `INSTANCEFORGE_UPDATE_CHECK=off` in `/etc/instanceforge.env` eintragen. Laufende Server bleiben an. Startet die neue Version nicht, kommt die alte samt Datenbank zurück.

**Entfernen:** `curl -fsSL … | sudo bash -s -- --remove`. Server, Welten und Backups bleiben in `/var/lib/instanceforge`.

**Passwort vergessen?** Direkt auf dem Rechner: `sudo instanceforge reset-password` setzt ein neues für das Hauptkonto, mit einem Namen dahinter für ein anderes. Ist auch das Handy für die Zwei-Faktor-Anmeldung weg, hänge `--remove-2fa` an.

Einstellungen stehen in `/etc/instanceforge.env`, danach `sudo systemctl restart instanceforge`. Meldungen: `journalctl -u instanceforge`.

### Selbst bauen
Zum Mitentwickeln, auf Linux (x86-64) mit [Docker](https://docs.docker.com/engine/install/), [Rust](https://rustup.rs) ab 1.93 und einem C-Compiler (`build-essential`). Dein Benutzer muss Docker benutzen dürfen.

```bash
git clone https://github.com/Limplom/instanceforge.git
cd instanceforge
for v in 17 21 25; do docker build --build-arg JAVA=$v -t instanceforge/java:$v images/java; done
docker build -t instanceforge/steam images/steam
docker build -t instanceforge/native images/native
cargo build --release
./target/release/instanceforge
```

Beim ersten Start steht das Passwort für `admin` im Terminal, nur dieses eine Mal. Danach: <http://127.0.0.1:8080>

| Variable | Bedeutung | Standard |
|---|---|---|
| `INSTANCEFORGE_LISTEN` | Adresse und Port | `127.0.0.1:8080` |
| `INSTANCEFORGE_DATA` | Ordner für Datenbank, Server und Backups | `data` im aktuellen Ordner |
| `INSTANCEFORGE_ADMIN_PASSWORD` | Passwort für `admin` beim ersten Start | wird gewürfelt |

## Sicherheit
- Von außen nur mit HTTPS, siehe oben. Hinter einem eigenen Reverse-Proxy muss dieser auf demselben Rechner laufen und `X-Forwarded-For` und `X-Forwarded-Proto` selbst setzen.
- Schalte unter **Mein Konto** die Zwei-Faktor-Anmeldung ein, zumindest für Admins. Das Passwort allein reicht dann nicht mehr. Dafür muss die Uhr des Rechners stimmen (`timedatectl`).
- Nach 10 falschen Passwörtern ist eine Adresse 15 Minuten gesperrt. Nimm trotzdem lange Passwörter, vor allem für Admins. Noch sicherer als offen im Internet ist ein VPN.
- Das Konto aus der Installation ist das Hauptkonto: Andere Admins können es nicht herabstufen, löschen, sein Passwort ändern oder seine Zwei-Faktor-Anmeldung ausschalten.
- Wer Docker benutzen darf, hat praktisch Root-Rechte auf dem Rechner. Das gilt auch für den Benutzer, unter dem das Panel läuft. Am besten bekommt es eine eigene VM.
- Spielserver führen fremden Code aus (Mods, Plugins). Sie erreichen das Internet, aber weder diesen Rechner noch dein Heimnetz noch einander. Ob das aktiv ist, zeigt **Einstellungen**, **Netzschutz**.
  Braucht ein Plugin eine Datenbank im Heimnetz oder muss ein Proxy wie Velocity einen anderen Server auf diesem Rechner erreichen, trag die Adresse mit Port in `/etc/instanceforge-lan.conf` ein, zum Beispiel `192.168.1.10:3306`. Für alles, was auf dem Rechner selbst läuft, nimm dessen Adresse im Heimnetz, nicht `127.0.0.1`.
- Für Steam-Spiele, die eine Anmeldung brauchen, nimm ein eigenes Steam-Konto nur für Server.
- Lücken bitte vertraulich melden, siehe [SECURITY.md](SECURITY.md).

## Bekannte Grenzen
- Podman ist geplant, aber noch nicht ausprobiert.
- Nicht jedes Spiel ist gleich gut geprüft. Bei den meisten wurden die Einstellungen an echten Serverdateien abgeglichen, das Beitreten mit dem Spiel aber noch nicht getestet.
- Mods für Arma 3 und DayZ gibt Steam nur Konten, die das Spiel besitzen. Mit echten Workshop-Mods ist das noch nicht getestet.
- Palworld, Rust, HumanitZ und Hurtworld speichern beim Stoppen nicht von selbst.

## Mitmachen
Wie es aufgebaut ist und wie du ein Spiel ergänzt, steht in [CONTRIBUTING.md](CONTRIBUTING.md). Ein Großteil des Codes entstand mit Hilfe von Claude (Anthropic).

## Lizenz
InstanceForge steht unter der [GNU AGPL, Version 3](LICENSE). Du darfst es benutzen, ändern und weitergeben. Wer eine geänderte Fassung weitergibt oder anderen übers Netz anbietet, muss auch deren Quellcode unter derselben Lizenz zugänglich machen.

## Rechtliches
Fremde Bestandteile stehen in [THIRD-PARTY.md](THIRD-PARTY.md). InstanceForge gehört zu keinem der genannten Spiele, Hersteller oder Dienste. Namen, Logos und Spielbilder gehören ihren Inhabern. Für Spielserver, Mods und Steam gelten deren eigene Bedingungen, bei Minecraft auch die [EULA](https://www.minecraft.net/eula).
