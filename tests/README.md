# Tests

`tests/run.py` checks a running panel purely from the outside, over HTTP.

```
cargo build && tests/run.py
tests/run.py --thema config --nur whitelist      only a part (topic, filter)
tests/run.py --echt                              real Minecraft servers from the internet, several minutes
```

`tests/installer.sh` checks that `install.sh`, `https.sh` and `befehl.sh`, which run as root, do not follow anything a compromised panel leaves in its data folder, and which exceptions `netguard.sh` accepts. Whether its rules really block has to be tried in a virtual machine. It runs in a throwaway container without network.

You need Docker, the images from `images/README.md`, Python 3.11 or newer and `openssl`. Ports: 28200 to 28299 (`--ports`). At most two Java servers run at the same time (`--java`).

`--thema oberflaeche` drives the interface in a real browser. It needs Playwright for Python with Chromium (`pip install playwright && playwright install chromium`) and is skipped without it. With `pip install zxing-cpp pillow` it also reads the QR code for two-factor sign-in back from the screen.

## Layout
- Each topic (`tests/http/test_*.py`) gets its own panel with a fresh data folder and runs alongside the others. Every test creates its own users and servers and cleans them up.
- `quelle.py` imitates PaperMC, Mojang, Fabric, Forge, NeoForge, Modrinth and CurseForge. The panel is sent there through `HTTPS_PROXY`, `HTTP_PROXY` and `SSL_CERT_FILE`. The panel's HTTP client has to respect these variables; `reqwest` with `rustls` does so by itself.
- `nachbau/Nachbau.java` is a small imitation Minecraft server (and Forge installer) that the imitated services deliver as `server.jar`. The compiled version sits next to it and runs on Java 17 or newer.
- `nachbau/spiele/` contains a test game with a description and a small server (Perl). `INSTANCEFORGE_GAMES` loads it in addition to the embedded ones; this only works in debug builds.
- `nachbau/steamcmd.sh` plays SteamCMD using only Bash. `run.py` builds its own image from it on top of `instanceforge/steam` and removes it at the end; `INSTANCEFORGE_STEAM_IMAGE` points the panel to it, which only works in debug builds.

## Result
- **FEHLER** (error): behaviour differs. Exit code 1.
- **fehlt noch** (still missing): the panel does not know the endpoint (404 or 405 without `{"error": …}`, or 501). Does not count as an error.
