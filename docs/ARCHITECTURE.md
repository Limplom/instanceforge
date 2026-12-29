# InstanceForge: structure and rules

A panel for game servers. Every server runs in its own container.

## Decisions
- **One program**: Rust, axum, tokio. The interface (`web/`, plain JavaScript modules without a build step) is embedded.
- **Containers**: accessed only through the trait `runtime::Runtime`. The implementation speaks the Docker interface (bollard); development uses Docker, the goal is rootless Podman. Do not use anything Podman's Docker-compatible interface cannot do.
- **Data**: SQLite (`panel.db`) for users, sessions, servers, rights and the activity log. Server files are in `<data>/servers/<name>/`. Nothing the panel protects is stored in the server folder.
- **Linux only**. `install.sh` sets up the panel on systems with systemd and apt, dnf, zypper or pacman. Docker comes from the distribution, on Rocky, Alma and RHEL from Docker itself. `paket.sh` builds the program in an old Debian, so it runs on glibc 2.31 or newer. With SELinux, `servers` and `accounts` get the label `container_file_t`. Layout: program in `/opt/instanceforge`, data in `/var/lib/instanceforge`, a dedicated user, a systemd service. For HTTPS, Caddy sits in front: the panel (without root) only writes the desired name to `<data>/https/domain`, whereupon systemd starts `https.sh` as root. That service checks the name again itself, sets up Caddy and reports back through `/run/instanceforge-https/status`. For development: `cargo run`, settings `INSTANCEFORGE_DATA`, `INSTANCEFORGE_LISTEN`.
- **HTTP interface**: JSON with German error texts `{"error": …}`, see [API.md](API.md). The interface translates them.

## Operation (details and sources: [PODMAN.md](PODMAN.md), not tried yet)
- Recommended for Podman: a dedicated VM with Debian 13, rootless Podman, `pasta` network. LXC only at your own risk.
- Only our own images; users do not choose an image.
- Deliberate compromise: with `keep-id`, the container process has the same UID outside as the panel. If something broke out of the container, the panel's data would be readable. The boundary is the container, not the user.

## Reboot of the machine
`<data>/state/<name>/laeuft` exists as long as a server is meant to run. Stopping it in the panel or shutting it down in the game removes the file; a crash or a system shutdown does not. When the panel starts, `resume` starts these servers again one after another, unless `autostart` is off.

## Network protection
Containers may only reach the internet. `netguard.sh`, a systemd service with root rights (`instanceforge-netguard`), loads the rules; the panel only reads its state from `/run/instanceforge-netguard/status` (`netguard.rs`), rewritten at least every 30 s, so an old file means the service is dead.
- **Own nftables tables** (`inet instanceforge`, `bridge instanceforge`) instead of `DOCKER-USER`: that chain does not see traffic to the machine itself, and Docker's nftables backend does not have it. A drop in one table is final whatever other tables allow, so ufw, firewalld and Docker cannot undo it. An `accept` is not: exceptions are still subject to the machine's own firewall.
- **Recognised by name**: the panel names its bridge `iforge-<8 hex digits>` (`docker::bridge`). Networks from versions before that are called `br-<id>`. The service finds them by their label and remembers them in `/var/lib/instanceforge-netguard/bridges`, because Docker is not running yet when it starts. An update therefore covers running servers without touching them. If nothing is running, `install.sh` removes the old network and the panel creates it anew.
- **Blocked**: every address of the machine (hook `input`), private and reserved ranges and the networks the machine is directly connected to (hook `forward`), with IPv6 everything except public addresses. Refused with an ICMP error, so that plugins fail at once instead of waiting. Replies (`ct direction reply`) are always allowed; that is how players at home and the panel's own player count get through. Connections started by a container are checked packet by packet, so a removed exception also ends existing ones.
- **DNS**: containers ask Docker at `127.0.0.11`. Since version 28 Docker passes that on from the machine's network, nothing has to be opened. Older versions ask from inside the container if `/etc/resolv.conf` names a server in the home network directly (not with systemd-resolved), and every version does so for servers entered under `dns` in `daemon.json`. Only for these is port 53 opened, to exactly those addresses. Measured with Docker 20.10, 23, 24 and 29.
- **Between servers**: Docker separates containers (`enable_icc=false`), the bridge table does so again without depending on Docker's rules. The detour through a published port on the machine's address is closed by the `input` rule.
- **Staying loaded**: the service hears of every change to its tables at once (`nft monitor`, back within about 0.3 s) and also compares the loaded rules every 30 s. That covers `nft flush ruleset`, which is what stopping or restarting `nftables.service` does. Docker loses its own rules that way too and needs a restart. Stopping it leaves the rules in place; `/opt/instanceforge/netguard.sh --off` removes them until the next update.
- **Exceptions** in `/etc/instanceforge-lan.conf`: IPv4 address and port, `/udp` if needed. The file only counts if it belongs to root and nobody else can write to it. No names, because whoever controls the DNS answer would choose the target.
- **Limits**: the router's public address counts as internet. Images are built in Docker's own network, without these rules. Panels started by hand (`cargo run`) are not protected unless the installer has set up the service on the same machine.

