# HTTP-Schnittstelle

Entstanden ist sie aus einem früheren Python-Panel, der „alten Fassung“. Was heute anders ist, steht unter **Rust:**. Geprüft wird alles von `tests/run.py` (Aufruf in `tests/README.md`).

## Grundregeln
- Anfragen und Antworten sind JSON (UTF-8), Hochladen geht als `multipart/form-data`. Erfolg ist immer **200**; wo unten keine Antwort steht, kommt `{}`.
- Fehler: passender Statuscode und `{"error": "<deutscher Text>"}`. Der Text erscheint so in der Oberfläche.
- Reihenfolge der Prüfung: `X-Panel` (403), Anmeldung (401 „Bitte anmelden“), fremder Server (404), Rolle (403 „Dafür brauchst du Admin-Rechte“) oder Recht am Server (**Rust:** 403 „Dafür fehlt dir auf diesem Server die Berechtigung“), dann der Aufruf selbst.
- Jeder `POST` braucht `X-Panel: 1`, auch die Anmeldung. Nur die Dateien der Oberfläche und `POST /api/login` gehen ohne Anmeldung.
- `{n}` ist ein Servername: `[A-Za-z0-9_-]{1,32}`, sonst 400 „Ungültiger Name“. Unbekannt: 404 „Server nicht gefunden“. Für normale Benutzer antworten fremde Server genauso.
- **Wer darf:** „alle“ = angemeldet (bei `{n}` nur zugewiesene Server), „Admin“ = nur Rolle `admin`. `start` und Ähnliches = Admins und Benutzer mit diesem Recht am Server, siehe „Rechte am Server“. In der alten Fassung dürfen zugewiesene Benutzer immer `start`, `stop`, `restart` und `console`, alles andere nur Admins.
- **Rust:** Falsch gebaute Anfragen (kein JSON, falsche Typen, fehlende Felder) geben 400, die alte Fassung antwortet oft mit 500. Interne Fehler nennen keine Pfade.
- **Rust:** Ein eigener 404 oder 405 hat immer `{"error": …}`. Eine Antwort ohne dieses Feld oder ein 501 werten die Tests als „Endpunkt fehlt noch“.

## Übersicht
| Methode und Pfad | Wer | Zweck |
|---|---|---|
| GET `/`, `/app.css`, `/app.js` und weitere Module | jeder | Oberfläche |
| POST `/api/login`, `/api/logout` | jeder / alle | Anmelden, Abmelden |
| GET, POST `/api/me` | alle | eigenes Konto, Aussehen und Sprache wählen |
| POST `/api/password` | alle | eigenes Passwort ändern |
| GET, POST `/api/users` | Admin | Benutzer auflisten, anlegen, ändern, löschen |
| POST `/api/access` | Admin | Server zuweisen (**Rust:** entfällt, 404) |
| GET, POST `/api/servers/{n}/users` | Admin | **Rust:** Zugriff und Rechte je Benutzer |
| GET `/api/audit` | Admin | Protokoll |
| GET `/api/stats` | Admin | Auslastung des Rechners |
| GET `/img/{key}` | alle | Spielbild `{key}.png` |
| GET `/api/versions/{kind}` | Admin | Minecraft-Versionen |
| GET `/api/servers` | alle | Serverliste |
| POST `/api/servers` | Admin | Server anlegen |
| GET `/api/servers/{n}/log` | alle | Konsole, Zustand, Auslastung |
| POST `/api/servers/{n}/start`, `stop`, `restart`, `kill` | gleichnamiges Recht | bedienen |
| POST `/api/servers/{n}/cmd` | `command` | Konsolenbefehl |
| POST `/api/servers/{n}/install`, `delete`, `port`, `command`, `version`, `steam` | Admin | verwalten |
| GET `/api/servers/{n}/game` | alle | Rust: was das Spiel kann (Befehle, Listen, Hinweise) |
| GET, POST `/api/servers/{n}/config` | `config` | server.properties, in Rust auch die Einstellungen der Steam-Spiele |
| GET, POST `/api/servers/{n}/players` | `players` | Whitelist, Blacklist |
| GET, POST `/api/servers/{n}/lists` | `players` | Rust: Listen der Steam-Spiele (Admins, Gebannte) |
| GET `/api/servers/{n}/files`, POST `save`, `upload`, `import` | `files` | Dateien |
| GET, POST `/api/servers/{n}/mods` | `mods` | Mods und Plugins suchen, installieren |
| GET `/api/servers/{n}/addons`, `addons/search?q=&offset=` | `mods` | Mods für Steam-Spiele: installierte Einträge, Suche nur bei Thunderstore und uMod |
| POST `/api/servers/{n}/addons` | `mods` | `do`: `add` (`id`: Nummer, Link, `Autor-Name` oder bei uMod der Name des Plugins), `remove`, `update`, `parts` (`id`, `on`). Workshop nur bei gestopptem Server, lädt im Hintergrund (`loading`). `restart`: gilt erst ab dem nächsten Start |
| GET, POST `/api/modpacks` | Admin | Modpacks suchen, hochladen oder verlinken |
| POST `/api/servers/{n}/modpack` | Admin | Modpack in vorhandenen Server einbauen |
| GET, POST `/api/curseforge` | Admin | eigener API-Schlüssel |
| GET, POST `/api/https` | Admin | Zugriff von außen: `{domain}`, leer schaltet aus. GET: `available` (nur mit `install.sh`), `domain`, `state` (`off`, `busy`, `waiting`, `ready`, `error`), `error`, `detail` (Meldung von Let’s Encrypt), `points` (Adressen hinter dem Namen), `local`, `port` |
| GET, POST `/api/servers/{n}/backups` | `backup`, `restore`, Admin | Backups |
| GET `/api/servers/{n}/backups/{file}` | `backup` | Backup herunterladen |
| GET, POST `/api/steam`, POST `/api/steam/code`, `cancel`, `logout` | Admin | eigenes Steam-Konto |

