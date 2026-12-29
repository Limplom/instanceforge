# HTTP interface

It grew out of an earlier Python panel, the “old version”. What is different today is marked **Rust:**. Everything is checked by `tests/run.py` (usage in `tests/README.md`).

The server answers with German texts; the web interface translates them. German texts are quoted here exactly as they are sent, followed by their meaning.

## Basics
- Requests and responses are JSON (UTF-8), uploads use `multipart/form-data`. Success is always **200**; where no response is given below, it is `{}`.
- Errors: a fitting status code and `{"error": "<German text>"}`. The interface shows this text, translated.
- Order of checks: `X-Panel` (403), sign-in (401 `Bitte anmelden`, please sign in), someone else's server (404), role (403 `Dafür brauchst du Admin-Rechte`, admin rights needed) or right on the server (**Rust:** 403 `Dafür fehlt dir auf diesem Server die Berechtigung`, no permission on this server), then the call itself.
- After signing in, every request needs the session cookie **and** `X-Key: <key from the sign-in>`, otherwise 401. Exceptions: `/img/{key}` and downloads with `?link=`.
- Every `POST` needs `X-Panel: 1`, including sign-in. Only the interface's own files and `POST /api/login` work without being signed in.
- Every response carries `x-web`, an identifier of the built-in interface. If it changes, an open tab reloads on the next page change.
- `{n}` is a server name: `[A-Za-z0-9_-]{1,32}`, otherwise 400 `Ungültiger Name` (invalid name). Unknown: 404 `Server nicht gefunden` (server not found). For normal users, other people's servers answer the same way.
- **Who may:** “all” = signed in (for `{n}` only assigned servers), “admin” = only the role `admin`. `start` and the like = admins and users with this right on the server, see “Rights on a server”. In the old version assigned users may always `start`, `stop`, `restart` and `console`, everything else is for admins only.
- **Rust:** malformed requests (not JSON, wrong types, missing fields) give 400; the old version often answers 500. Internal errors do not name paths.
- **Rust:** the panel's own 404 or 405 always has `{"error": …}`. The tests treat a response without this field, or a 501, as “endpoint still missing”.

