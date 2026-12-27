# InstanceForge: Aufbau und Regeln

Panel für Spielserver. Jeder Server läuft in einem eigenen Container.

## Entscheidungen
- **Ein Programm**: Rust, axum, tokio. Die Oberfläche (`web/`, einfache JavaScript-Module ohne Bauschritt) ist eingebettet.
- **Container**: Zugriff nur über das Trait `runtime::Runtime`. Umsetzung spricht die Docker-Schnittstelle (bollard); entwickelt wird mit Docker, Ziel ist Podman ohne Root. Nichts nutzen, was Podmans Docker-kompatible Schnittstelle nicht kann.
- **Daten**: SQLite (`panel.db`) für Benutzer, Sitzungen, Server, Rechte, Protokoll. Serverdateien unter `<data>/servers/<name>/`. Nichts, was das Panel schützt, liegt im Serverordner.
- **Nur Linux**. `install.sh` richtet das Panel auf Systemen mit systemd und apt, dnf, zypper oder pacman ein. Docker kommt aus der Distribution, bei Rocky, Alma und RHEL von Docker selbst. `paket.sh` baut das Programm in einem alten Debian, es läuft deshalb ab glibc 2.31. Mit SELinux bekommen `servers` und `accounts` das Etikett `container_file_t`. Aufbau: Programm in `/opt/instanceforge`, Daten in `/var/lib/instanceforge`, eigener Benutzer, systemd-Dienst. Für HTTPS kommt Caddy davor: Das Panel (ohne Root) schreibt nur den gewünschten Namen nach `<data>/https/domain`, systemd startet daraufhin `https.sh` als Root. Der Dienst prüft den Namen selbst noch einmal, richtet Caddy ein und meldet den Stand über `/run/instanceforge-https/status` zurück. Beim Entwickeln: `cargo run`, Einstellungen `INSTANCEFORGE_DATA`, `INSTANCEFORGE_LISTEN`.
- **HTTP-Schnittstelle**: JSON mit deutschen Fehlertexten `{"error": …}`, siehe SCHNITTSTELLE.md. Die Oberfläche übersetzt sie.

## Betrieb (Einzelheiten und Quellen: RECHERCHE-PODMAN.md, noch nicht ausprobiert)
- Empfohlen: eigene VM mit Debian 13, Podman ohne Root, Netz `pasta`. LXC nur auf eigene Gefahr.
- Nur eigene Images, Benutzer wählen kein Image.
- Bewusster Kompromiss: Mit `keep-id` hat der Containerprozess außerhalb dieselbe UID wie das Panel. Bei einem Ausbruch aus dem Container wären die Panel-Daten lesbar. Die Grenze ist der Container, nicht der Benutzer.

## Neustart des Rechners
`<data>/state/<name>/laeuft` liegt da, solange ein Server laufen soll. Stoppen im Panel oder Beenden im Spiel entfernt es, Absturz und Herunterfahren nicht. Beim Start des Panels startet `resume` diese Server nacheinander wieder, außer `autostart` ist aus.

## Sicherheitsregeln
- Dem Kopf `X-Forwarded-For` glaubt das Panel nur von einem Reverse-Proxy auf demselben Rechner, und dort nur dem letzten Eintrag.
- Ein Container sieht nur seinen eigenen Ordner (`/server`). Nie die Container-Schnittstelle, Panel-Daten oder andere Server einhängen. Kein `privileged`, alle Capabilities weg, `no-new-privileges`, nicht als Root im Container, Grenzen für RAM, CPU und Prozesse.
- Alles, was fremden Code ausführt (auch Forge-Installer und Startbefehle), läuft im Container, nie im Panel.
- Serverdateien sind nicht vertrauenswürdig: Symlinks und `..` dürfen nie aus dem Serverordner führen, auch nicht zwischen Prüfung und Zugriff.
- Schreibende Anfragen brauchen den Header `X-Panel: 1`; Sitzungscookie `HttpOnly`, `SameSite=Strict`.
- Normale Benutzer: nur zugewiesene Server und dort nur, was ein Admin je Benutzer freigibt (`auth/rights.rs`). Was kein eigenes Recht hat, ist Admins vorbehalten, auch jede neue Aktion. Fremde Server antworten wie nicht vorhandene (404).
- Passwörter nur als Argon2id-Hash.
- Steam-Konto und CurseForge-Schlüssel gehören zum Profil, nicht zum Panel.
- Geheimnisse nie in Protokoll, Log oder Antworten.
- `unsafe` ist verboten.

