# InstanceForge: Spielserver-Container auf Proxmox

Stand: 24.12.2026. Reine Recherche: **Nichts davon wurde auf einem Proxmox-System ausprobiert.**

Kennzeichnung: **[B]** belegt (offizielle Doku, Quelltext, Paketarchiv, Entwickleraussage) · **[N]** Berichte von Nutzern · **[V]** eigene Vermutung oder Schlussfolgerung

---

## 1. Empfehlung

**Eine eigene VM mit Debian 13, darin Panel und Podman ohne Root. Jeder Spielserver bekommt das Netz `pasta`, nicht das Bridge-Netz.**

Gründe:

1. **Proxmox empfiehlt es so.** Für höchste Isolation und Live-Migration bleibt „nesting containers inside a Proxmox QEMU VM … a recommended practice“ ([pct.adoc](https://github.com/proxmox/pve-docs/blob/master/pct.adoc)). Ein Proxmox-Mitarbeiter schreibt, für nicht empfohlene Aufbauten gebe es bewusst keine Anleitung, man sei dann „on my own“ ([Forum, April 2025](https://forum.proxmox.com/posts/850111/)). [B]
2. **Verschachtelung in LXC ging mehrfach durch Updates kaputt**, zuletzt mit PVE 9.0 ([Bug 6538](https://bugzilla.proxmox.com/show_bug.cgi?id=6538)) und im November 2025 ([Bug 7006](https://bugzilla.proxmox.com/show_bug.cgi?id=7006)). Beides ist behoben. [B]
3. **Wir führen fremden Code aus** (Mods, Plugins, Installer). Im LXC teilt er sich den Kernel mit dem Proxmox-Host. Eine Kernel-Lücke wie „copy.fail“ (CVE-2026-31431, April 2026) betrifft dort direkt den Host ([PSA-2026-00018-1](https://forum.proxmox.com/threads/proxmox-virtual-environment-security-advisories.149331/page-3)). In der VM läge noch die VM-Grenze dazwischen. [B/V]
4. **Die Einrichtung ist kürzer.** Es entfallen idmap, `/dev/net/tun`, nesting und Änderungen am Host. [V]

**Preis:** ein eigener Gastkernel. Ein Nutzer nennt rund 0,5 GB mehr RAM ([Forum](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)). [N]

**LXC bleibt möglich, aber als „auf eigene Gefahr“ dokumentiert.** Mehrere Nutzer betreiben Podman ohne Root im unprivilegierten LXC, auch auf PVE 9 mit Debian 13 (Abschnitt 3).

### Zwei Warnungen zu Debian 13

- **Podman 5.4.2 in Debian 13 enthält bekannte offene Lücken**, und in trixie-backports gibt es kein neueres Podman. Betroffen sind u. a. [CVE-2026-94603](https://security-tracker.debian.org/tracker/CVE-2026-94603) (Image schaltet Sandbox ab; laut Podman **nicht** ohne Root), [CVE-2026-57231](https://security-tracker.debian.org/tracker/CVE-2026-57231) (Image liest Umgebungsvariablen aus) und [CVE-2026-55686](https://security-tracker.debian.org/tracker/CVE-2026-55686) (WORKDIR-Symlink). Alle drei brauchen ein bösartiges Image. Folge: **nur eigene, per Digest festgelegte Images; Nutzer dürfen kein Image frei wählen.** [B, Folge V]
- **`passt` aus trixie-backports nehmen.** Debian 13 hat den Stand 2025-05-03, Backports den Stand 2026-07-28. Ein Nutzer meldete ein Leck von Dateideskriptoren mit 100 % CPU nach einigen Tagen; der passt-Entwickler verwies auf Korrekturen vom Februar 2026 ([#28644](https://github.com/podman-container-tools/podman/issues/28644)). Gemessen wurde das mit einem mitgelieferten pasta vom September 2025. Ob Debians älterer Stand denselben Fehler hat, ist nicht geklärt. [B/N]

---

## 2. Kurzanleitung für den empfohlenen Weg (ungetestet)

**Proxmox:** VM anlegen, Debian 13 minimal, Festplatte ext4, Netz an `vmbr0`, RAM = Summe der Server + ca. 1 GB. RAM-Ballooning würde ich für Java-Server abschalten. [V]

**In der VM als root:**

```bash
# 1. Pakete; passt aus den Backports
echo 'deb http://deb.debian.org/debian trixie-backports main' > /etc/apt/sources.list.d/backports.list
apt update
apt install -y podman uidmap dbus-user-session
apt install -y -t trixie-backports passt

# 2. Eigener Benutzer ohne Passwort; er bekommt automatisch subuid/subgid
adduser --disabled-password --gecos "" instanceforge
grep instanceforge /etc/subuid /etc/subgid      # muss je eine Zeile mit 65536 liefern

# 3. Dienste des Benutzers laufen auch ohne Anmeldung
loginctl enable-linger instanceforge

# 4. Podman-Schnittstelle einschalten
U=$(id -u instanceforge)
runuser -u instanceforge -- env XDG_RUNTIME_DIR=/run/user/$U systemctl --user enable --now podman.socket

# 5. Probe: Grenzen müssen ankommen (268435456 / 100000 100000 / 100)
cd /home/instanceforge && runuser -u instanceforge -- env XDG_RUNTIME_DIR=/run/user/$U \
  podman run --rm --network pasta --memory 256m --cpus 1 --pids-limit 100 docker.io/library/debian:13-slim \
  sh -c 'cat /sys/fs/cgroup/memory.max /sys/fs/cgroup/cpu.max /sys/fs/cgroup/pids.max'
```

Das Panel läuft als Benutzer `instanceforge` und spricht mit `/run/user/<UID>/podman/podman.sock`. `slirp4netns` wird nicht gebraucht.

---

## 3. Podman ohne Root im unprivilegierten LXC

**Kurz: Ja, es geht, wird aber von Proxmox nicht unterstützt.** Erfolg auf PVE 9 mit Debian 13 meldet ein Nutzer ([Forum, April 2026, letzter Beitrag](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)); andere sind im selben Thema gescheitert. [N]

| Option | Nötig? | Beleg |
|---|---|---|
| `nesting=1` | Ja. Auch systemd in Debian 13 braucht es | [Roadmap 9.1/9.2](https://pve.proxmox.com/wiki/Roadmap) [B] |
| `keyctl=1` | Vermutlich nein. Proxmox sperrt `keyctl` mit ENOSYS, crun 1.21 macht daraus nur eine Warnung ([LXC.pm](https://github.com/proxmox/pve-container/blob/master/src/PVE/LXC.pm), [linux.c](https://github.com/containers/crun/blob/1.21/src/libcrun/linux.c)). Einzelne Nutzer empfehlen es trotzdem | [B/N] |
| `fuse=1` | Normalerweise nein; natives Overlay ohne Root geht ab Kernel 5.12 ([rootless.md](https://github.com/containers/podman/blob/v5.4.2/rootless.md)). Ein Nutzer hatte es aktiviert | [B/N] |
| `/dev/net/tun` | Ja, für pasta | [Anleitung, Feb. 2026](https://forum.proxmox.com/threads/181245) [N] |
| subuid/subgid | Ja, häufigste Fehlerquelle (unten) | [N] |
| AppArmor `unconfined` | **Nein, nicht machen.** War 2025 ein Notbehelf für runc | Bug 7006 [B] |

**subuid-Problem:** Ein unprivilegierter LXC hat nur die IDs 0–65535. Debian gibt einem neuen Benutzer aber 100000–165535. Ergebnis: `newuidmap: write to uid_map failed: Operation not permitted`. Zwei Lösungen: [N]

- **Im LXC (ohne Host-Änderung):** Bereich verkleinern, z. B. `instanceforge:20000:40000` in `/etc/subuid` und `/etc/subgid`. Nachteil: Images mit Dateien hoher IDs (z. B. 65534) lassen sich nicht entpacken. [V]
- **Auf dem Host:** `root:100000:165536` in `/etc/subuid` und `/etc/subgid`, dazu in der LXC-Konfiguration:

```
features: nesting=1
lxc.idmap: u 0 100000 165536
lxc.idmap: g 0 100000 165536
lxc.cgroup2.devices.allow: c 10:200 rwm
lxc.mount.entry: /dev/net dev/net none bind,create=dir
```

**Weitere bekannte Fehler:**

- Vorlage ohne setuid-Bit auf `newuidmap`: wirkt wie das subuid-Problem ([Forum, Aug. 2025](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)). [N]
- `ping` aus Containern scheitert mit pasta im LXC, offen ([#28180](https://github.com/podman-container-tools/podman/issues/28180), PVE 9.1). Für Spielserver meist egal. [B]
- `--userns=auto` als Root im LXC verhält sich falsch, offen ([#27639](https://github.com/podman-container-tools/podman/issues/27639)). [B]
- runc ab 1.2.8/1.3.3 scheiterte an AppArmor. Behoben in lxc-pve **6.0.5-2** (PVE 9, 13.11.2025) und **6.0.0-2** (PVE 8, 25.11.2025) ([Changelog](https://git.proxmox.com/?p=lxc.git;a=summary)). Debian 13 nutzt mit Podman standardmäßig crun; die Meldungen betrafen runc. [B]

**PVE 8:** Supportende war August 2026 ([FAQ](https://pve.proxmox.com/wiki/FAQ)). Ich würde nur PVE 9 unterstützen. Aktuell ist 9.3 vom 25.11.2026 mit LXC 7.0. [B]

---

## 4. Vergleich der Wege

| | (a) VM + Podman ohne Root | (b) LXC + Podman ohne Root | (c) LXC + Podman als Root im LXC | (d) Docker im LXC | (e) OCI-Image als LXC |
|---|---|---|---|---|---|
| **Sicherheit** | Am besten: VM + Benutzer + Container | Zwei Benutzer-Ebenen, gemeinsamer Host-Kernel | Ausbruch ergibt Root im LXC, also Zugriff auf Panel und alle Server | Wie (c), dazu Dienst mit Root-Rechten | Jeder Server ein eigener LXC, gemeinsamer Kernel |
| **Aufwand** | Gering | Hoch | Mittel | Gering bis mittel | Für uns sehr hoch |
| **Stabilität** | Hoch, von Proxmox empfohlen | Nicht unterstützt | Nicht unterstützt, eigene Fehler ([#28504](https://github.com/podman-container-tools/podman/issues/28504), #27639) | Mehrfach nach Updates defekt | „Technology preview“ |
| **RAM** | + ca. 0,5 GB [N] | Am wenigsten | Am wenigsten | Wenig, dazu Docker-Dienst | Am wenigsten |

Sicherheit und Aufwand sind meine Einordnung [V]; die Stabilitätsangaben sind belegt [B].

**Zu (e):** Seit PVE 9.1 (19.11.2025); auch die aktuelle Doku nennt Anwendungscontainer noch „technology preview“. Ein Image-Wechsel heißt: neuen LXC anlegen und Daten-Volume umhängen ([Proxmox-Entwickler im Forum](https://forum.proxmox.com/posts/817670/)). Das Panel bräuchte außerdem Zugangsdaten zur Proxmox-API und spräche nicht mehr die Docker-Schnittstelle. 9.3 behob zwei Lücken durch bösartige Images (PSA-2026-00094-1, PSA-2026-00046-1). Für uns derzeit ungeeignet; Compose-Unterstützung steht auf der Roadmap. [B, Urteil V]

---

## 5. Grenzen für RAM, CPU und Prozesse

- **Ohne Root funktionieren sie mit cgroup v2 und systemd.** systemd 257 (Debian 13) delegiert an Benutzer bereits `pids memory cpu` ([user@.service](https://github.com/systemd/systemd/blob/v257/units/user%40.service.in)). Das reicht für uns. [B]
- **Nicht delegiert:** `cpuset` und `io`. CPU-Kerne fest zuweisen oder Plattenlast begrenzen bräuchte eine `delegate.conf` ([Anleitung, Punkt 26](https://github.com/containers/podman/blob/v5.4.2/troubleshooting.md)). Also `NanoCpus` verwenden, nicht `CpusetCpus`. [B]
- **Linger ist Pflicht**, sonst enden Container mit der Sitzung (Punkt 17 ebenda). [B]
- **Swap:** Ohne `MemorySwap` erlaubt Podman noch einmal so viel Swap wie RAM. Für eine harte Grenze `MemorySwap = Memory` setzen. [B]
- **`OomKillDisable` nie setzen.** Mit cgroup v2 startet crun dann nicht ([Pelican-Doku](https://pelican.dev/docs/wings/optional-config), [Pterodactyl #4928](https://github.com/pterodactyl/panel/issues/4928)). [B/N]
- **Im LXC** hängt es davon ab, was der Host durchreicht. In zwei Fehlerberichten von PVE-Hosts war `cpu` einmal vorhanden (#28180) und fehlte einmal (#27639). Das Panel sollte die Controller beim Start prüfen. [B, Folge V]
- Java braucht mehr als `-Xmx`. Containergrenze mit Aufschlag wählen, sonst beendet der Kernel den Server. [V]

---

## 6. Netz

**Standard in Debian 13 (Podman 5.4.2, netavark 1.14):** pasta ist seit Podman 5.0 das Standardwerkzeug ohne Root. Podman 6 hat slirp4netns ganz entfernt ([Release Notes](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md)). [B]

### Falle: Über die Docker-Schnittstelle ist der Standard ein anderer

Ohne `NetworkMode` (oder mit `default`) wählt Podman dort **`bridge`** ([containers_create.go](https://github.com/containers/podman/blob/v5.4.2/pkg/api/handlers/compat/containers_create.go)). Mit Bridge leitet `rootlessport` weiter, und **alle Spieler erscheinen mit derselben internen Adresse**, auch bei UDP ([#29064](https://github.com/podman-container-tools/podman/issues/29064)). IP-Sperren würden dann alle treffen. [B]

| | `pasta` | `bridge` in 5.x |
|---|---|---|
| Echte Spieler-IP | Ja ([podman-run](https://github.com/containers/podman/blob/v5.4.2/docs/source/markdown/options/network.md)) | Nein |
| Trennung | Eigener Netz-Namensraum und eigener Prozess je Container | Gemeinsames Netz; je Server ein Netz mit `isolate` nötig |

Podman 6 kann die IP auch bei Bridge erhalten (`rootless_port_forwarder="pasta"`), das ist aber „experimental“ und nicht Standard ([Podman-Blog, 4.9.2026](https://blog.podman.io/?p=21954)). [B]

### Trennung der Container

- pasta leitet standardmäßig **keine** lokalen Host-Ports in den Container und sperrt den Weg über das Gateway. [B]
- Offen bleibt die Adresse `169.254.1.2` (`host.containers.internal`): Sie führt zur Host-Adresse, also auch zum Panel und zu veröffentlichten Ports anderer Server. Abschalten mit `NetworkMode: "pasta:--map-guest-addr,none"` ([pasta(1)](https://manpages.debian.org/trixie/passt/pasta.1.en.html)). Das Zusammenspiel mit Podman ist zu testen. [B/V]
- **Der Rest des Heimnetzes bleibt aus dem Container erreichbar**, auch die Proxmox-Oberfläche. Dagegen hilft die Proxmox-Firewall an der VM. [V]

### Leistung

- pasta arbeitet mit einem Thread. Ein Test mit vielen kleinen TCP-Anfragen fiel gegenüber Host-Netz von 53.000 auf 18.000 Transaktionen/s ([Quarkus-Blog](https://quarkus.io/blog/hidden-cost-rootless-container-networking/)). [B, ein Messaufbau]
- **Belastbare UDP-Messwerte zu Latenz oder Durchsatz habe ich nicht gefunden.** passt selbst nennt UDP „hard to compare“ ([passt.top](https://passt.top/passt/about/)).
- Spielserver brauchen meist wenige Mbit/s, und jeder hat seinen eigenen pasta-Prozess. Ich erwarte daher keine spürbaren Nachteile. [V]
- `--network=host` wäre schneller, gibt aber die Trennung auf. Nicht verwenden.

### Ports unter 1024 und IPv6

- Unter 1024 nur mit `net.ipv4.ip_unprivileged_port_start` in der VM ([rootless.md](https://github.com/containers/podman/blob/v5.4.2/rootless.md)). Spielserver brauchen das nicht; das Panel sollte nur Ports ab 1024 anbieten. [B/V]
- pasta übernimmt IPv4- und IPv6-Adressen des Hosts. `HostIp` leer lassen, damit nicht nur IPv4 gebunden wird. [B/V]

---

## 7. Docker-kompatible Schnittstelle und bollard

Geprüft am Quelltext von Podman 5.4.2, wenn nichts anderes dasteht.

| Bereich | Befund |
|---|---|
| **HostConfig** | `CapDrop`, `SecurityOpt`, `ReadonlyRootfs`, `PidsLimit`, `Tmpfs`, `Memory`, `MemorySwap`, `NanoCpus`, `UsernsMode` werden übernommen [B] |
| **Ulimits** | **Werden ohne Root stillschweigend ignoriert** (in 6.2.1 nicht mehr) [B] |
| **Tmpfs** | Standard `noexec`. Java-Bibliotheken entpacken oft nach `/tmp` und brauchen `exec` [B/V] |
| **ReadonlyRootfs** | Podman legt zusätzlich beschreibbare tmpfs auf `/tmp`, `/run`, `/var/tmp`; Docker nicht [B] |
| **UsernsMode** | `keep-id:uid=1000,gid=1000` geht als Text durch. **Docker kennt das nicht**, das Panel muss beide unterscheiden [B/V] |
| **Gleichzeitiges Anlegen** | Kann eine kaputte ID-Zuordnung erzeugen, Start scheitert dann ([#29848](https://github.com/podman-container-tools/podman/issues/29848), behoben Okt. 2026, gemeldet auch für 5.8.4). Anlegen im Panel nacheinander ausführen [B, Folge V] |
| **attach** | Attach an einen **beendeten** Container setzt ihn zurück und löscht den Exit-Code ([#29664](https://github.com/podman-container-tools/podman/issues/29664)). Der Code in 5.4.2 tut das ebenfalls [B] |
| **attach, Tasten** | Strg-P Strg-Q trennt die Verbindung. Steuerzeichen aus Eingaben filtern [B/V] |
| **logs** | Mit `tty=false` Rahmen wie bei Docker. Treiber `local` gibt es nicht; `json-file` funktioniert bei beiden (Podman macht daraus `k8s-file`). `max-size` setzen, Standard ist unbegrenzt [B] |
| **stats, CPU** | `system_cpu_usage` ist bei Podman die Summe des Verbrauchs, nicht die verfügbare Zeit. **Dockers Formel liefert falsche Werte** ([Pterodactyl #5083](https://github.com/pterodactyl/panel/issues/5083)). Richtig: CPU-Differenz geteilt durch Zeitdifferenz, wie Pelican es macht [B] |
| **stats, Ablauf** | Mit `stream=false` fehlt der Vergleichswert, also selbst zwei Proben nehmen. Im Strom kommt nur alle 5 s ein Wert. `one-shot` nur mit `stream=false` [B] |
| **stats, RAM** | Zählt nur `anon`; `stats.memory_stats.stats` ist leer. Keinen Cache abziehen [B] |
| **wait** | Kopfzeilen kommen sofort, langes Warten ist also möglich. Mit `AutoRemove` gab es Wettläufe mit Code −1 ([#25479](https://github.com/podman-container-tools/podman/issues/25479)). `AutoRemove` nicht nutzen, selbst löschen [B] |
| **events** | `died` wird zu `die` übersetzt, `exitCode` ergänzt. Brauchbar, aber `wait` reicht uns [B/V] |
| **update** | War bei Wings mit Podman „Not Found“ (2023). Grenzen lieber durch Neuanlegen ändern [N/V] |

**bollard 0.22.0:**

- Unterstützt Podman ausdrücklich, mit `connect_with_podman_defaults()` ([README](https://github.com/fussybeaver/bollard)). Die eigenen Podman-Tests decken nur Ping, Version und Auflisten ab, **nicht attach, stats oder wait**. [B]
- Der frühere Absturz beim Zustand `stopped` ([#701](https://github.com/fussybeaver/bollard/issues/701)) ist in 0.22.0 abgedeckt. [B]
- bollard spricht API 1.57, Podman 5.4.2 meldet 1.41. Podman lehnt fremde Versionen laut Doku nicht ab; `negotiate_version()` ist trotzdem sauberer. [B]
- `wait_container` liefert bei Exit-Code über 0 einen **Fehler** `DockerContainerWaitError { code }`. Das ist als normales Ende zu behandeln. [B]
- `entrypoint` kam bei älterem Podman als Text statt Liste zurück ([#238](https://github.com/fussybeaver/bollard/issues/238), offen, 2022). Betrifft `inspect`. [N]
- Podman.socket muss eingeschaltet sein, sonst findet bollard nichts ([#790](https://github.com/fussybeaver/bollard/issues/790)). [B]

---

## 8. SteamCMD und 32-Bit

- **SteamCMD gibt es inzwischen auch als 64-Bit-Fassung**, wählbar mit `STEAM_PLATFORM=linux64`. Zwei verknüpfte Berichte derselben Umgebung nennen das als Abhilfe, weil die 32-Bit-Fassung auf manchen CPUs hängt ([steam-for-linux #13525](https://github.com/ValveSoftware/steam-for-linux/issues/13525), Aug. 2026). Erst testen, 32-Bit-Bibliotheken trotzdem mitliefern, weil viele Spielserver sie brauchen. [N/V]
- **Pakete:** `lib32gcc-s1`, `lib32stdc++6`, `ca-certificates`, Locale `en_US.UTF-8` ([Dockerfile CM2Walki](https://github.com/CM2Walki/steamcmd/blob/master/trixie/Dockerfile)). [B]
- **Schreibgeschütztes Wurzelsystem:** SteamCMD aktualisiert sich selbst im eigenen Ordner und schreibt nach `~/Steam` und `~/.steam`. Also `HOME=/server/.home` (oder ähnlich) setzen und SteamCMD beim ersten Lauf dorthin kopieren. [B/V]
- Server suchen `steamclient.so` unter `~/.steam/sdk32` bzw. `sdk64`; Verknüpfungen dort anlegen. [B]
- **Seccomp:** Docker sperrte im Mai 2026 wegen „copy.fail“ einen von 32-Bit-Programmen genutzten Aufruf. Folge war „Steamcmd needs to be online to update“; behoben mit Docker 29.4.3 ([#78](https://github.com/CM2Walki/steamcmd/issues/78)). Podman 5.4.2 erlaubt `socketcall`. Betrifft eher unsere Entwicklungsrechner mit Docker. [N/B]
- **Dateisystem:** Mit 64-Bit-Inodes (XFS, CephFS) scheitert die 32-Bit-Fassung mit `EOVERFLOW` ([#4824](https://github.com/ValveSoftware/steam-for-linux/issues/4824), offen seit 2017). Deshalb ext4. ZFS über SMB machte Probleme beim Vorbelegen ([#8745](https://github.com/ValveSoftware/steam-for-linux/issues/8745)). [N]
- Zu „SteamCMD mit Podman ohne Root und schreibgeschützt“ fand ich keine gezielten Berichte. Das muss ein Versuch klären.

---

## 9. Wie machen es andere?

| Projekt | Aufbau |
|---|---|
| **Pterodactyl/Wings** | Dienst als Root, Docker. Für LXC heißt es, man werde Wings „most likely“ nicht betreiben können, KVM gehe sicher ([Doku](https://docs.pterodactyl.io/docs/wings/installing)). Podman „experimental“ [B] |
| **Pelican** | Abspaltung davon, 1.0.0 seit 9.12.2026. Dokumentiert Podman **mit** Root ([Doku](https://pelican.dev/docs/wings/optional-config)) [B] |
| **AMP** | Empfiehlt unter Linux Podman vor Docker, Container sind wählbar ([Anleitung, 2022](https://discourse.cubecoders.com/t/configuring-amp-to-use-docker-podman-for-instances/1957)). Ob ohne Root, steht dort nicht [B] |
| **Crafty** | Nur auf Lücken geprüft, Aufbau nicht untersucht |

**Übernehmen von Wings** ([container.go](https://github.com/pterodactyl/wings/blob/v1.13.4/environment/docker/container.go)): schreibgeschütztes Wurzelsystem, `no-new-privileges`, `/tmp` als tmpfs mit `exec,nosuid` und Größe, begrenztes Protokoll. **Strenger als Wings:** alle Capabilities weg, Installation nicht als Root im Container.

### Lücken und Folgen

| Lücke | Ursache | Folge für uns |
|---|---|---|
| [CVE-2024-27102](https://github.com/pterodactyl/wings/security/advisories/GHSA-494h-9924-xww9), kritisch, 1.11.9 | Symlink-Wettlauf zwischen Prüfung und Zugriff; Dateizugriff komplett neu geschrieben, heute `openat2` mit `RESOLVE_BENEATH` | Nie Pfad prüfen und dann mit dem Text öffnen |
| [CVE-2023-25168](https://github.com/pterodactyl/wings/security/advisories/GHSA-66p8-j459-rq63), kritisch | Löschen folgte Symlinks | Rekursiv nur über Verzeichnis-Deskriptoren |
| [GHSA-rhq6-9rgh-v45c](https://github.com/pterodactyl/wings/security/advisories/GHSA-rhq6-9rgh-v45c), Mai 2026 | `chmod` folgte Symlinks | Auch chmod, umbenennen, stat absichern |
| [GHSA-7w9v-grpc-r2xw](https://github.com/pterodactyl/wings/security/advisories/GHSA-7w9v-grpc-r2xw), Nov. 2026 | Benannte Pipe im Serverordner blockiert den Dienst | Mit `O_NONBLOCK` öffnen, nur normale Dateien |
| [CVE-2023-32080](https://github.com/pterodactyl/wings/security/advisories/GHSA-p744-4q6p-hvc2), kritisch | Ausbruch aus dem Installationscontainer | Installation genauso einsperren wie den Server |
| [CVE-2026-104261](https://github.com/pterodactyl/wings/security/advisories/GHSA-77pg-7gfq-9hjr), kritisch | Backup-Name mit `../` | Namen und IDs streng prüfen |
| [CVE-2026-52855](https://github.com/pterodactyl/wings/security/advisories/GHSA-pfvc-3p5h-x7h6), kritisch | Platzhalter gaben Panel-Geheimnisse preis | Vorlagen sehen nie die Panel-Konfiguration |
| [GHSA-6pfj-2xp3-j4mm](https://github.com/pterodactyl/wings/security/advisories/GHSA-6pfj-2xp3-j4mm), kritisch | Konsolentext täuschte Serverzustand vor | Zustand nur von der Laufzeit |
| [GHSA-wpxm-mwmr-j622](https://github.com/pterodactyl/wings/security/advisories/GHSA-wpxm-mwmr-j622) | Präpariertes ZIP blockiert CPU | Grenzen für Anzahl, Größe, Zeit |
| Crafty [CVE-2026-0963](https://nvd.nist.gov/vuln/detail/CVE-2026-0963) (9.9), [CVE-2026-0805](https://nvd.nist.gov/vuln/detail/CVE-2026-0805), [CVE-2026-13716](https://nvd.nist.gov/vuln/detail/CVE-2026-13716) (9.1) | Pfadausbruch bei Dateien, Backup, Import | Wie oben, auch bei Uploads |
| crun [CVE-2026-133553](https://security-tracker.debian.org/tracker/CVE-2026-133553), Dez. 2026, **in Debian 13 offen** | Zwei Container mit gemeinsamem beschreibbarem Ordner; `tmpcopyup` | Nie zwei Container gleichzeitig auf einem Serverordner; tmpfs mit `notmpcopyup` |

Für Pelican Wings fand ich keine veröffentlichten Meldungen auf GitHub. Das heißt nicht, dass es keine Lücken gab.

---

## 10. Folgen für unseren Code

### Die fünf wichtigsten

1. **Netz immer ausdrücklich setzen:** bei Podman `NetworkMode: "pasta:--map-guest-addr,none"`, nie leer lassen. Bei Docker (Entwicklung) ein eigenes Bridge-Netz. Dafür muss `runtime/docker.rs` beim Start erkennen, womit es spricht (`/version` nennt „Podman Engine“).
2. **Benutzerzuordnung:** bei Podman `UsernsMode: "keep-id:uid=1000,gid=1000"` und `User: "1000:1000"`, damit das Panel die Dateien verwalten kann. **Haken:** Der Prozess im Container hat dann auf dem System dieselbe UID wie das Panel. Bei einem Container-Ausbruch läge `panel.db` offen. Das ist ein weiterer Grund für die VM und sollte in `ARCHITEKTUR.md` stehen.
3. **Lebenslauf:** anlegen, attach, starten, wait; kein `AutoRemove`; nie attach an einen beendeten Container; Anlegen nacheinander; `DockerContainerWaitError` als Exit-Code werten. `usage` misst CPU über Zeitdifferenz und zieht vom RAM nichts ab.
4. **Dateizugriff nur über Deskriptoren:** `openat2` mit `RESOLVE_BENEATH` und ohne Magic Links, plus `O_NONBLOCK`. Wegen `unsafe`-Verbot über die Crate `rustix` oder `cap-std`. Gilt für Lesen, Schreiben, Löschen, chmod, Umbenennen, Entpacken und Backups.
5. **Installation und Betrieb gleich streng, nie gleichzeitig:** eine Sperre je Server, `CapDrop: ALL`, `no-new-privileges`, schreibgeschützt, `/tmp` als `rw,exec,nosuid,nodev,notmpcopyup,size=…` (bei Docker ohne `notmpcopyup`), `HOME` unter `/server`, `MemorySwap = Memory`, `PidsLimit`, Protokoll `json-file` mit `max-size`. Nur eigene Images per Digest.

`ContainerSpec` braucht dafür voraussichtlich ein Feld für tmpfs-Größe und Prozessgrenze oder feste Werte in der Laufzeit. Zu `ports`: Jeder Port wird als TCP und UDP geöffnet; pro Port das Protokoll anzugeben wäre sparsamer. [V]

### Nur durch Ausprobieren zu klären

1. attach mit stdin über bollard gegen Podman 5.4.2: Bleibt die Eingabe nach einem Neustart des Panels nutzbar?
2. UDP-Latenz und CPU-Last von pasta unter echter Spiellast, und Dauerlauf über Tage (Deskriptoren zählen).
3. Kommt die Spieler-IP bei Minecraft und einem Source-Server richtig an, auch über IPv6?
4. Wirkt `--map-guest-addr,none` mit Podman, und funktioniert DNS danach noch?
5. SteamCMD in 32 und 64 Bit mit schreibgeschütztem Wurzelsystem, `CapDrop: ALL` und `keep-id`.
6. RAM-Mehrverbrauch der VM gegenüber LXC auf einem echten Host.
7. LXC-Weg auf PVE 9.3: Sind `cpu`, `memory` und `pids` im LXC delegiert, reicht der kleine subuid-Bereich?
8. Überleben laufende Server einen Neustart des Panels und des Podman-Dienstes? Laut Unit-Datei (`KillMode=process`) sollten sie.