## Security rules
- The panel only trusts the `X-Forwarded-For` header from a reverse proxy on the same machine (loopback or the address the panel listens on), and then only its last entry.
- A container only sees its own folder (`/server`). Never mount the container interface, panel data or other servers. No `privileged`, all capabilities dropped, `no-new-privileges`, not root inside the container, limits for RAM, CPU and processes.
- Everything that executes foreign code (including Forge installers and start commands) runs in the container, never in the panel.
- Server files are not trustworthy: symlinks and `..` must never lead out of the server folder, not even between check and access.
- The Content Security Policy (`auth::protect`) allows no inline scripts or styles, and pictures only from the panel, Steam and the mod sites. A new source of pictures has to be added there, otherwise the interface shows its placeholder. Set styles through `h(…, {style: …})`, not with `setAttribute` or HTML.
- Writing requests need the header `X-Panel: 1`; session cookie `HttpOnly`, `SameSite=Strict`. Browsers send cookies to every port of a machine, so a game server with a web page would get it too. A second secret, kept in `localStorage` and sent as `X-Key`, makes the cookie worthless on its own (`auth/session.rs`).
- Normal users: only assigned servers, and there only what an admin allows per user (`auth/rights.rs`). Anything without a right of its own is reserved for admins, including every new action. Other people's servers answer as if they did not exist (404).
- The main account from the installation (`users.main`) cannot be demoted, deleted or given a new password by other admins.
- Passwords only as Argon2id hashes.
- Two-factor sign-in (`auth/twofactor.rs`): the app's key has to be readable in `panel.db`, recovery codes are only stored as SHA-256. The data folder has mode 0700, so only the panel's user (and root) can read them; the copy in `before-update` lies in the same folder, server backups never contain `panel.db`. The code is checked in the same transaction that creates the session, so parallel attempts count one after another. Guessing with a known password: 3 of 1,000,000 codes are valid at any time, and the growing lock leaves about 5 attempts a day, which is a chance of 0.6 % per year. If the owner signs in ten times a day meanwhile, it is about 5 %.
- `reset-password` (`rescue.rs`) works directly on the database and has no way in over the network. After installation, `/usr/local/bin/instanceforge` (or `/usr/bin`, where sudo does not search the former) is a link to `befehl.sh`. It drops to the panel's user before anything in the data folder is opened, takes the terminal away from the program and removes control characters from its output, because a compromised panel can interfere with processes of its own user.
- Steam accounts and CurseForge keys belong to the profile, not to the panel.
- Never put secrets into the activity log, logs or responses.
- `unsafe` is forbidden.