## Anmeldung und Benutzer
**POST `/api/login`** `{name, password}`. Falsch: nach 2 s Wartezeit 401 „Name oder Passwort falsch“, gleich für unbekannte Namen. Setzt ein Sitzungscookie (`HttpOnly`, `SameSite=Strict`).

**POST `/api/logout`**. **Rust:** Die Sitzung endet auf dem Server; die alte Fassung löscht nur das Cookie.

**GET `/api/me`** → `{name, role, mode, color, lang}`, `role` ist `admin` oder `user`. **POST** `{mode, color, lang}` speichert Aussehen und Sprache für das eigene Profil, leer heißt automatisch.

**POST `/api/password`** `{old, new}`. 400 „Altes Passwort falsch“, 400 „Passwort: mindestens 8 Zeichen“. Die eigene Sitzung bleibt, alle anderen dieses Kontos enden.

**GET `/api/users`** → `[{name, role, password, servers: [Name…]}]`. **Rust:** Das Feld `password` entfällt; Passwörter liegen nur als Argon2id-Hash vor.

**POST `/api/users`** `{name, role, password?, delete?}` legt an oder ändert.
- 400: Name nicht `[A-Za-z0-9_.-]{2,32}`, unbekannte Rolle, neues Konto ohne Passwort oder kürzer als 8 Zeichen, eigenes Konto.
- Ohne `password` bleibt bei bestehenden Konten das alte. Eine neue Rolle wirkt sofort (**Rust:** und beendet alle Sitzungen des Kontos), ein neues Passwort oder Löschen beendet alle Sitzungen des Kontos.
- Beim Löschen, Herabstufen, Neuanlegen und bei neuem Passwort durch andere verschwinden Steam-Anmeldung und CurseForge-Schlüssel des Profils. Wird das Steam-Konto gerade benutzt: 409.
- Beim Löschen und beim Wechsel zu `admin` verfällt die Serverzuweisung. Steam-Server eines gelöschten Profils bleiben gesperrt, bis ein Admin sie übernimmt.

**POST `/api/access`** (nur alte Fassung) `{name, servers: [Name…]}` ersetzt die Zuweisung. 400 bei Admins, unbekannten Benutzern, unbekannten Servern oder falscher Form. Mit dem Server verschwindet seine Zuweisung.

