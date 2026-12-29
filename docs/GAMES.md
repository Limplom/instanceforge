# Game descriptions (`games/<key>.json`)

One file per Steam game, plus `bedrock.json` and `pumpkin.json` for the Minecraft servers without Java. The file name is the key from `web/games.js` (`sdtd.json`, `rust.json`). It tells the panel what can be configured, where it is stored, what can be displayed, where the world is and how to stop the server cleanly. The files are embedded in the program. Games without a file still work, with just the start command and the file manager.

Files starting with `_` are templates for `extends` (`_source.json`, `_goldsrc.json`), not games of their own.

```json
{
  "extends": "_source",
  "checked": "real",
  "sources": ["https://…"],
  "files": {
    "main": { "path": "serverconfig.xml", "format": "xml-property", "create": "content if the file is missing" }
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

Every field except `checked` and `sources` may be omitted. Texts shown to users (`label`, `hint`, `group`, `notes`) are written in German and translated in `web/games-en.json`, see [LANGUAGES.md](LANGUAGES.md).

| Field | Meaning |
|---|---|
| `extends` | Use a template. `files` and single fields are overwritten; `settings`, `commands`, `lists` and `notes` are appended; an entry with the same `key` (or `label` for commands) replaces the template's entry. `"remove": ["key", …]` drops settings of the template. |
| `checked` | `real`: keys were checked against the server's real file or output. `docs`: based on official documentation only. |
| `sources` | Addresses the information comes from. |
| `files` | Config files. `path` is relative to the server folder (`HOME` is the server folder too). `create`: content if the file is missing; `create_from`: copy this shipped file instead. Without either, the panel creates an empty file if the format allows it. |
| `query` | A2S query (Steam server query, UDP) for player count, map and name. `port`: `+0` is the main port, `+1` the one after it, `27015` is fixed, `"arg:-QueryPort="` is taken from the start command. `kind`: `a2s` (default), `unreal2` (Killing Floor, Red Orchestra) `assetto` (Assetto Corsa), `java` (Minecraft server list ping) or `nethernet` (Minecraft Bedrock, HTTP). Omit it if the game answers none of these. |
| `ports` | Further ports that must be reachable from outside, written as in the server settings. Not RCON, Telnet or web administration. |
| `saves` | Folder with the saved game, relative to the server folder, suggested for backups. Omit it if the game has none. |
| `stop` | Console command for a clean shutdown. Only set it if the server accepts commands on standard input. Without it, the panel sends SIGINT. |
| `terminal` | `true`: the server only reads commands from a terminal (Source). The panel then provides one. |
| `windows_package` | `true`: Steam offers the server for Windows only, but the package also contains the Linux server (Assetto Corsa). |
| `mods` | Where the panel gets mods: `{"source": "workshop", "app": <the game's app ID>, "layout": "gmod", "zomboid", "ark", "arma3" or "dayz"}`, `{"source": "umod"}` or `{"source": "thunderstore", "community": "valheim"}`. See `src/addons.rs`. |
| `prepare` | Shell command right before the start, to repair game files, enter memory limits or hook in a mod loader. It runs in the container, in the same shell as the start command: put a `cd` in parentheses, `(cd …)`. |
| `commands` | Useful console commands as buttons, only for servers with standard input. `{text}` asks for input. |
| `lists` | Text files with one entry per line (admins, banned players, whitelist). `id`: `steamid64`, `steamid` or `name`. A file ending in `.json` is a list of objects with `name` (Minecraft Bedrock). `reload`: console command that makes a running server read the list again. Omit other layouts. |
| `notes` | Short notes people need to know before the first start (license file, token, a manual step). Three at most. |

## Settings
| Field | Meaning |
|---|---|
| `key` | Unique within the game, `[A-Za-z0-9_.-]+`. |
| `label`, `hint` | German, short, the way a player would say it. `hint` only if the label is not enough. |
| `group` | Heading. First `Allgemein` (general), then `Spielregeln` (rules), `Welt` (world), `Leistung` (performance), `Netzwerk` (network), plus your own if needed. |
| `type` | `text`, `password`, `int`, `float`, `bool`, `select`. |
| `min`, `max` | For `int` and `float`, if known. `max` for `text`: number of characters allowed, otherwise 300. |
| `options` | For `select`: `[["value", "display"], …]`. |
| `custom` | `true` for `select`: custom values are allowed (e.g. workshop maps). |
| `true`, `false` | Spelling for `bool`, default `true` / `false`, otherwise e.g. `"1"` / `"0"`. |
| `default` | The value the game uses if nothing is set. Omit it if unknown. |
| `in` | Key from `files`, or `cmd` for the start command. |
| `name` | Name in the file if it differs from `key`. |
| `section` | Section for `ini` and `toml` (there also `a.b`). |
| `before` | Only with `port`: text in front of the port, e.g. `0.0.0.0:`. |
| `address` | `true`: the panel enters the address of this computer before each start until someone enters a different one. |
| `arg` | For `in: "cmd"`, see below. |
| `mods` | The setting loads content from elsewhere or decides which mods run, see below. |

### Settings that load mods (`mods`)
Mods run their own code in the container. Changing such a setting therefore requires the right `mods` in addition to `config`.

| `mods` | Requires the right |
|---|---|
| `always` | every change, also clearing it (mod lists, Workshop collections, addresses of maps) |
| `own` | every value that is not in `options` (a game mode or map that can only come from a mod) |
| `workshop` | values that point into the Workshop (`workshop/123`, `UGC123`). Needed for every `+map`, because Source games download such maps themselves. Names of maps already on the server stay free |

The test `fields_that_load_mods_are_marked` reports settings whose name or text sounds like mods, the Workshop or downloads and that lack `mods`. If such a setting loads nothing on the server, add it to `HARMLESS` in `src/games/tests.rs` with the reason.

### File formats
| `format` | Structure | `name` |
|---|---|---|
| `ini` | `[Section]`, `Name=Value`, also without sections (omit `section`) | name |
| `cfg` | Source, GoldSrc, Rust: `name "value"`, comments `//` | name |
| `json` | JSON | path with dots, `Cluster.Name`, a number for a list position |
| `xml-property` | `<property name="…" value="…"/>` | name |
| `xml` | `<A><B>value</B></A>` | path `A/B`, attribute `A/B@attr` |
| `toml` | `key = value` under `[section]` | `key` |
| `ue-struct` | one INI line `Key=(A=1,B="x")` as in Palworld | `Key.A` |
| `space` | `Name value` per line, without quotes | name |
| `lua` | `Name = value,` in a table. Calls and calculations (`Vector3( 1, 2 )`) are left alone but cannot be configured | path with dots |
| `bohemia` | Arma, DayZ: `name = "value";`, `class A { … };`. Lists (`motd[] = {…};`) are left alone but cannot be configured | path with dots, `Missions.DayZ.template` |
| `sii` | SCS: ` name: "value"` | name |

Lines the panel does not know, comments and the order are preserved. If a file fits none of the formats, say so in the issue or pull request instead of forcing it.

### Start command (`in: "cmd"`)
Only the argument in the stored start command is changed, the rest stays.

| `arg` | Example | Form |
|---|---|---|
| `-name` | `-name 'My server'` | separate word after it (`+hostname`, `-maxplayers`) |
| `-Port=` | `-Port=7777` | ends with `=` |
| `?MaxPlayers=` | `Map?MaxPlayers=40?listen` | part of an Unreal address |
| `@1`, `@2` | `TheIsland?…` | first, second word after the program (not counting `env -C … NAME=VALUE`); for Unreal addresses only up to the first `?` |
| `-crossplay` with `type: "bool"` | `-crossplay` | present or not. With `true` and `false` in the description (`"1"`, `"0"`) it is a value after it instead |
| `-modifier combat` | `-modifier combat hard -modifier raids none` | exactly one space: two words in a row, the value is the word after them. With `type: "bool"` the pair is present or not (`-setkey nomap`) |

Port, RAM and CPU cores are not settings; the panel manages them. If the game can only read its main port from the config file, that setting gets `"port": true`: the panel enters the port there before every start and does not show the setting. If it refers to one of the further ports, use `"port": "+1"`. The panel then always opens that port, so it does not have to be listed under `ports`.

## Evidence (`games/samples/<key>/<path>`)
Every file with `checked: "real"` needs an excerpt of the real default file: only the lines used in the settings and what is needed around them, no long comments. A test reads all settings from it, changes them and checks that nothing else changed.

## What to include
Not everything that exists, but what people really change: usually 8 to 30 per game. Server name, password, player count, map, mode, difficulty, world name and seed, the usual sliders (XP, loot, day/night, PvP), save interval. Everything else can be reached through “Files”. Leave something out rather than guess.
