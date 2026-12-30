<h1 align="center"><img src="web/logo.svg" alt="InstanceForge" width="300"></h1>

*[Deutsch](README.de.md)*

An open web panel for your own game servers: Minecraft and more than 100 Steam games. Every server runs in its own container.

> **Early days.** The panel works, but it is young and has had no independent security review. Do not expose it to the internet, and keep your own backups.

![Overview](docs/images/overview.png)

## Why InstanceForge exists
We are a few friends who spent a long time looking for one place to run several game servers at once without paying for it. We never found one we liked, so we are building it ourselves.

The name says what it does: you forge your own servers, and each one runs as its own instance in its own container. The project is not related to Minecraft Forge or CurseForge, it only supports them.

## Features
- **Minecraft**: Paper, Vanilla, Fabric, Forge and NeoForge, Bedrock Edition, and as an experiment [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin). Search and install mods, plugins and modpacks from Modrinth, and modpacks from CurseForge with your own API key. Modpacks also work by link, as a file or as a ready-made server pack.
- **Steam games**: download, update and start them, with proper settings per game instead of hand-edited config files.
- **Mods for Steam games**: Garry's Mod, Project Zomboid, ARK, Arma 3 and DayZ (Workshop), Valheim (Thunderstore), Rust (uMod).
- **Operations**: console, resource usage, disk space limit per server, file manager, manual and scheduled backups with a limit, whitelists and ban lists.
- **Multiple users**: permissions per user and server, two-factor sign-in, plus a log of who did what.
- **Interface**: German, English, French, Spanish, Polish and Turkish, several colour themes, works on phones.

![Mods for Rust](docs/images/mods.png)

## Installation
You need a machine or VM running Linux (Intel or AMD, 64-bit) and at least 6 GB of free space, plus room for your games.

| Fully tested | |
|---|---|
| Debian | 12, 13 |
| Ubuntu | 22.04, 24.04, 26.04 |
| Fedora | 45 |
| AlmaLinux | 9, 10 |
| openSUSE Leap | 16, first run `sudo zypper install grub2-compat-ia32` and reboot: SteamCMD needs 32-bit programs |
| Arch Linux | as of December 2026, update the system first |

Related systems such as Linux Mint, Rocky Linux or Manjaro should work the same way but have not been tried. systemd and glibc 2.31 or newer are required. Not possible: ARM (Raspberry Pi) and Alpine.

```bash
curl -fsSL https://github.com/Limplom/instanceforge/releases/latest/download/install.sh | sudo bash
```

This sets up Docker if it is missing, builds the images for the game servers and starts the panel as a service that comes back by itself after a reboot. The address and password are printed at the end. On a home network every device can reach the panel, on a server with a public address it is only reachable through an SSH tunnel. You can change the language under **My account**.

**Reaching it from outside:** enter a name that points to your public address in the panel under **Settings**, **Access from outside**. On a server without a home network you can also do it during installation: `… | sudo bash -s -- --domain panel.example.org`

This adds [Caddy](https://caddyserver.com), which gets an HTTPS certificate from Let's Encrypt and renews it by itself. At home you also need:
- a name. Without your own domain or a fixed address, a dynamic DNS service is enough, many routers have one built in.
- ports **80 and 443 (TCP)** forwarded to this machine on your router, plus the ports of the game servers for your players. Keep port 8080 closed.
- your own public IPv4 address. Some connections (DS-Lite, CGNAT) do not have one, there only a VPN or a rented server helps.

**Updating:** run the same command again, it always fetches the newest [release](https://github.com/Limplom/instanceforge/releases). The panel does not update itself, but it asks GitHub once a day and shows admins at the bottom of the menu when there is a newer version. To turn that off, put `INSTANCEFORGE_UPDATE_CHECK=off` in `/etc/instanceforge.env`. Running servers stay up. If the new version does not start, the old one is restored together with its database.

**Removing:** `curl -fsSL … | sudo bash -s -- --remove`. Servers, worlds and backups stay in `/var/lib/instanceforge`.

**Forgot your password?** On the machine itself: `sudo instanceforge reset-password` sets a new one for the main account, with a name behind it for another one. If your phone for two-factor sign-in is gone too, add `--remove-2fa`.

Settings are in `/etc/instanceforge.env`, then run `sudo systemctl restart instanceforge`. Messages: `journalctl -u instanceforge`.

### Building it yourself
For development, on Linux (x86-64) with [Docker](https://docs.docker.com/engine/install/), [Rust](https://rustup.rs) 1.93 or newer and a C compiler (`build-essential`). Your user must be allowed to use Docker.

```bash
git clone https://github.com/Limplom/instanceforge.git
cd instanceforge
for v in 17 21 25; do docker build --build-arg JAVA=$v -t instanceforge/java:$v images/java; done
docker build -t instanceforge/steam images/steam
docker build -t instanceforge/native images/native
cargo build --release
./target/release/instanceforge
```

On first start the password for `admin` is printed to the terminal, once only. Then open <http://127.0.0.1:8080>.

| Variable | Meaning | Default |
|---|---|---|
| `INSTANCEFORGE_LISTEN` | address and port | `127.0.0.1:8080` |
| `INSTANCEFORGE_DATA` | folder for database, servers and backups | `data` in the current folder |
| `INSTANCEFORGE_ADMIN_PASSWORD` | password for `admin` on first start | random |

## Security
- From outside only with HTTPS, see above. Your own reverse proxy has to run on the same machine and set `X-Forwarded-For` and `X-Forwarded-Proto` itself.
- Turn on two-factor sign-in under **My account**, at least for admins. The password alone is then no longer enough. It needs a correct clock on the machine (`timedatectl`).
- After 10 wrong passwords an address is locked for 15 minutes. Still use long passwords, especially for admins. A VPN is even safer than being open to the internet.
- The account created during installation is the main account: other admins cannot demote or delete it, change its password or turn off its two-factor sign-in.
- Access to Docker is effectively root access to the machine, and the user running the panel has it. A dedicated VM is best.
- Game servers run foreign code (mods, plugins). They can reach the internet, but neither this machine nor your home network nor each other. **Settings**, **Network protection** shows whether this is active.
  If a plugin needs a database in your home network, or a proxy such as Velocity has to reach another server on this machine, enter the address with its port in `/etc/instanceforge-lan.conf`, for example `192.168.1.10:3306`. Use the machine's own address in the home network for things that run on it, not `127.0.0.1`.
- For Steam games that need a login, use a separate Steam account just for servers.
- Please report vulnerabilities privately, see [SECURITY.md](SECURITY.md).

## Known limits
- Podman is planned but untested.
- Not every game is equally well tested. For most, the settings were checked against real server files, but joining with the actual game was not.
- Steam only hands out Arma 3 and DayZ mods to accounts that own the game. This is untested with real Workshop mods.
- Palworld, Rust, HumanitZ and Hurtworld do not save on their own when stopped.

## Contributing
See [CONTRIBUTING.md](CONTRIBUTING.md). Code comments and the source texts of the interface are in German; issues and pull requests in English or German are welcome. Much of the code was written with the help of Claude (Anthropic).

## License
InstanceForge is licensed under the [GNU AGPL, version 3](LICENSE). You may use, change and share it. If you pass on a modified version or offer it to others over a network, you must make its source code available under the same license.

## Legal
Third-party parts are listed in [THIRD-PARTY.md](THIRD-PARTY.md). InstanceForge is not affiliated with any of the games, companies or services mentioned. Names, logos and game images belong to their owners. Game servers, mods and Steam have their own terms; for Minecraft that includes the [EULA](https://www.minecraft.net/eula).
