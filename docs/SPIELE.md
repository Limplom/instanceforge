# Spielbeschreibungen (`games/<Schlüssel>.json`)

Je Steam-Spiel eine Datei. Der Dateiname ist der Schlüssel aus `web/games.js` (`sdtd.json`, `rust.json`). Sie sagt dem Panel, was einstellbar ist, wo es steht, was angezeigt werden kann, wo die Welt liegt und wie man den Server sauber stoppt. Die Dateien werden ins Programm eingebettet. Spiele ohne Datei laufen weiter wie bisher (nur Startbefehl und Dateimanager).

Dateien, die mit `_` beginnen, sind Vorlagen für `extends` (`_source.json`, `_goldsrc.json`) und kein eigenes Spiel.

```json
{
  "extends": "_source",
  "checked": "real",
  "sources": ["https://…"],
  "files": {
    "main": { "path": "serverconfig.xml", "format": "xml-property", "create": "Inhalt, falls die Datei fehlt" }
  },
  "settings": [
    { "key": "ServerName", "label": "Servername", "group": "Allgemein", "type": "text", "in": "main", "name": "ServerName", "default": "Mein Server", "hint": "…" }
  ],
  "query": { "port": "+1" },
  "ports": "+1, +2",
  "saves": "saves",
  "stop": "quit",
  "commands": [ { "label": "Welt speichern", "cmd": "save" }, { "label": "Nachricht an alle", "cmd": "say {text}" } ],
  "lists": [ { "key": "admins", "label": "Admins", "file": "adminlist.txt", "id": "steamid64" } ],
  "notes": ["…"]
}
```

Jedes Feld außer `checked` und `sources` darf fehlen.

| Feld | Bedeutung |
|---|---|
| `extends` | Vorlage übernehmen. `files` und Einzelfelder werden überschrieben, `settings`, `commands`, `lists`, `notes` angehängt; gleicher `key` (bzw. `label` bei Befehlen) ersetzt den Eintrag der Vorlage. `"remove": ["key", …]` lässt Einstellungen der Vorlage weg. |
| `checked` | `real`: Schlüssel an der echten Datei oder Ausgabe des Servers geprüft. `docs`: nur nach offizieller Dokumentation. |
| `sources` | Adressen, aus denen die Angaben stammen. |
| `files` | Config-Dateien. `path` relativ zum Serverordner (auch `HOME` ist der Serverordner). `create`: Inhalt, wenn die Datei fehlt; `create_from`: stattdessen diese mitgelieferte Datei kopieren. Ohne beides legt das Panel eine leere Datei an, wenn das Format das hergibt. |
| `query` | A2S-Abfrage (Steam-Serverabfrage, UDP) für Spielerzahl, Karte, Name. `port`: `+0` ist der Hauptport, `+1` der danach, `27015` fest, `"arg:-QueryPort="` steht im Startbefehl. `kind`: `a2s` (Standard), `unreal2` (Killing Floor, Red Orchestra) oder `assetto` (Assetto Corsa). Weglassen, wenn das Spiel nichts davon beantwortet. |
| `ports` | Weitere Ports, die von außen erreichbar sein müssen, gleiche Schreibweise wie in den Servereinstellungen. RCON, Telnet und Web-Verwaltung nicht. |
| `saves` | Ordner mit dem Spielstand, relativ zum Serverordner, als Vorschlag für Backups. Weglassen, wenn das Spiel keinen hat. |
| `stop` | Konsolenbefehl zum sauberen Beenden. Nur angeben, wenn der Server Befehle über die Standardeingabe annimmt. Ohne Angabe schickt das Panel SIGINT. |
| `terminal` | `true`: Der Server liest Befehle nur von einem Terminal (Source). Das Panel stellt dann eines bereit. |
| `windows_package` | `true`: Steam bietet den Server nur für Windows an, das Paket enthält aber auch den Linux-Server (Assetto Corsa). |
| `mods` | Woher das Panel Mods holt: `{"source": "workshop", "app": <App-ID des Spiels>, "layout": "gmod", "zomboid", "ark", "arma3" oder "dayz"}`, `{"source": "umod"}` oder `{"source": "thunderstore", "community": "valheim"}`. Siehe `src/addons.rs`. |
| `prepare` | Shell-Befehl direkt vor dem Start, um Spieldateien zu reparieren, Speichergrenzen einzutragen oder einen Mod-Lader einzuhängen. Läuft im Container in derselben Shell wie der Startbefehl: Ein `cd` gehört in Klammern, `(cd …)`. |
| `commands` | Nützliche Konsolenbefehle als Knöpfe, nur bei Servern mit Standardeingabe. `{text}` fragt nach einer Eingabe. |
| `lists` | Textdateien mit einem Eintrag je Zeile (Admins, Gebannte, Whitelist). `id`: `steamid64`, `steamid` oder `name`. Andere Aufbauten weglassen. |
| `notes` | Kurze Hinweise, die man vor dem ersten Start wissen muss (Lizenzdatei, Token, eigener Schritt). Höchstens drei. |