## Rechte am Server
**Rust:** Admins stellen je Server ein, was ein normaler Benutzer dort darf. Zugriff ohne ein Recht heißt: nur sehen (Zustand, Version, Auslastung).

| Schlüssel | Text | Erlaubt |
|---|---|---|
| `start`, `stop`, `restart`, `kill` | Starten, Stoppen, Neu starten, Sofort beenden | die Aktion; `restart` startet auch einen gestoppten Server |
| `console` | Konsole ansehen | `log` in GET `/log`, sonst ist es leer |
| `command` | Konsolenbefehle | `cmd`; setzt `console` voraus |
| `config` | Config | GET und POST `/config`. Bei Steam ändert das auch einzelne Werte im Startbefehl, aber nie dessen Aufbau |
| `players` | Whitelist & Blacklist | GET und POST `/players` und `/lists`, dazu POST `/config` nur mit `white-list` |
| `mods` | Mods & Plugins | GET und POST `/mods` |
| `backup` | Backups erstellen | Backups ansehen, erstellen (`run`), herunterladen |
| `restore` | Backups zurückspielen | `restore`, `delete` und `plan`; setzt `backup` voraus |
| `files` | Dateien | `/files`, `save`, `upload`, `import` |

Alles andere bleibt Admins vorbehalten, auch `settings` bei den Backups.

- Konsolenbefehle, die den Server beenden, verlangen zusätzlich `stop`: `stop`, `restart`, `quit`, `exit`, `exit-nosave`, `shutdown`, auch mit `/`, Leerzeichen, `minecraft:`, in Großbuchstaben und hinter `execute … run`, dazu der eigene Befehl des Spiels zum Beenden (`stop` in der Spielbeschreibung), auch mit anderen Zahlen.
- `command` ist bewusst mächtig: Damit gehen auch `op`, `ban` und `whitelist`. Wer sich im Spiel zum OP macht, kann den Server von dort beenden.
- `files` und `mods` bringen eigenen Code auf den Server. Wer sie hat, kann dort praktisch alles, was der Server selbst kann (nur in seinem Container).
- Ein Entzug gilt ab der nächsten Prüfung, auch für schon begonnene Uploads. Eine laufende Installation, ein laufendes Backup und ein laufender Download gehen zu Ende.

**GET `/api/servers/{n}/users`** → `{users: [{name, rights: [Schlüssel…]}], available: [Name…]}`, nach Namen sortiert. `available`: normale Benutzer ohne Zugriff auf diesen Server.

**POST `/api/servers/{n}/users`** `{name, rights: [Schlüssel…]}` weist zu oder ersetzt die Rechte, Voraussetzungen kommen von selbst dazu. `{name, remove: true}` entzieht den Zugriff, auch wenn es keinen gibt. Antwort wie GET. 400: unbekanntes Recht, unbekannter Benutzer, Admin, falsche Form. Im Protokoll am Server: „Zugriff für kim eingerichtet: Starten“, „Rechte von kim geändert: +Starten, −Stoppen“, „Zugriff von kim entfernt“.

## Protokoll
**GET `/api/audit?server=&user=&offset=`** → `{rows: [{t, user, server, what, error}], next, total, servers, users}`. Neueste zuerst, 100 je Seite; `next` ist der nächste `offset` oder `null`; `servers` und `users` sind die Werte für die Filter (ungefiltert). `t` in Sekunden, `error` leer bei Erfolg.

Jeder `POST` angemeldeter Benutzer und jeder Backup-Download wird mit Ergebnis eingetragen, auch Abgelehntes. Anmeldeversuche mit unbekanntem Namen stehen unter `unbekannt`, ohne den eingetippten Text. Passwörter, Codes, Schlüssel und der Steam-Accountname kommen nie hinein. Einträge überleben gelöschte Benutzer und Server. Die Wortlaute stehen in `describe()` der alten Fassung, zum Beispiel „Server gestartet“, „Server abgewürgt“, „Konsolenbefehl: say hallo“, „Einstellungen geändert: RAM: 1 → 2“, „Config geändert: max-players: 20 → 7“, „Zugriff von lena geändert: +mc, −gmod“.

## Rechner und Versionen
**GET `/api/stats`** → `{cpu: Prozent, cores, ram: [benutzt, gesamt], disk: [benutzt, gesamt]}` in Bytes.