## Besonderheiten der Schnittstelle
Entstanden ist sie aus einem früheren Python-Panel. „Statt“ und „nicht mehr“ meinen den Unterschied dazu.
- Rechte je Benutzer und Server (`GET`, `POST /api/servers/{n}/users`) statt `POST /api/access`, das mit 404 antwortet. Zuweisungen aus älteren Datenbanken bekommen beim ersten Start `start stop restart console`, also genau das bisher Erlaubte. Einzelheiten: SCHNITTSTELLE.md, „Rechte am Server“.
- `GET /api/users`: `password` ist immer `null`.
- Anmeldung: 429 bei mehr als 5 gleichzeitigen Versuchen je Name. Fehlversuche dauern 2 Sekunden, auch bei `/api/password`. Höchstens 5 Protokolleinträge je Name und Minute.
- Passwortwechsel, Rollenwechsel und Löschen beenden die Sitzungen des Betroffenen.
- `X-Panel: 1` gilt für alles außer GET. Anfragen ohne den Header stehen nicht im Protokoll.
- `POST …/upload`: Das Feld `path` muss vor `file` stehen (die Oberfläche macht das so). Mehr als 4 GB: 413.
- `save` und `upload` antworten mit 409, solange der Server installiert oder ein Backup zurückspielt.
- `import` zeigt den Server beim Entpacken als `installing`. Ein Archiv mit einem Symlink, einer Gerätedatei, einem Pfad nach draußen, mehr als 100 000 Einträgen oder entpackt mehr als 32 GB wird ganz abgelehnt. `\` gilt als Trenner. Bricht das Entpacken später ab (Platte voll, Prüfsumme falsch), bleiben schon entpackte Dateien liegen.
- Backup-Einstellungen liegen in `state/<name>/backup.json`. Der Zielordner darf nirgends in den Panel-Daten liegen, außer in `<data>/backups`; Symlinks im Pfad werden bei jedem Zugriff neu aufgelöst und geprüft.
- Backup-Quelle: immer im Serverordner. `~/` meint denselben Ordner, weil `HOME` im Container `/server` ist; die Sperre für andere Server mit gemeinsamem Heimordner entfällt damit. `.` und absolute Pfade werden abgelehnt.
- Backup: Endet oder stoppt der Server mittendrin, wird das Ergebnis verworfen, statt eine halb geschriebene Welt als gut zu melden. Ist die Quelle selbst ein Symlink, gibt es einen Fehler statt eines leeren Backups. Sockets und FIFOs fehlen im Archiv.
- Backups nach Zeitplan: Jede Minute prüft das Panel, was fällig ist, und sichert nacheinander. Der Abstand zählt ab dem letzten Backup. Ein gestoppter Server mit unveränderter Welt wird übersprungen, sonst verdrängten gleiche Kopien die alten. Gelöscht wird erst, wenn das neue Backup fertig ist; scheitert es, bleibt alles liegen. Nach einem Fehlschlag kommt der nächste Versuch spätestens nach einer Stunde.
- Herunterladen eines Backups kann nicht fortgesetzt werden (kein `Range`).
- Modpacks per Link: nur `https://`, nicht mehr `http://`. Adressen im lokalen Netz und auf dem eigenen Rechner sind gesperrt, auch über DNS und Weiterleitungen. Störungen der Gegenseite antworten mit 502 statt 400. Höchstens 2 GB.
- Dateien aus Modpacks und Mods: Die Liste erlaubter Rechner gilt auch nach Weiterleitungen. Deshalb steht auch das Ziel der GitHub-Releases (`release-assets.githubusercontent.com`) darin.
- Mods und Plugins: Prüfsumme und `.jar` sind Pflicht. Schlägt eine Abhängigkeit fehl, wird gar nichts installiert. Was nur als Dateiname angegeben ist, steht in `missing`.
- Scheitert ein Modpack, auch erst beim Loader, wird der alte Stand zurückgetauscht. Welten erkennt das Panel an `level.dat`, nicht nur am Ordnernamen.
- `POST /api/modpacks` steht im Protokoll, bei Links ohne die Adresse (sie kann Zugangsdaten enthalten).
- Das Feld `pack` eines Servers liegt in `<data>/state/<name>/pack.json`, nicht in `ServerSpec`.
- Steam: Code eingeben und Abbrechen stehen im Protokoll (ohne den Code). Ein Konto lädt nur einen Server zur gleichen Zeit, sonst 409; ein Update beim Start wird dann übersprungen. Nach einer gescheiterten Anmeldung bleibt nichts gespeichert.
- Steam: Das Ladedatum neben dem Build ist der Tag in UTC. `port` darf leer sein (Port steht in der Config des Spiels), dann ist der Server von außen nicht erreichbar, die Konsole sagt das.
- Steam-Server haben Config, Listen, Spielerzahl und einen eigenen Befehl zum Beenden, wenn es eine Spielbeschreibung gibt (SPIELE.md, SCHNITTSTELLE.md „Steam-Spiele“). `/config` antwortet dort nicht mehr mit 400.
- Spielerzahl: Das Panel fragt den Container direkt über dessen Adresse im Netz von Docker, der Abfrageport muss nicht freigegeben sein. Podman mit `pasta` hat kein solches Netz: Dort geht es nur über freigegebene Ports, sonst bleibt `players` `null`. bzip2-gepackte A2S-Antworten (sehr alte Spiele) werden nicht gelesen.
- `ServerSpec.ports`: weitere Ports, die der Container freigibt (`27016`, `+1`). Neu gegenüber der Vorlage, dort lief alles direkt im Netz des Rechners. Die Oberfläche schlägt je Spiel welche vor; RCON und Web-Verwaltung bewusst nicht.