## Particulars of the interface
It grew out of an earlier Python panel. “Instead of” and “no longer” refer to the difference from that.
- Rights per user and server (`GET`, `POST /api/servers/{n}/users`) instead of `POST /api/access`, which answers 404. Assignments from older databases get `start stop restart console` on first start, exactly what was allowed before. Details: [API.md](API.md), “Rights on a server”.
- `GET /api/users`: `password` is always `null`.
- Sign-in: 429 for more than 5 simultaneous attempts per name. Failed attempts take 2 seconds, also for `/api/password`. At most 5 log entries per name and minute.
- Changing the password, changing the role and deleting end the sessions of the person affected.
- `X-Panel: 1` applies to everything except GET. Requests without the header are not in the activity log.
- `POST …/upload`: the field `path` must come before `file` (the interface does it that way). More than 4 GB: 413. Uploads, unpacking and backups always leave 1 GB free (5 % on small disks): 507 or a failed backup.
- `save` and `upload` answer 409 while the server is installing or restoring a backup.
- `import` shows the server as `installing` while unpacking. An archive with a symlink, a device file, a path leading outside, more than 100,000 entries or more than 32 GB unpacked is rejected as a whole. `\` counts as a separator. If unpacking fails later (disk full, wrong checksum), files already unpacked stay.
- Backup settings are in `state/<name>/backup.json`. The target folder must not be anywhere inside the panel data except in `<data>/backups`; symlinks in the path are resolved and checked again on every access.
- Backup source: always inside the server folder. `~/` means the same folder, because `HOME` in the container is `/server`; the lock for other servers sharing a home folder is therefore gone. `.` and absolute paths are rejected.
- Backup: if the server ends or stops midway, the result is discarded instead of reporting a half-written world as good. If the source itself is a symlink, there is an error instead of an empty backup. Sockets and FIFOs are left out of the archive. Files that claim to be larger together than the disk (sparse files) make it fail.
- Scheduled backups: every minute the panel checks what is due and backs up one after another. The interval counts from the last backup. A stopped server with an unchanged world is skipped, otherwise identical copies would push out the old ones. Old backups are only deleted once the new one is finished; if it fails, everything stays. After a failure the next attempt comes within an hour at the latest.
- Downloading a backup cannot be resumed (no `Range`).
- Modpacks by link: only `https://`, no longer `http://`. Addresses in the local network and on the machine itself are blocked, also through DNS and redirects. Failures on the other side answer 502 instead of 400. 2 GB at most.
- Files from modpacks and mods: the list of allowed hosts also applies after redirects. That is why the target of GitHub releases (`release-assets.githubusercontent.com`) is on it too.
- Mods and plugins: checksum and `.jar` are mandatory. If a dependency fails, nothing is installed at all. Whatever is only given as a file name is listed in `missing`.
- If a modpack fails, even as late as the loader, the old state is swapped back. The panel recognises worlds by `level.dat`, not just by the folder name.
- `POST /api/modpacks` is in the activity log, for links without the address (it may contain credentials).
- A server's `pack` field is stored in `<data>/state/<name>/pack.json`, not in `ServerSpec`.
- Steam: entering a code and cancelling are in the activity log (without the code). An account downloads only one server at a time, otherwise 409; an update on start is then skipped. Nothing is stored after a failed sign-in.
- Steam: the download date next to the build is the day in UTC. `port` may be empty (the port is in the game's config); the server is then not reachable from outside, and the console says so.
- Steam servers have config, lists, player count and their own shutdown command if there is a game description ([GAMES.md](GAMES.md), and “Steam games” in [API.md](API.md)). `/config` no longer answers 400 there.
- Player count: the panel asks the container directly at its address in Docker's network; the query port does not have to be published. Podman with `pasta` has no such network: there it only works through published ports, otherwise `players` stays `null`. A2S answers packed with bzip2 (very old games) are not read.
- `ServerSpec.ports`: further ports the container publishes (`27016`, `+1`). New compared to the predecessor, where everything ran directly in the machine's network. The interface suggests some per game, deliberately not RCON or web administration.

## Disk space
A game server must not fill the machine's disk: the panel could no longer write its database, and every other server would suffer. `servers/disk.rs` watches this.
- **Why not in the file system:** project quotas need root, a mount option (ext4 also a changed file system) and do not exist on every file system. An image file per server needs root to mount and reserves its space up front. The panel runs without root on whatever is there, so it measures and stops. A file size limit (`ulimit fsize`) was tried and rejected: Java with ZGC does not start with it, because the limit also applies to its heap, sparse files hit it, and several files get around it.
- **Own limit** (`ServerSpec.disk`, admins only, empty by default, also for existing servers): warning at 90 %, clean stop at 100 %, kill if the folder grows by another GB after that or the server does not end within 5 minutes. While it is over the limit it does not start; deleting files, backups and lowering usage keep working. Uploads, imports, mods and modpacks stop at the limit too. Restoring a backup may exceed it for a moment.
- **For everyone:** levels are multiples of what `files::Room` keeps free (1 GB, 5 % on small disks). Below 4×: warning. Below 3×: the server that has grown most in the last 10 minutes is stopped, but only if the disk would be full within half an hour at that pace (below 1×: about three hours). Below ½×: kill instead of stop, and nothing starts any more. If nobody grows, nobody is stopped. The same applies to the number of files (inodes).
- **Never the wrong one:** while folders are still being counted (at most 5 s), only a server that explains half of the lost space is stopped. Space that cannot be found in any folder (a deleted file that is still open) is attributed by the bytes the container runtime has seen written; Podman without the `io` controller cannot tell.
- A stopped server loses its `laeuft` mark, so a reboot does not start it again.
- **Cost:** `statvfs` every second, every 250 ms when space is short. Folders are only counted when enough space has disappeared to matter, otherwise every minute (with an own limit every 10 s, stopped servers every 10 minutes), and counting may take at most a fifth of the time. `ServerDir::size` only reads directory entries, counts allocated blocks and hard links once, follows no links and opens locked folders and paths beyond 4096 characters.
- **Reserve:** `<data>/reserve` occupies 64 MB. `fallocate` fills a disk faster than anyone can measure; the panel then kills the server and deletes the reserve, so signing in and cleaning up still work.
- **Jobs** (SteamCMD, workshop, Forge installer) go through `disk::run_job`, which cancels them. `steam::install::tidy` then removes Steam's half downloads.
- **Elsewhere:** the container's root is read-only, `/tmp` is limited to 256 MB of its RAM, its log to 2 × 10 MB.
- If the panel itself is not running, nobody watches.

## Steam accounts
- The sign-in is stored in `<data>/accounts/profil-<name>/steam` (0700) and serves as SteamCMD's HOME under `/account`. `ContainerSpec::account` only applies to jobs; `Runtime::start` refuses it.
- The password goes to SteamCMD through the terminal of a job (`Runtime::talk`), without echo and without recording the output.
- SteamCMD cannot sign in with a QR code. Accounts signed in that way (`qr` in `steam.json`) use [DepotDownloader](https://github.com/SteamRE/DepotDownloader) for everything, see `steam/qr.rs`; anonymous downloads and password accounts stay with SteamCMD. It can delete files according to its records in `.DepotDownloader`, so only the copy in the account folder counts, never the one in the server folder. It cannot sign out at Steam; the panel deletes the stored sign-in.
- Whoever uses or discards an account holds `steam::InUse` (`steam::claim`).
- `/server` is foreign while `/account` is mounted. Proven with the real SteamCMD: it follows links from the server folder and overwrites their target, and it looks for libraries in the working folder first. The working folder is therefore `/`, and `steam/install.rs` first removes links leading outside, pipes and foreign files in `steamapps` (except `workshop` and `common`).
- What remains: SteamCMD still reads game files and `steamapps/workshop` from the server folder. A vulnerability in SteamCMD itself, or a game whose publisher ships links to `/account`, could get at the sign-in. To rule that out, use a separate Steam account just for servers.
- `appmanifest_*.acf` in the server folder contains the Steam ID as `LastOwner` (not a secret that allows signing in).

## Game descriptions
- `build.rs` embeds `games/*.json`. A faulty description is merely missing at runtime (message in the log); `cargo test games::` fails on it. In debug builds, `INSTANCEFORGE_GAMES=<folder>` loads additional ones, which the HTTP tests use.
- The right `config` must not open a way into the shell, even though the start command goes through `bash -c`. `games/cmd.rs` therefore always writes values in single quotes, and `{PORT}` inside them is made harmless. Tests really send nasty values through bash.
- `config` must not load mods either: `mods` in the game descriptions marks such settings, `games::settings::check` enforces it. `games::api::write` skips this check and is only for the panel itself, after the right `mods` was checked.
- The start scripts of some games split their arguments at spaces a second time. Words starting with `-`, `+` or `/` are therefore forbidden; otherwise a server name could smuggle in another argument.
- Every file format reads the value back after writing and refuses if it does not come out exactly.

## Notes for endpoints
- `auth::Access` only checks whether the user may see the server. Every endpoint additionally needs `access.require(Right::…)?` or, if no right fits, `access.require_admin()?`. Both read the state from the database: call them right before the work, and again after a long transfer. That way a revoked right takes effect immediately. If the session itself ends while the body is still arriving, `auth::recheck_session` breaks the body off, so the request fails (usually 400).
- New endpoints under `/api/servers/{n}` belong in the table in `auth/rights_tests.rs`, otherwise `table_is_complete` fails.
- Texts seen by users without admin rights (errors, console, `last` for backups) do not name paths on the machine.
- Rejected attempts belong in the activity log: use `User` or `Access` (not `Admin`), check in the handler and pass the result through `audit::record_result`.
- Frequent, harmless actions belong in `audit::EVERYDAY_TEXTS`. Everything else counts as important and is kept longer when the log is full.
- `auth::User` slows down floods (`auth/pace.rs`) for everything except `GET`. A `GET` that writes to the log has to be added there, like backup downloads.
- In `main::app`, new routes go before the layer `require_panel_header`.

## Modules and responsibilities
| Path | Contents |
|---|---|
| `main, config, error, db, schema.sql, model, state` | core |
| `auth` | sign-in, sessions, users, rights on a server (`rights`). Extractors `auth::User { name, role }` (signed in), `auth::Admin(User)`, `auth::Access { user, server }` (checks `{n}`, then `require(Right)`) |
| `rescue` | `instanceforge reset-password` on the command line |
| `audit` | `audit::record(&state, user, server, what, error)` and `GET /api/audit` |
| `runtime` | trait; `runtime/docker.rs` is the implementation |
| `minecraft` | version lists, downloads, server.properties, whitelist, blacklist; `native`: Bedrock and Pumpkin, which run without Java in the image `instanceforge/native` |
| `files` | access to server files. The only permitted way, never `std::fs` in the server folder |
| `archive` | check a ZIP and unpack it through `ServerDir`: `Archive::open(file, limits)`, `names`, `read`, `unpack(dir, pick)`. For import and modpacks |
| `serve` | accept connections: 30 s for a request head or an idle connection, at most 2000 connections and 200 per foreign address (never more than half of the open file limit). Replaces `axum::serve` |
| `form` | `Form` instead of axum's `Multipart`, which would collect up to 4 GB in memory when a field's headers never end. Uploads stop after 2 minutes without data |
| `netguard` | state of the network protection, see above |
| `fetch` | the only way for addresses supplied by others: https only, every redirect checked, never into the local network, size and checksum. In tests, `fetch::testing::internet` replaces the internet |
| `modrinth`, `mods` | Modrinth interface, single mods and plugins |
| `modpacks` | search, upload, fetch by link, set up with swap-back |
| `games` | game descriptions: loading (`mod`), file formats (`format`, `lines`, `tree`, `xml`), start command (`cmd`), settings (`settings`), lists (`lists`), player count (`query`), endpoints (`api`) |
| `addons` | mods for Steam games (Workshop, Thunderstore, uMod) |
| `steam` | the profiles' Steam accounts, downloading and updating Steam servers, start command, version |
| `updates` | asks GitHub once a day for the newest release, never installs anything |
| `curseforge` | key per profile and requests made with it |
| `servers` | `disk` disk space; create, delete, states, start, stop, console, config, player lists; `files_api` file manager, upload and import, `download` files and folders as a ZIP, `backups` backups |

Whoever changes server files holds `live.files.lock()` and, for a request, checks the right again once the lock is there; longer work on a stopped server reserves it with `live.reserve(State::…)`. Backups use `live.begin_backup`: a running server stays `running` and reports `backup: true`; if it ends midway, it stays reserved as `backup` until the end.

## Way of working
- Done means: `cargo build`, `cargo test`, `cargo clippy` without new warnings in your own module (unused code does not count), behaviour backed by tests.
- User-facing texts and comments in German, identifiers and documentation in English. Keep it simple, no features just in case.