**GET `/api/versions/{kind}`** → `["26.4.1", "1.21.11", …]`, neueste zuerst, nur fertige Versionen ab 1.18. `kind`: `paper`, `vanilla`, `fabric`, `forge`, `neoforge`, sonst 404.

## Server
**Zustände** (`state`): `stopped`, `starting`, `running`, `stopping`, `restarting`, `installing`, `updating` (Steam-Update vor dem Start), `backup`, `restoring` (beide nur bei gestopptem Server). `starting` endet bei Paper, Vanilla, Fabric, Forge und NeoForge mit der Zeile `]: Done (…s)!`; `manual` und `steam` gelten sofort als `running`. „Muss gestoppt sein“ heißt unten immer: 409, wenn `state` nicht `stopped` ist.

**GET `/api/servers`** → Liste, nach Namen sortiert:

| Feld | Inhalt |
|---|---|
| `name`, `type`, `game`, `version` | `type`: `paper`, `vanilla`, `fabric`, `forge`, `neoforge`, `manual`, `steam` |
| `state`, `ver` | Zustand; lesbare Fassung, z. B. „Paper 1.21.11 · Build 77“, „Fabric 26.4.1 · Loader 0.20.1“, „Minecraft 1.20.4“ oder „Version noch unbekannt“ (manual), „Build 17654321 (geladen am 23.12.2025) · Zweig test“ oder „Noch nicht installiert“ (steam) |
| `port`, `ram`, `cores`, `mem` | alte Fassung: Text oder `null`. Die Tests nehmen auch Zahlen. `ram` in GB (Heap bei Minecraft), `mem` dasselbe als Obergrenze bei Steam |
| `cpu`, `used`, `limit`, `cpucores` | Prozent der erlaubten Kerne, Bytes ohne Dateicache, Grenze in Bytes (Minecraft: `ram` + 1 GB); `null`, wenn nicht messbar oder gestoppt |
| `players` | **Rust:** `null` (unbekannt oder gestoppt) oder `{online, max, map, name, names: [..]}`, etwa alle 10 s beim Server selbst erfragt (A2S, bei Minecraft Server List Ping). Alle Texte stammen vom Server und sind nicht vertrauenswürdig. `names` kann leer oder kürzer als `online` sein |
| `problem` | **Rust:** warum der letzte Lauf ungewollt endete, zurzeit nur fehlender RAM; sonst `null`. Gilt bis zum nächsten Start |
| `java`, `installed`, `loader`, `pack` | `pack`: `{title, version, slug, missing?: [{name, url}]}` |
| `autostart` | nach einem Neustart des Rechners wieder starten, wenn der Server vorher lief; fehlt = an |
| `appid`, `mod`, `beta`, `autoupdate` | nur Steam; `autoupdate` fehlt = an |
| `rights` | **Rust:** Rechte des Anfragenden an diesem Server, bei Admins alle |
| `cmd`, `backup_path`, `backup_src` | nur für Admins |
| `steam` | nur für Admins: `""` anonym, `own` eigenes Konto, `other` Konto eines anderen Profils |

**POST `/api/servers`** `{name, type, game, version, port, ram, cores, mem, java, cmd, eula, appid, mod, beta, account, pack}`. Legt an und installiert im Hintergrund (`installing`, danach `stopped`; Fehler stehen in der Konsole als „[Panel] Fehler: …“, bei Erfolg „[Panel] Installation fertig.“). `manual` lädt nichts.
- 409 „Name existiert schon“. 400: Name, unbekannter Typ, Port außerhalb 1 bis 65535 (leer ist erlaubt), Minecraft ohne `eula: true`, Version nicht `[0-9.]+` (außer `manual` und mit `pack`).
- Steam, 400: `appid` nicht 1 bis 10 Ziffern, leeres `cmd`, `mod` oder `beta` mit unerlaubten Zeichen. `account: true` lädt mit dem Steam-Konto des Anlegenden.
- `pack`: Modrinth-Projekt oder `upload:<16 Hexziffern>` aus `POST /api/modpacks`; bestimmt Typ, Version und Loader. Unbekannt: 400, abgelaufen oder nichts Passendes: 404. Es bleibt kein halber Server zurück.
- **Rust:** fehlendes oder unsinniges `ram` gibt schon hier 400. Fehlt bei Steam das Feld `ports`, gelten die Ports aus der Spielbeschreibung; ein leerer Text heißt weiter: keine.