## Steam-Konten
- Die Anmeldung liegt unter `<data>/accounts/profil-<name>/steam` (0700) und ist als `/account` das HOME von SteamCMD. `ContainerSpec::account` gilt nur für Aufträge, `Runtime::start` lehnt ihn ab.
- Das Passwort geht über das Terminal eines Auftrags (`Runtime::talk`) an SteamCMD, ohne Echo und ohne Aufzeichnung der Ausgabe.
- Wer ein Konto benutzt oder verwirft, hält `steam::InUse` (`steam::claim`).
- `/server` ist fremd, während `/account` eingehängt ist. Mit echtem SteamCMD nachgewiesen: Es folgt Verweisen aus dem Serverordner und überschreibt deren Ziel, und es sucht Bibliotheken zuerst im Arbeitsordner. Deshalb ist der Arbeitsordner `/`, und `steam/install.rs` entfernt vorher Verweise nach außen, Pipes und fremde Dateien in `steamapps` (außer `workshop` und `common`).
- Rest: SteamCMD liest weiter Spieldateien und `steamapps/workshop` aus dem Serverordner. Eine Lücke in SteamCMD selbst, oder ein Spiel, dessen Herausgeber Verweise auf `/account` mitliefert, könnte an die Anmeldung kommen. Wer das ausschließen will, nimmt ein eigenes Steam-Konto nur für Server.
- `appmanifest_*.acf` im Serverordner enthält als `LastOwner` die Steam-ID (kein Geheimnis zum Anmelden).

## Spielbeschreibungen
- `build.rs` bettet `games/*.json` ein. Eine fehlerhafte Beschreibung fehlt zur Laufzeit nur (Meldung im Log), `cargo test games::` macht sie rot. Im Debug-Build lädt `INSTANCEFORGE_GAMES=<Ordner>` weitere dazu, das nutzen die HTTP-Tests.
- Das Recht `config` darf keinen Weg in die Shell öffnen, obwohl der Startbefehl durch `bash -c` läuft. `games/cmd.rs` schreibt Werte deshalb immer in einfache Anführungszeichen, `{PORT}` darin wird unschädlich gemacht. Tests schicken fiese Werte wirklich durch bash.
- Startskripte mancher Spiele zerlegen ihre Argumente ein zweites Mal an Leerzeichen. Darum sind Wörter mit `-`, `+` oder `/` am Anfang verboten; sonst könnte ein Servername ein weiteres Argument einschmuggeln.
- Jedes Dateiformat liest nach dem Schreiben den Wert wieder und lehnt ab, wenn nicht genau er herauskommt.