## Overview
| Method and path | Who | Purpose |
|---|---|---|
| GET `/`, `/app.css`, `/app.js` and further modules | anyone | interface |
| POST `/api/login`, `/api/logout` | anyone / all | sign in, sign out |
| GET, POST `/api/me` | all | own account, choose appearance and language |
| POST `/api/password` | all | change own password |
| GET, POST `/api/twofactor` | all | own two-factor sign-in |
| GET, POST `/api/users` | admin | list, create, change, delete users |
| POST `/api/users/twofactor` | admin | turn off two-factor sign-in for someone else |
| POST `/api/access` | admin | assign servers (**Rust:** removed, 404) |
| GET, POST `/api/servers/{n}/users` | admin | **Rust:** access and rights per user |
| GET `/api/audit` | admin | activity log |
| GET `/api/stats` | admin | load of the machine |
| GET `/img/{key}` | all | game image `{key}.png` |
| GET `/api/versions/{kind}` | admin | Minecraft versions |
| GET `/api/servers` | all | server list |
| POST `/api/servers` | admin | create a server |
| GET `/api/servers/{n}/log` | all | console, state, load |
| POST `/api/servers/{n}/start`, `stop`, `restart`, `kill` | right of the same name | operate |
| POST `/api/servers/{n}/cmd` | `command` | console command |
| POST `/api/servers/{n}/install`, `delete`, `port`, `command`, `version`, `steam` | admin | manage |
| GET `/api/servers/{n}/game` | all | Rust: what the game can do (commands, lists, notes) |
| GET, POST `/api/servers/{n}/config` | `config` | server.properties, in Rust also the settings of Steam games |
| GET, POST `/api/servers/{n}/players` | `players` | whitelist, blacklist |
| GET, POST `/api/servers/{n}/lists` | `players` | Rust: lists of Steam games (admins, banned players) |
| GET `/api/servers/{n}/files`, POST `save`, `upload`, `import`, `remove` | `files` | files |
| GET `/api/servers/{n}/download?path=`, `/api/servers/{n}/download/{path}` | `files` | address of a download, the download itself |
| GET, POST `/api/servers/{n}/mods` | `mods` | search and install mods and plugins |
| GET `/api/servers/{n}/addons`, `addons/search?q=&offset=` | `mods` | mods for Steam games: installed entries, search only for Thunderstore and uMod |
| POST `/api/servers/{n}/addons` | `mods` | `do`: `add` (`id`: number, link, `Author-Name` or for uMod the plugin's name), `remove`, `update`, `parts` (`id`, `on`). Workshop only while the server is stopped, downloads in the background (`loading`). `restart`: only takes effect on the next start |
| GET, POST `/api/modpacks` | admin | search, upload or link modpacks |
| GET `/api/update` | admin | newer release, `{version, url, command}` or `{version: null}` |
| GET `/api/modpacks/loader` | admin | loader a modpack will use |
| POST `/api/servers/{n}/modpack` | admin | install a modpack into an existing server |
| GET, POST `/api/curseforge` | admin | own API key |
| GET, POST `/api/https` | admin | access from outside: `{domain}`, empty turns it off. GET: `available` (only with `install.sh`), `domain`, `state` (`off`, `busy`, `waiting`, `ready`, `error`), `error`, `detail` (message from Let's Encrypt), `points` (addresses behind the name), `local`, `port` |
| GET `/api/netguard` | admin | network protection: `available` (only with `install.sh`), `on`, `error`, `open` (exceptions, `address:port/tcp`), `skipped` (invalid lines of the file, `0`: the whole file) |
| GET, POST `/api/servers/{n}/backups` | `backup`, `restore`, admin | backups |
| GET `/api/servers/{n}/backups/{file}` | `backup` | download a backup |
| GET `/api/servers/{n}/backups/{file}/link` | `backup` | `{link}`: append as `?link=` to download without `X-Key`, valid for 60 s in this session |
| GET, POST `/api/steam`, POST `/api/steam/code`, `cancel`, `logout` | admin | own Steam account |

## Sign-in and users
**POST `/api/login`** `{name, password, code?}`. Wrong: after a 2 s delay 401 `Name oder Passwort falsch` (wrong name or password), the same for unknown names. Sets a session cookie (`HttpOnly`, `SameSite=Strict`) and answers `{key}`, the second secret of the session. If the account uses two-factor sign-in and `code` is missing or empty, a correct password gives 200 `{code: true}` without cookie or key: ask for the code and send all three together. Wrong code: 401 `Der Code ist falsch oder abgelaufen` (wrong or expired) or `Dieser Code wurde schon benutzt. …` (already used). Too many wrong codes: 429, see below.

**POST `/api/logout`**. **Rust:** the session ends on the server; the old version only deletes the cookie.

**GET `/api/me`** → `{name, role, mode, color, lang, version}`, `role` is `admin` or `user`, `version` is that of the panel. **POST** `{mode, color, lang}` saves appearance and language for the own profile, empty means automatic.

**POST `/api/password`** `{old, new}`. 400 `Altes Passwort falsch` (old password wrong), 400 `Passwort: mindestens 8 Zeichen` (at least 8 characters). The own session stays, all others of this account end. After 10 wrong passwords, here and at sign-in together, the address gets 429 for 15 minutes; attempts still running count too.

**GET `/api/twofactor`** → `{on, left}`, `left`: unused recovery codes.

**POST `/api/twofactor`** `{do, …}`, unknown `do` 400. Wrong password 400 `Passwort falsch`, wrong code 400.
- `begin` `{password}` → `{secret, qr}`: key in Base32 and the QR code as rows of `0` and `1` like for Steam. The only answer that ever contains the key. Nothing is turned on yet; it is valid for 15 minutes in this session. 409 if already on.
- `confirm` `{code}` → `{codes: [10 recovery codes]}`. Turns it on and ends all other sessions of the account. The recovery codes are shown only here.
- `codes` `{password, code}` → `{codes}`: new recovery codes, the old ones become invalid. Needs a code from the app.
- `off` `{password, code}`: a code from the app or a recovery code.

Codes follow RFC 6238 (SHA-1, 6 digits, 30 seconds). One step before and after the current one is accepted, each step only once. Recovery codes work once; spaces, dashes and capitals do not matter. Wrong codes count like wrong passwords for the address. In addition, after every 5 wrong codes the account accepts no codes from the app for 15 minutes, then 30 and so on up to a day (429); recovery codes still work. A new password lifts this lock.

**POST `/api/users/twofactor`** `{name}` turns it off for another account and ends its sessions. The same protection as for a new password: 403 for the main account, 400 for the own one, and the profile's Steam sign-in and CurseForge key are removed (409 while in use). 400 if it is not on.

**GET `/api/users`** → `[{name, role, main, twofactor, password, servers: [name…]}]`. **Rust:** `main` marks the main account created during installation. `password` is always `null`; passwords are only stored as Argon2id hashes.

**POST `/api/users`** `{name, role, password?, delete?}` creates or changes.
- 400: name not `[A-Za-z0-9_.-]{2,32}`, unknown role, new account without a password or with fewer than 8 characters, own account.
- 403: the main account. Only its owner can change its password (`/api/password`); nobody can demote or delete it.
- Without `password`, existing accounts keep the old one. A new role takes effect immediately (**Rust:** and ends all sessions of the account); a new password or deletion ends all sessions of the account. Two-factor sign-in stays on with a new password.
- Deleting, demoting, creating again and a new password set by someone else remove the profile's Steam sign-in and CurseForge key. If the Steam account is in use: 409.
- Deleting and changing to `admin` drop the server assignment. Steam servers of a deleted profile stay locked until an admin takes them over.

**POST `/api/access`** (old version only) `{name, servers: [name…]}` replaces the assignment. 400 for admins, unknown users, unknown servers or a wrong format. A server's assignment disappears with the server.

## Rights on a server
**Rust:** admins decide per server what a normal user may do there. Access without any right means: view only (state, version, load).

| Key | Label | Allows |
|---|---|---|
| `start`, `stop`, `restart`, `kill` | Start, Stop, Restart, Kill now | the action; `restart` also starts a stopped server |
| `console` | View console | `log` in GET `/log`, otherwise it is empty |
| `command` | Console commands | `cmd`; requires `console` |
| `config` | Config | GET and POST `/config`. For Steam this also changes single values in the start command, but never its structure. Values that load mods additionally require `mods` |
| `players` | Whitelist & blacklist | GET and POST `/players` and `/lists`, plus POST `/config` with only `white-list`. For some games `/lists` includes the game's admin list (ARK, Don't Starve Together, HumanitZ, Insurgency: Sandstorm, Operation: Harsh Doorstop, Sven Co-op, Valheim) |
| `mods` | Mods & plugins | GET and POST `/mods` and `/addons`; with `config` also the settings marked `mods` |
| `backup` | Create backups | view, create (`run`) and download backups |
| `restore` | Restore backups | `restore`, `delete` and `plan`; requires `backup` |
| `files` | Files | `/files`, `/download`, `save`, `upload`, `import`, `remove` |

Everything else is reserved for admins, including `settings` for backups.

- Console commands that end the server additionally require `stop`: `stop`, `restart`, `quit`, `exit`, `exit-nosave`, `shutdown`, also with `/`, spaces, `minecraft:`, in capitals and behind `execute … run`, plus the game's own shutdown command (`stop` in the game description), also with different numbers.
- `command` is deliberately powerful: it also allows `op`, `ban` and `whitelist`. Anyone who makes themselves OP in the game can shut the server down from there.
- `config` is more than it seems, too: it sets passwords, for many games also the one for admins in the game, and `online-mode` for Minecraft. Without `online-mode` anyone can sign in under an operator's name.
- `command` can load mods in some games as well, for example `host_workshop_map` in Source games.
- `files` and `mods` bring foreign code onto the server. Whoever has them can do practically everything there that the server itself can (only inside its container).
- A revoked right takes effect at the next check, also for uploads already started. A running installation, backup or download is completed.

**GET `/api/servers/{n}/users`** → `{users: [{name, rights: [key…]}], available: [name…]}`, sorted by name. `available`: normal users without access to this server.

**POST `/api/servers/{n}/users`** `{name, rights: [key…]}` assigns or replaces the rights; prerequisites are added automatically. `{name, remove: true}` revokes access, even if there is none. Response as for GET. 400: unknown right, unknown user, admin, wrong format. The server's activity log records granting, changing (with the added and removed rights) and revoking access.

## Activity log
**GET `/api/audit?server=&user=&offset=`** → `{rows: [{t, user, server, what, error, n, last}], next, total, servers, users}`. Newest first, 100 per page; `next` is the next `offset` or `null`; `servers` and `users` are the values for the filters (unfiltered). `t` in seconds, `error` empty on success. `n`: how often the entry occurred, `last`: time of the last occurrence. `total` counts rows.

If a user causes the same entry more than five times within ten minutes, the fifth one counts the rest. The log counts as full at 200,000 rows. From then on, users with more than 20,000 rows replace one of their own with each new row; others may still add theirs. Only at 400,000 rows, the absolute limit, does the user with the most rows give way. What goes is a random row from the user’s fullest day, everyday actions and failed attempts well before important ones. A row `Protokoll voll: …` (log full) in its place says how many are missing. Failed sign-ins count separately, because strangers can cause them under any name. Texts longer than 500 bytes (errors: 250) end in `…`.

Every `POST` by a signed-in user and every backup download is recorded with its result, including rejected ones. Sign-in attempts with an unknown name are listed under `unbekannt` (unknown), without the text typed in. Passwords, codes, keys and the Steam account name never get in. `reset-password` on the machine is listed under `(Panel)`. Entries outlive deleted users and servers. The texts are German, for example `Server gestartet` (server started), `Konsolenbefehl: say hallo` (console command) or `Config geändert: max-players: 20 → 7` (config changed).

Everything except viewing is limited per user: 1,000 actions at once, then five per second. Beyond that a request waits up to 10 seconds; only when more are waiting is it rejected with 429. The log notes that the panel is slowing someone down.

## Machine and versions
**GET `/api/stats`** → `{cpu: percent, cores, ram: [used, total], disk: [used, total]}` in bytes.

**GET `/api/versions/{kind}`** → `["26.4.1", "1.21.11", …]`, newest first, only finished versions from 1.18 on. `kind`: `paper`, `vanilla`, `fabric`, `forge`, `neoforge`, `bedrock` (only the current version, Mojang lists no others), `pumpkin` (its own version numbers), otherwise 404.

## Servers
**States** (`state`): `stopped`, `starting`, `running`, `stopping`, `restarting`, `installing`, `updating` (Steam update before the start), `backup`, `restoring` (both only while the server is stopped). For Paper, Vanilla, Fabric, Forge and NeoForge, `starting` ends with the line `]: Done (…s)!`; `manual` and `steam` count as `running` immediately. “Must be stopped” below always means: 409 if `state` is not `stopped`.

**GET `/api/servers`** → list, sorted by name:

| Field | Contents |
|---|---|
| `name`, `type`, `game`, `version` | `type`: `paper`, `vanilla`, `fabric`, `forge`, `neoforge`, `bedrock`, `pumpkin`, `manual`, `steam` |
| `state`, `ver` | state; readable version, e.g. `Paper 1.21.11 · Build 77`, `Fabric 26.4.1 · Loader 0.20.1`, `Minecraft 1.20.4` or `Version noch unbekannt` (version not known yet, manual), `Build 17654321 (geladen am 23.12.2025) · Zweig test` (downloaded on, branch) or `Noch nicht installiert` (not installed yet, steam) |
| `port`, `ram`, `cores`, `mem` | old version: text or `null`. The tests accept numbers too. `ram` in GB (heap for Minecraft), `mem` the same as an upper limit for Steam |
| `cpu`, `used`, `limit`, `cpucores` | percent of the allowed cores, bytes without file cache, limit in bytes (Minecraft: `ram` plus a quarter, at least 1 GB); `null` if not measurable or stopped |
| `players` | **Rust:** `null` (unknown or stopped) or `{online, max, map, name, names: [..]}`, asked from the server itself about every 10 s (A2S, for Minecraft Server List Ping). All texts come from the server and are not trustworthy. `names` can be empty or shorter than `online` |
| `fixed_ports` | **Rust:** ports besides the main one that the panel enters into the game itself; always open, whatever `ports` says |
| `problem` | **Rust:** why the last run ended unintentionally, missing RAM or disk space; otherwise `null`. Valid until the next start or installation, for the server's own disk limit until there is room again |
| `disk`, `stored`, `stored_limit` | **Rust:** the server's own disk limit in GB (`null`: none); bytes its folder really occupies, counted now and then (`null`: not yet); the limit in bytes |
| `no_room`, `warning` | **Rust:** `problem` is about disk space; text shown before anything is stopped: own limit 90 % full, or the machine's disk almost full |
| `java`, `installed`, `loader`, `pack` | `pack`: `{title, version, slug, missing?: [{name, url}]}` |
| `autostart` | start again after a reboot of the machine if the server was running before; missing = on |
| `appid`, `mod`, `beta`, `autoupdate` | Steam only; `autoupdate` missing = on |
| `rights` | **Rust:** the requesting user's rights on this server, all of them for admins |
| `cmd`, `backup_path`, `backup_src` | for admins only |
| `steam` | for admins only: `""` anonymous, `own` own account, `other` another profile's account |

**POST `/api/servers`** `{name, type, game, version, port, ram, cores, disk, mem, java, cmd, eula, appid, mod, beta, account, pack}`. Creates the server and installs it in the background (`installing`, then `stopped`; errors appear in the console as `[Panel] Fehler: …`, success as `[Panel] Installation fertig.`). `manual` downloads nothing.
- 409 `Name existiert schon` (name already exists). 400: name, unknown type, port outside 1 to 65535 (empty is allowed), Minecraft without `eula: true`, version not `[0-9.]+` (except for `manual` and with `pack`).
- Steam, 400: `appid` not 1 to 10 digits, empty `cmd`, `mod` or `beta` with forbidden characters. `account: true` downloads with the Steam account of whoever creates the server.
- `pack`: Modrinth project or `upload:<16 hex digits>` from `POST /api/modpacks`; determines type, version and loader. Unknown: 400, expired or nothing suitable: 404. No half-finished server is left behind.
- **Rust:** a missing or nonsensical `ram` already gives 400 here. If the field `ports` is missing for Steam, the ports from the game description apply; an empty text still means: none.

**GET `/api/servers/{n}/log`** → `{log, state, backup, ver, cpu, used, limit, cpucores}`. `log`: the last 400 lines; `backup`: a backup or restore is currently running. **Rust:** plus `rights`, `players`, `problem`, `no_room`, `warning`, `stored` and `stored_limit` as in the server list; without `console`, `log` is empty.

**POST `/api/servers/{n}/…`**

| Action | Fields | Behaviour |
|---|---|---|
| `start` | – | 409 if not stopped. **Rust:** 507 while the server is over its disk limit or the machine's disk is practically full; the same for `restart`, which then leaves the server running. 400: `server.jar` missing (manual without `cmd`), port missing although the start command has `{PORT}`, Forge files missing. Enters the port and the remembered config. Steam: update first (`updating`), unless `autoupdate` is off or the server downloads through someone else's account (update skipped) |
| `stop` | – | Minecraft: command `stop`, Steam: SIGINT. **Rust:** if the game has its own shutdown command, it gets that; if it does not react for 60 s, SIGINT follows. Cancels a restart. Stopped: no error. 409 during a backup |
| `restart` | – | `restarting` without showing `stopped` in between; also starts a stopped server. 409 during a backup or an installation |
| `kill` | – | end immediately (`stopping`, then `stopped`); stopped: no error |
| `cmd` | `cmd` | console command. `stop` and `/stop` (for Steam the command from the game description) count as the action `stop`. **Rust:** stopped gives 409, the old version reports success |
| `install` | – | download the server files again; world and own files stay. Must be stopped. 403 for another admin's Steam account |
| `delete` | – | Must be stopped. Removes folder, assignments and Steam link; backups stay |
| `command` | `cmd` | replace the start command of Steam and custom servers, takes effect on the next start |
| `port` | `port, ram, cores, disk?, autostart?, autoupdate?` | also while running, takes effect on the next start. 400 for nonsense, Minecraft needs `ram`. Empty `cores` or `disk` = unlimited; `disk` applies immediately |
| `version` | `version` | Must be stopped. 400 `Version nicht verfügbar` (version not available) if it is not in the version list. Installs again afterwards |
| `steam` | `use` | only type `steam` (otherwise 400), must be stopped. `true`: download through the own account, `false`: anonymously |

**Rust:** unknown actions give 404; the old version reports success.

## Config and players
This section applies to Minecraft Java Edition and `manual`. `bedrock` and `pumpkin` behave like Steam games here (see “Steam games”): settings and lists come from `games/*.json`. Steam: 400 `Nur für Minecraft-Server` (Minecraft servers only); in Rust only for `/players`, for the rest see “Steam games”.

**GET `/config`** → `[{key, label, type, options, value, hint, pending}]`. `type`: `bool`, `text`, `select` (`options` = list) or `int` (`options` = `[min, max]`). `value` is always text, `null` for `white-list` if undecided. `pending`: remembered, takes effect after the restart. `pvp`, `allow-nether`, `spawn-monsters` and `enable-command-block` only exist before 1.21.9 and for `manual`. Once Minecraft has written the file (`level-name` present), only entries it contains appear.

**POST `/config`** `{key: value, …}` → `{restart: bool}`. All or nothing: an unknown entry or invalid value gives 400. Texts up to 300 characters without control characters. While stopped it is written immediately and other lines of the file stay. Otherwise the panel remembers the values until the next start (`restart: true`, while installing or restoring `false`); `white-list` switches immediately while running. Escaping as in Java properties, characters outside ASCII as `\uXXXX`.

**GET `/players`** → `{enabled, whitelist: [{name, reason}], banned: [{name, reason}]}`; `enabled` is `null` as long as the whitelist was never decided. Damaged lists count as empty.

**POST `/players`** `{list: "whitelist"|"banned", name, reason?, remove?}`
- 400: unknown list, name not `[A-Za-z0-9_]{1,16}`. 409: already on the list or not on it, or the server is currently starting or stopping.
- Stopped: spelling and UUID come from Mojang (404 unknown player, 502 Mojang unavailable), with `online-mode=false` UUID v3 from `OfflinePlayer:<name>`. Running: console command and waiting for the file, 502 if the server does not follow.
- `reason`: control characters become spaces, 200 characters at most.

## Steam games
**Rust.** Based on the game descriptions ([GAMES.md](GAMES.md)). A game without a description has an empty config and no lists.

**GET `/game`** → `{checked, notes: [text], commands: [{label, cmd}], lists: [{key, label, id}], saves, stop, has_config}`. Only changes with the program, so asking once per server is enough. `checked`: `real`, `docs` or `null` (no description). `commands` is empty without the right `command`, `lists` without `players`. The interface replaces `{text}` in `cmd` with an input. `saves`: folder with the saved game or `null`. `stop`: the server is ended with its own command.

**GET `/config`** → as for Minecraft, plus:

| Field | Contents |
|---|---|
| `group` | heading; the entries already arrive sorted by it |
| `type` | additionally `float` and `password` |
| `options` | for `select` `[["value", "display"], …]`, for `int` and `float` `[min, max]`, a missing limit is `null` |
| `custom` | for `select`: custom values are allowed |
| `value` | always text, for `bool` always `true` or `false`. `null`: not set or unreadable |
| `default` | what the game uses without an entry, `null` unknown |
| `mods` | which values require the right `mods`: `always`, `own` (not in `options`) or `workshop`, see [GAMES.md](GAMES.md). Missing: none |

Settings into which the panel enters the port are missing. 400 if a config file is damaged, larger than 1 MB or a link leading outside; the text names the file.

**POST `/config`** `{key: value, …}` → `{restart: bool}`, only send changed settings. All or nothing.
- Changing a value that requires the right `mods` without having it gives 403 and saves nothing, also while the server is installing or running. Unchanged values do not count.
- For `int`, `float` and `select`, empty means “not set”: the entry disappears from the file. If that is not possible, `default` is written, without `default` 400. For `text` and `password`, empty is a value; only in the start command does the argument disappear for them too.
- Characters that cannot be written safely in a format give 400 with a reason. In the start command these are `"`, `;` (except for arguments such as `-mod=`), `\` at the end and words starting with `-`, `+` or `/`, depending on the form also `=`, `?` and `#`.
- Running server: remembered (`pending`, `restart: true`) and entered right before the next start. If that fails, the server starts anyway, the console names the reason and the change stays remembered.
- While the server is installing, updating or restoring a backup: remembered (`pending`) and entered at the next start, `restart: false`. Values for files that have not been downloaded yet are only checked for type and range; if one cannot be entered, the console says so at the start.
- 400 if the server is stopped, the setting is created from a shipped file and the game has not been downloaded yet.
- The activity log only says that a password was changed.

**GET `/lists`** → `{key: {label, id, entries: [text]}}`. `id`: `steamid64`, `steamid` or `name`.

**POST `/lists`** `{list, value, remove?}` → `{restart: bool}` (`true`: the server is running and usually only reads the file on the next start). Writes immediately, comments stay. 400: unknown list, value does not fit `id` (`steamid64`: 17 digits from 7656 on, `steamid`: `STEAM_0:1:23` or `[U:1:46]`, `name`: 64 characters at most). Anything on the list can be removed. 409: already on it or not on it.

## Files
Paths are relative to the server folder. Anything leading outside (also through symlinks) gives 400 `Ungültiger Pfad` (invalid path).

- **GET `/files?path=`** → folder: `{dir: ["config/", "a.txt", …]}` (sorted, folders with `/`), file: `{text}`. Over 500,000 bytes 400.
- **POST `/save`** `{path, text}`.
- **GET `/download?path=`** → `{url}`: address with `?link=` that the browser can open without `X-Key`, valid for 60 s in this session. The address itself always answers as an attachment: files as they are, folders as a ZIP that is created while it is transferred (without symlinks). At most 8 folders at once, otherwise 429. Appears in the activity log.
- **POST `/remove`** `{path}` deletes a file or a folder with its contents, also while the server is running. Of a symlink only the link. 404 if missing.
- **POST `/upload`** form `file`, `path` (target folder). Only the last part of the file name counts.
- **POST `/import`** form `file`: `.jar` becomes `server.jar`, `.zip` is unpacked (a common top folder and `__MACOSX/` are dropped, `eula.txt` is set). Must be stopped, other extensions 400.
- **Rust:** missing things give 404 or 400, a damaged ZIP 400 (old version: 500 with the full path). Panel settings are not stored in the server folder. Files the panel itself reads or writes (`server.properties`, `mods/*.jar`, `whitelist.json`) must not be symlinks leading outside either.

## Mods and modpacks
Search result: `{hits: [{id, title, desc, icon, author, downloads, slug, loaders: ["Fabric", …]}], total, next}`, 24 per page, `next` is the next `offset` or `null`. `offset` not a number: 400.

- **GET `/api/servers/{n}/mods?q=&offset=&all=`** Modrinth search matching type and version: plugins for Paper; for Fabric, Forge and NeoForge only mods that work without the players installing them. `all=1` adds those every player needs too (`both: true` in the hit); client mods are never listed. Other types 400.
- **POST `/api/servers/{n}/mods`** `{id, title?}` installs the newest matching version with its required dependencies into `mods/` or `plugins/` → `{missing: [title…]}` (dependencies without a matching version). 404 `Keine passende Version gefunden` (no matching version found). **Rust:** checks Modrinth's checksum; the old version does not do so here.
- **GET `/api/modpacks?source=&q=&loader=&version=&offset=`** search for modpacks. `source`: `modrinth` (default) or `curseforge`, anything else 400. CurseForge needs the caller's own key (400 without one), sorts by popularity, uses `loader` only together with `version` and ends at 10,000 results. Its hits also have `url`, `blocked` (the author only allows downloads on the CurseForge site) and `link`, which goes to `POST /api/modpacks` as `url` (`null` if blocked).
- **GET `/api/modpacks/loader?id=`** → `{loader: "fabric" | "forge" | "neoforge"}`, the loader the newest suitable version will use, for hits that name several.
- **POST `/api/modpacks`** form `file` or JSON `{url}` → `{id: "upload:…", title, slug, game, loaders}`. Formats: Modrinth `.mrpack`, CurseForge ZIP, server pack (ZIP with a ready-made server that contains its mods; Minecraft version and loader are read from start scripts and file names, the panel installs the loader itself), export from Prism Launcher or MultiMC. Links: direct address, modrinth.com, curseforge.com, `curseforge://install?addonId=&fileId=`. Everything unusable gives 400 with a reason (Quilt, Technic, before 1.18, pre-release, damaged, missing CurseForge key, link unreachable). Uploads expire after a day.
- **POST `/api/servers/{n}/modpack`** `{id, title?}` only with Fabric, Forge, NeoForge (400), must be stopped. 409 if an upload needs a different version or loader and there already is a world. Runs as `installing`; an error appears in the console as `[Panel] Modpack fehlgeschlagen: …` (modpack failed) and leaves the server unchanged.

Rules for installing: downloads only over HTTPS from `cdn.modrinth.com`, `github.com`, `raw.githubusercontent.com`, `gitlab.com`, `edge.forgecdn.net`, `mediafilez.forgecdn.net`, `mediafiles.forgecdn.net` and only with a matching checksum. Paths must not lead out of the folder. `server-overrides` wins over `overrides`. World, `server.properties`, `eula.txt`, `server.jar`, player lists and panel files stay untouched; previous mods and replaced files end up in `vor-modpack-<time>/`. For CurseForge and Prism, client-only mods go to `mods-nur-client/` and client folders are dropped. Files blocked by CurseForge are listed in `pack.missing`.

- **GET `/api/curseforge`** → `{set: bool, end}` for the own profile, `end`: the last 4 characters to recognise it (empty for keys under 20). **POST** `{key}` checks the key with CurseForge (400 if rejected), empty deletes it. The whole key is never returned.

## Backups
- **GET `/backups`** → `{path, src, minecraft, busy, last: {ok, text} | null, list: [{name, size, time, auto}]}`. Newest first; `auto`: backup made before a restore. **Rust:** `path` and `src` are only filled for admins, otherwise empty; plus `every`, `keep` (see `plan`) and `next` (next automatic backup, written like `time`, or `null`). Name: `<server>_YYYY-MM-DD_hh-mm-ss[_vor-wiederherstellung].tar.gz`.
- **GET `/backups/{file}`** → file as attachment. 400 for an invalid name, 404 if it does not exist.
- **POST `/backups`** `{do, …}`, unknown `do` 400:
  - `run`: in the background, result in `last`. Minecraft: folders `<level-name>`, `_nether` and `_the_end`; while running with `save-off`, `save-all flush`, `save-on`. Steam without a known folder 400; without an own source, Rust uses `saves` from the game description. One already running: 409. **Rust:** Paper 26 writes `System chat: Saved the game`; the old version only looks for `]: Saved the game` and waits 120 s in vain.
  - `restore` `{file}`: must be stopped, backs up the current state first. Damaged or foreign archives leave the world unchanged.
  - `delete` `{file}`.
  - `settings` `{path, src}`: `path` absolute and outside of server folders, account data and the source, empty = default; `src` relative to the server folder or `~/…` (the games' home folder), empty = automatic. Panel files and folders are forbidden. 400 with a reason.
  - `plan` `{every, keep}` (Rust only, right `restore`): `every` interval of automatic backups in minutes, 10 to 525600, 0 = off; `keep` how many backups remain at most, 0 = all, 1000 at most.

## Steam account
Only applies to the own profile.
- **GET `/api/steam`** → `{user, by_qr, step, source, again, qr, error, log}`. `user`: signed-in account or `null`. `step`: `null`, `busy`, `code`, `confirm` (confirm on the phone), `qr` (scan the code), `ok`, `error`. `source`: `app` or `mail`, `again`: the last code was wrong. `qr`: the QR code as rows of `0` and `1`, quiet zone included; Steam replaces it from time to time. `by_qr`: signed in with a QR code.
- **POST `/api/steam`** `{user, password}` starts the sign-in. 400: name not `[A-Za-z0-9_]{2,64}`, password empty, over 256 characters or with control characters. 409: a sign-in is running or there already is an account. The password only goes to SteamCMD as input, never as an argument, and is not stored.
- **POST `/api/steam`** `{qr: true}` starts a sign-in with a QR code, without name and password. It ends after 5 minutes.
- **POST `/api/steam/code`** `{code}`: 4 to 8 letters or digits (400), 409 if Steam is not expecting one.
- **POST `/api/steam/cancel`** cancels.
- **POST `/api/steam/logout`** signs out and deletes the stored sign-in. 409 while the account is in use. No error without an account.

The account name and Steam ID never appear in a server's console.