**GET `/api/servers/{n}/log`** → `{log, state, backup, ver, cpu, used, limit, cpucores}`. `log`: die letzten 400 Zeilen; `backup`: Es läuft gerade ein Backup oder eine Wiederherstellung. **Rust:** dazu `rights`, `players` und `problem` wie in der Serverliste; ohne `console` ist `log` leer.

**POST `/api/servers/{n}/…`**

| Aktion | Felder | Verhalten |
|---|---|---|
| `start` | – | 409, wenn nicht gestoppt. 400: `server.jar` fehlt (manual ohne `cmd`), Port fehlt bei `{PORT}` im Startbefehl, Forge-Dateien fehlen. Trägt Port und gemerkte Config ein. Steam: erst Update (`updating`), außer `autoupdate` ist aus oder der Server lädt über das Konto eines anderen („Update übersprungen“) |
| `stop` | – | Minecraft: Befehl `stop`, Steam: SIGINT. **Rust:** Hat das Spiel einen eigenen Befehl zum Beenden, bekommt es den; reagiert es 60 s lang nicht, folgt SIGINT. Bricht einen Neustart ab. Gestoppt: kein Fehler. Während eines Backups 409 |
| `restart` | – | `restarting`, ohne zwischendurch `stopped` zu zeigen; startet auch einen gestoppten Server. Während eines Backups oder einer Installation 409 |
| `kill` | – | sofort beenden (`stopping`, dann `stopped`); gestoppt: kein Fehler |
| `cmd` | `cmd` | Konsolenbefehl. `stop` und `/stop` (bei Steam der Befehl aus der Spielbeschreibung) zählen wie die Aktion `stop`. **Rust:** gestoppt gibt 409, die alte Fassung meldet Erfolg |
| `install` | – | Serverdateien neu laden, Welt und eigene Dateien bleiben. Muss gestoppt sein. 403 bei Steam-Konto eines anderen Admins |
| `delete` | – | Muss gestoppt sein. Entfernt Ordner, Zuweisungen und Steam-Zuordnung; Backups bleiben |
| `command` | `cmd` | Startbefehl von Steam- und eigenen Servern ersetzen, wirkt ab dem nächsten Start |
| `port` | `port, ram, cores, autostart?, autoupdate?` | auch bei laufendem Server, wirkt ab dem nächsten Start. 400 bei Unsinn, Minecraft braucht `ram`. Leere `cores` = unbegrenzt |
| `version` | `version` | Muss gestoppt sein. 400 „Version nicht verfügbar“, wenn nicht in der Versionsliste. Installiert danach neu |
| `steam` | `use` | nur Typ `steam` (sonst 400), muss gestoppt sein. `true`: über das eigene Konto laden, `false`: anonym |

**Rust:** Unbekannte Aktionen geben 404; die alte Fassung meldet Erfolg.

## Config und Spieler
Dieser Abschnitt gilt für Minecraft und `manual`. Bei Steam 400 „Nur für Minecraft-Server“; in Rust nur noch bei `/players`, für den Rest siehe „Steam-Spiele“.

**GET `/config`** → `[{key, label, type, options, value, hint, pending}]`. `type`: `bool`, `text`, `select` (`options` = Liste) oder `int` (`options` = `[min, max]`). `value` ist immer Text, bei `white-list` ohne Entscheidung `null`. `pending`: gemerkt, wirkt nach dem Neustart. Einträge und Texte: `PROPS` in der alten Fassung. `pvp`, `allow-nether`, `spawn-monsters` und `enable-command-block` gibt es nur vor 1.21.9 und bei `manual`. Hat Minecraft die Datei schon geschrieben (`level-name` vorhanden), erscheinen nur Einträge, die darin stehen.