## Hinweise für Endpunkte
- `auth::Access` prüft nur, ob der Benutzer den Server sehen darf. Jeder Endpunkt braucht zusätzlich `access.require(Right::…)?` oder, wenn kein Recht passt, `access.require_admin()?`. Beide lesen den Stand aus der Datenbank: direkt vor der Arbeit aufrufen, nach einer langen Übertragung noch einmal. So wirkt ein Entzug sofort.
- Neue Endpunkte unter `/api/servers/{n}` gehören in die Tabelle in `auth/rights_tests.rs`, sonst wird `table_is_complete` rot.
- Texte, die Benutzer ohne Admin-Rechte sehen (Fehler, Konsole, `last` bei Backups), nennen keine Pfade des Rechners.
- Abgelehnte Versuche gehören ins Protokoll: `User` oder `Access` nehmen (nicht `Admin`), im Handler prüfen, Ergebnis durch `audit::record_result` geben.
- In `main::app` stehen neue Routen vor dem Layer `require_panel_header`.

## Module und Zuständigkeit
| Pfad | Inhalt |
|---|---|
| `main, config, error, db, schema.sql, model, state` | Kern |
| `auth` | Anmeldung, Sitzungen, Benutzer, Rechte am Server (`rights`). Extraktoren `auth::User { name, role }` (angemeldet), `auth::Admin(User)`, `auth::Access { user, server }` (prüft `{n}`, dann `require(Right)`) |
| `audit` | `audit::record(&state, user, server, what, error)` und `GET /api/audit` |
| `runtime` | Trait; `runtime/docker.rs` ist die Umsetzung |
| `minecraft` | Versionslisten, Herunterladen, server.properties, Whitelist, Blacklist |
| `files` | Zugriff auf Serverdateien. Der einzige erlaubte Weg, nie `std::fs` im Serverordner |
| `archive` | ZIP prüfen und über `ServerDir` entpacken: `Archive::open(file, limits)`, `names`, `read`, `unpack(dir, pick)`. Für Import und Modpacks |
| `fetch` | Einziger Weg für Adressen aus fremder Hand: nur https, jede Weiterleitung geprüft, nie ins lokale Netz, Größe und Prüfsumme. In Tests ersetzt `fetch::testing::internet` das Internet |
| `modrinth`, `mods` | Schnittstelle von Modrinth, einzelne Mods und Plugins |
| `modpacks` | Suchen, hochladen, per Link holen, einrichten mit Zurücktauschen |
| `games` | Spielbeschreibungen: Laden (`mod`), Dateiformate (`format`, `lines`, `tree`, `xml`), Startbefehl (`cmd`), Einstellungen (`settings`), Listen (`lists`), Spielerzahl (`query`), Endpunkte (`api`) |
| `steam` | Steam-Konten der Profile, Steam-Server laden, aktualisieren, Startbefehl, Version |
| `curseforge` | Schlüssel je Profil und Anfragen damit |
| `servers` | Anlegen, Löschen, Zustände, Start, Stopp, Konsole, Config, Spielerlisten; `files_api` Dateimanager, Hochladen und Import, `backups` Backups |

Wer Serverdateien ändert, hält `live.files.lock()`; längere Arbeiten am gestoppten Server belegen ihn mit `live.reserve(State::…)`. Backups nehmen `live.begin_backup`: Ein laufender Server bleibt dabei `running` und meldet `backup: true`; endet er mittendrin, ist er bis zum Schluss als `backup` belegt.

## Arbeitsweise
- Fertig heißt: `cargo build`, `cargo test`, `cargo clippy` ohne neue Warnungen im eigenen Modul (ungenutzter Code zählt nicht), Verhalten durch Tests belegt.
- Texte für Benutzer und Kommentare auf Deutsch, Bezeichner auf Englisch. Einfach halten, keine Vorratsfunktionen.