## Einstellungen
| Feld | Bedeutung |
|---|---|
| `key` | Eindeutig im Spiel, `[A-Za-z0-9_.-]+`. |
| `label`, `hint` | Deutsch, kurz, so wie ein Spieler es sagen würde. `hint` nur, wenn das Label nicht reicht. |
| `group` | Überschrift. Zuerst `Allgemein`, dann `Spielregeln`, `Welt`, `Leistung`, `Netzwerk`, bei Bedarf eigene. |
| `type` | `text`, `password`, `int`, `float`, `bool`, `select`. |
| `min`, `max` | Bei `int` und `float`, wenn bekannt. `max` bei `text`: so viele Zeichen sind erlaubt, sonst 300. |
| `options` | Bei `select`: `[["wert", "Anzeige"], …]`. |
| `custom` | `true` bei `select`: eigene Werte sind erlaubt (z. B. Workshop-Karten). |
| `true`, `false` | Schreibweise bei `bool`, Standard `true` / `false`, sonst z. B. `"1"` / `"0"`. |
| `default` | Wert, den das Spiel nimmt, wenn nichts eingetragen ist. Weglassen, wenn unbekannt. |
| `in` | Schlüssel aus `files` oder `cmd` für den Startbefehl. |
| `name` | Name in der Datei, wenn er von `key` abweicht. |
| `section` | Abschnitt bei `ini`. |
| `arg` | Bei `in: "cmd"`, siehe unten. |

### Dateiformate
| `format` | Aufbau | `name` |
|---|---|---|
| `ini` | `[Abschnitt]`, `Name=Wert`, auch ohne Abschnitte (`section` fehlt) | Name |
| `cfg` | Source, GoldSrc, Rust: `name "Wert"`, Kommentare `//` | Name |
| `json` | JSON | Pfad mit Punkten, `Cluster.Name`, Zahl für Listenplatz |
| `xml-property` | `<property name="…" value="…"/>` | Name |
| `xml` | `<A><B>Wert</B></A>` | Pfad `A/B`, Attribut `A/B@attr` |
| `ue-struct` | eine INI-Zeile `Schlüssel=(A=1,B="x")` wie bei Palworld | `Schlüssel.A` |
| `space` | `Name Wert` je Zeile, ohne Anführungszeichen | Name |
| `lua` | `Name = Wert,` in einer Tabelle. Aufrufe und Rechnungen (`Vector3( 1, 2 )`) bleiben stehen, sind aber nicht einstellbar | Pfad mit Punkten |
| `bohemia` | Arma, DayZ: `name = "Wert";`, `class A { … };`. Listen (`motd[] = {…};`) bleiben stehen, sind aber nicht einstellbar | Pfad mit Punkten, `Missions.DayZ.template` |
| `sii` | SCS: ` name: "Wert"` | Name |

Zeilen, die das Panel nicht kennt, Kommentare und Reihenfolge bleiben erhalten. Passt eine Datei in keines der Formate: im Abschlussbericht melden, nicht hinbiegen.

### Startbefehl (`in: "cmd"`)
Geändert wird das Argument im gespeicherten Startbefehl, der Rest bleibt.

| `arg` | Beispiel | Form |
|---|---|---|
| `-name` | `-name 'Mein Server'` | eigenes Wort danach (`+hostname`, `-maxplayers`) |
| `-Port=` | `-Port=7777` | endet auf `=` |
| `?MaxPlayers=` | `Karte?MaxPlayers=40?listen` | Teil einer Unreal-Adresse |
| `@1`, `@2` | `TheIsland?…` | erstes, zweites Wort nach dem Programm (ohne `env -C … NAME=WERT`), bei Unreal-Adressen nur bis zum ersten `?` |
| `-crossplay` mit `type: "bool"` | `-crossplay` | steht da oder nicht. Mit `true` und `false` in der Beschreibung (`"1"`, `"0"`) ist es stattdessen ein Wert dahinter |
| `-modifier combat` | `-modifier combat hard -modifier raids none` | genau ein Leerzeichen: zwei Wörter hintereinander, der Wert ist das Wort danach. Bei `type: "bool"` steht das Paar da oder nicht (`-setkey nomap`) |

Port, RAM und CPU-Kerne sind keine Einstellungen, die verwaltet das Panel. Kann das Spiel den Hauptport nur aus der Config-Datei lesen, bekommt die Einstellung `"port": true`: Das Panel trägt dort vor jedem Start den Port ein und zeigt sie nicht an. Bezieht sie sich auf einen der weiteren Ports, `"port": "+1"`.

## Belege (`games/samples/<Schlüssel>/<path>`)
Zu jeder Datei mit `checked: "real"` gehört ein Auszug der echten Standarddatei: nur die Zeilen, die in den Einstellungen vorkommen, samt nötigem Drumherum, keine langen Kommentare. Ein Test liest alle Einstellungen daraus, ändert sie und prüft, dass sonst nichts anders ist.

## Auswahl
Nicht alles, was es gibt, sondern was Leute wirklich verstellen: meist 8 bis 30 je Spiel. Servername, Passwort, Spielerzahl, Karte, Modus, Schwierigkeit, Welt-Name und Seed, die üblichen Regler (XP, Beute, Tag/Nacht, PvP), Speicherabstand. Den Rest erreicht man über „Dateien“. Lieber weglassen als raten.