**POST `/config`** `{key: value, …}` → `{restart: bool}`. Alles oder nichts: ein unbekannter Eintrag oder ungültiger Wert gibt 400. Texte bis 300 Zeichen ohne Steuerzeichen. Gestoppt wird sofort geschrieben, übrige Zeilen der Datei bleiben. Sonst merkt sich das Panel die Werte bis zum nächsten Start (`restart: true`); `white-list` schaltet laufend sofort um. Maskierung wie Java-Properties, Zeichen außerhalb von ASCII als `\uXXXX`.

**GET `/players`** → `{enabled, whitelist: [{name, reason}], banned: [{name, reason}]}`; `enabled` ist `null`, solange die Whitelist nie entschieden wurde. Beschädigte Listen gelten als leer.

**POST `/players`** `{list: "whitelist"|"banned", name, reason?, remove?}`
- 400: unbekannte Liste, Name nicht `[A-Za-z0-9_]{1,16}`. 409: steht schon oder nicht auf der Liste, oder der Server startet oder stoppt gerade.
- Gestoppt: Schreibweise und UUID kommen von Mojang (404 unbekannter Spieler, 502 Mojang gestört), bei `online-mode=false` UUID v3 aus `OfflinePlayer:<Name>`. Laufend: Konsolenbefehl und auf die Datei warten, 502 wenn der Server nicht folgt.
- `reason`: Steuerzeichen werden Leerzeichen, höchstens 200 Zeichen.

## Steam-Spiele
**Rust.** Grundlage sind die Spielbeschreibungen (SPIELE.md). Ein Spiel ohne Beschreibung hat eine leere Config und keine Listen.

**GET `/game`** → `{checked, notes: [Text], commands: [{label, cmd}], lists: [{key, label, id}], saves, stop, has_config}`. Ändert sich nur mit dem Programm, einmal je Server fragen genügt. `checked`: `real`, `docs` oder `null` (keine Beschreibung). `commands` ist ohne das Recht `command` leer, `lists` ohne `players`. `{text}` in `cmd` ersetzt die Oberfläche durch eine Eingabe. `saves`: Ordner mit dem Spielstand oder `null`. `stop`: Der Server wird über einen eigenen Befehl beendet.

**GET `/config`** → wie bei Minecraft, dazu:

| Feld | Inhalt |
|---|---|
| `group` | Überschrift; die Einträge kommen schon danach sortiert |
| `type` | zusätzlich `float` und `password` |
| `options` | bei `select` `[["wert", "Anzeige"], …]`, bei `int` und `float` `[min, max]`, fehlende Grenze `null` |
| `custom` | bei `select`: eigene Werte sind erlaubt |
| `value` | immer Text, bei `bool` immer `true` oder `false`. `null`: nicht eingetragen oder unlesbar |
| `default` | was das Spiel ohne Eintrag nimmt, `null` unbekannt |

Einstellungen, in die das Panel den Port einträgt, fehlen. 400, wenn eine Config-Datei beschädigt, größer als 1 MB oder ein Verweis nach draußen ist; der Text nennt die Datei.

**POST `/config`** `{key: value, …}` → `{restart: bool}`, nur geänderte Einstellungen schicken. Alles oder nichts.
- Leer heißt bei `int`, `float` und `select` „nicht festgelegt“: Der Eintrag verschwindet aus der Datei. Geht das nicht, kommt `default` hinein, ohne `default` 400. Bei `text` und `password` ist leer ein Wert, nur im Startbefehl verschwindet auch dort das Argument.
- Zeichen, die sich in einem Format nicht sicher schreiben lassen, geben 400 mit Grund. Im Startbefehl sind das `"`, `;` (außer bei Argumenten wie `-mod=`), `\` am Ende und Wörter, die mit `-`, `+` oder `/` beginnen, je nach Form auch `=`, `?` und `#`.
- Laufender Server: vorgemerkt (`pending`, `restart: true`) und direkt vor dem nächsten Start eingetragen. Klappt das nicht, startet der Server trotzdem, die Konsole nennt den Grund, die Vormerkung bleibt.
- 409, solange der Server installiert, aktualisiert oder ein Backup zurückspielt. 400, wenn die Einstellung aus einer mitgelieferten Datei entsteht und das Spiel noch nicht geladen ist.
- Im Protokoll stehen Passwörter nur als „Passwort geändert“.

