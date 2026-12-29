# Images for the game servers

Run these in the root folder of the repository. With Podman, use `podman` instead of `docker` and `docker.io/instanceforge/…` as the name:
its Docker-compatible interface completes short names that way. (Taken from the Podman source, not tried yet.)

```bash
docker build --build-arg JAVA=17 -t instanceforge/java:17 images/java
docker build --build-arg JAVA=21 -t instanceforge/java:21 images/java
docker build --build-arg JAVA=25 -t instanceforge/java:25 images/java
docker build -t instanceforge/steam images/steam
docker build -t instanceforge/native images/native
```

The panel never downloads images itself; if one is missing, it says so. For security updates, rebuild with `--pull --no-cache`.

| Image | Unpacked size | Contents |
|---|---|---|
| `instanceforge/java:17`, `:21`, `:25` | about 320 to 400 MB | Debian trixie slim, Temurin JRE, tini |
| `instanceforge/steam` | about 1.1 GB | Debian trixie slim, 32-bit libraries, graphics drivers for Core Keeper, SteamCMD, DepotDownloader, tini |
| `instanceforge/native` | about 200 MB | Ubuntu 26.04, libcurl, tini. For Minecraft Bedrock and Pumpkin, which are plain Linux programs |

## Rules
- Everything runs with a read-only root file system and without root. Only `/server` (also `HOME`) and `/tmp` (256 MB, counts towards RAM) are writable.
- `tini` is PID 1, forwards signals and reaps child processes. Setuid programs are defused.

## SteamCMD is part of the image
Call inside the container: `steamcmd +force_install_dir /server +login anonymous +app_update <id> validate +quit`

- Downloading it on first run would mean storing it in `/server`. A game server could replace the program there and grab credentials during the next update.
- Not every server has to download its own 200 MB copy.
- Because SteamCMD writes to its own folder, `steam/steamcmd` creates a folder of links under `/tmp` for each call.
- When Valve publishes a new version, SteamCMD downloads it to `/tmp` on every call. Rebuild the image then.
- DepotDownloader has a fixed version and checksum in the `Dockerfile`. Its path must stay the same, otherwise it no longer finds stored sign-ins.
- `entrypoint` links `~/.steam/sdk32` and `sdk64` to the `steamclient.so` in the image, where many servers look for it.