**GET `/lists`** → `{key: {label, id, entries: [Text]}}`. `id`: `steamid64`, `steamid` oder `name`.

**POST `/lists`** `{list, value, remove?}` → `{restart: bool}` (`true`: Der Server läuft und liest die Datei meist erst beim nächsten Start). Schreibt sofort, Kommentare bleiben. 400: unbekannte Liste, Wert passt nicht zu `id` (`steamid64`: 17 Ziffern ab 7656, `steamid`: `STEAM_0:1:23` oder `[U:1:46]`, `name`: höchstens 64 Zeichen). Entfernen geht mit allem, was in der Liste steht. 409: steht schon oder nicht darin.

## Dateien
Pfade sind relativ zum Serverordner. Alles, was hinausführt (auch über Symlinks), gibt 400 „Ungültiger Pfad“.

- **GET `/files?path=`** → Ordner: `{dir: ["config/", "a.txt", …]}` (sortiert, Ordner mit `/`), Datei: `{text}`. Über 500 000 Bytes 400.
- **POST `/save`** `{path, text}`.
- **POST `/upload`** Formular `file`, `path` (Zielordner). Vom Dateinamen zählt nur der letzte Teil.
- **POST `/import`** Formular `file`: `.jar` wird `server.jar`, `.zip` wird entpackt (ein gemeinsamer Oberordner und `__MACOSX/` fallen weg, `eula.txt` wird gesetzt). Muss gestoppt sein, andere Endungen 400.
- **Rust:** Nicht Vorhandenes gibt 404 oder 400, eine beschädigte ZIP 400 (alte Fassung: 500 samt vollem Pfad). Einstellungen des Panels liegen nicht im Serverordner. Auch Dateien, die das Panel selbst liest oder schreibt (`server.properties`, `mods/*.jar`, `whitelist.json`), dürfen keine Symlinks nach draußen sein.

## Mods und Modpacks
Suchergebnis: `{hits: [{id, title, desc, icon, author, downloads, slug, loaders: ["Fabric", …]}], total, next}`, 24 je Seite, `next` ist der nächste `offset` oder `null`. `offset` keine Zahl: 400.

- **GET `/api/servers/{n}/mods?q=&offset=`** Modrinth-Suche passend zu Typ und Version: Paper Plugins, Fabric, Forge und NeoForge Mods ohne reine Client-Mods. Andere Typen 400.
- **POST `/api/servers/{n}/mods`** `{id, title?}` installiert die neueste passende Version samt Pflicht-Abhängigkeiten nach `mods/` oder `plugins/` → `{missing: [Titel…]}` (Abhängigkeiten ohne passende Version). 404 „Keine passende Version gefunden“. **Rust:** Prüfsumme von Modrinth prüfen; die alte Fassung tut das hier nicht.
- **GET `/api/modpacks?q=&loader=&version=&offset=`** Modrinth-Suche nach Modpacks.
- **POST `/api/modpacks`** Formular `file` oder JSON `{url}` → `{id: "upload:…", title, slug, game, loaders}`. Formate: Modrinth `.mrpack`, CurseForge-ZIP, Export aus Prism Launcher oder MultiMC. Links: direkte Adresse, modrinth.com, curseforge.com, `curseforge://install?addonId=&fileId=`. Alles Unbrauchbare 400 mit Grund (Quilt, Technic, vor 1.18, Vorabversion, beschädigt, fehlender CurseForge-Schlüssel, Link nicht erreichbar). Uploads verfallen nach einem Tag.
- **POST `/api/servers/{n}/modpack`** `{id, title?}` nur mit Fabric, Forge, NeoForge (400), muss gestoppt sein. 409, wenn ein Upload eine andere Version oder einen anderen Loader braucht und es schon eine Welt gibt. Läuft als `installing`, ein Fehler steht als „[Panel] Modpack fehlgeschlagen: …“ in der Konsole und lässt den Server unverändert.

Regeln beim Einbau: Downloads nur per HTTPS von `cdn.modrinth.com`, `github.com`, `raw.githubusercontent.com`, `gitlab.com`, `edge.forgecdn.net`, `mediafilez.forgecdn.net`, `mediafiles.forgecdn.net` und nur mit passender Prüfsumme. Pfade dürfen nicht aus dem Ordner führen. `server-overrides` schlägt `overrides`. Welt, `server.properties`, `eula.txt`, `server.jar`, Spielerlisten und Panel-Dateien bleiben unberührt; bisherige Mods und ersetzte Dateien landen in `vor-modpack-<Zeit>/`. Bei CurseForge und Prism kommen reine Client-Mods nach `mods-nur-client/`, Client-Ordner fallen weg. Von CurseForge gesperrte Dateien stehen in `pack.missing`.

- **GET `/api/curseforge`** → `{set: bool}` für das eigene Profil. **POST** `{key}` prüft den Schlüssel bei CurseForge (400, wenn abgelehnt), leer löscht ihn. Der Schlüssel wird nie ausgegeben.

## Backups
- **GET `/backups`** → `{path, src, minecraft, busy, last: {ok, text} | null, list: [{name, size, time, auto}]}`. Neueste zuerst; `auto`: Sicherung vor einer Wiederherstellung. **Rust:** `path` und `src` sind nur für Admins gefüllt, sonst leer; dazu `every`, `keep` (siehe `plan`) und `next` (nächstes automatisches Backup, geschrieben wie `time`, oder `null`). Name: `<server>_JJJJ-MM-TT_hh-mm-ss[_vor-wiederherstellung].tar.gz`.
- **GET `/backups/{file}`** → Datei als Anhang. 400 bei ungültigem Namen, 404 wenn nicht da.
- **POST `/backups`** `{do, …}`, unbekanntes `do` 400:
  - `run`: im Hintergrund, Ergebnis in `last`. Minecraft: Ordner `<level-name>`, `_nether` und `_the_end`; laufend mit `save-off`, `save-all flush`, `save-on`. Steam ohne bekannten Ordner 400; ohne eigene Quelle gilt in Rust `saves` aus der Spielbeschreibung. Läuft schon eines: 409. **Rust:** Paper 26 schreibt „System chat: Saved the game“; die alte Fassung sucht nur `]: Saved the game` und wartet dort 120 s vergeblich.
  - `restore` `{file}`: muss gestoppt sein, sichert vorher den jetzigen Stand. Beschädigte oder fremde Archive lassen die Welt unverändert.
  - `delete` `{file}`.
  - `settings` `{path, src}`: `path` absolut und außerhalb von Serverordnern, Kontendaten und Quelle, leer = Vorgabe; `src` relativ zum Serverordner oder `~/…` (Heimordner der Spiele), leer = automatisch. Verboten sind Panel-Dateien und -Ordner. 400 mit Grund.
  - `plan` `{every, keep}` (nur Rust, Recht `restore`): `every` Abstand automatischer Backups in Minuten, 10 bis 525600, 0 = aus; `keep` so viele Backups bleiben höchstens, 0 = alle, höchstens 1000.

## Steam-Konto
Gilt nur für das eigene Profil.
- **GET `/api/steam`** → `{user, step, source, again, error, log}`. `user`: angemeldetes Konto oder `null`. `step`: `null`, `busy`, `code`, `confirm` (Bestätigung am Handy), `ok`, `error`. `source`: `app` oder `mail`, `again`: letzter Code war falsch.
- **POST `/api/steam`** `{user, password}` startet die Anmeldung. 400: Name nicht `[A-Za-z0-9_]{2,64}`, Passwort leer, über 256 Zeichen oder mit Steuerzeichen. 409: Anmeldung läuft oder schon ein Konto da. Das Passwort geht nur über die Eingabe an SteamCMD, nie als Argument, und wird nicht gespeichert.
- **POST `/api/steam/code`** `{code}`: 4 bis 8 Buchstaben oder Ziffern (400), 409 wenn Steam gerade keinen erwartet.
- **POST `/api/steam/cancel`** bricht ab („Anmeldung abgebrochen.“).
- **POST `/api/steam/logout`** meldet ab und löscht die gespeicherte Anmeldung. 409, solange das Konto gerade benutzt wird. Ohne Konto kein Fehler.

Accountname und Steam-ID erscheinen nie in der Konsole eines Servers.
