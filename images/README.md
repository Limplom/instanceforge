# Images für die Spielserver

Im Verzeichnis `instanceforge/` ausführen. Mit Podman `podman` statt `docker` und als Name `docker.io/instanceforge/…`:
die Docker-kompatible Schnittstelle ergänzt kurze Namen so. (Aus dem Podman-Quelltext, noch nicht erprobt.)

```bash
docker build --build-arg JAVA=17 -t instanceforge/java:17 images/java
docker build --build-arg JAVA=21 -t instanceforge/java:21 images/java
docker build --build-arg JAVA=25 -t instanceforge/java:25 images/java
docker build -t instanceforge/steam images/steam
```

Das Panel lädt nie selbst Images herunter; fehlt eines, meldet es das. Für Sicherheitsupdates mit `--pull --no-cache` neu bauen.

| Image | Größe entpackt | Inhalt |
|---|---|---|
| `instanceforge/java:17`, `:21`, `:25` | rund 320 bis 400 MB | Debian trixie slim, Temurin-JRE, tini |
| `instanceforge/steam` | rund 950 MB | Debian trixie slim, 32-Bit-Bibliotheken, Grafiktreiber für Core Keeper, SteamCMD, tini |

## Regeln
- Alles läuft mit schreibgeschütztem Wurzelsystem und ohne Root. Beschreibbar sind nur `/server` (auch `HOME`) und `/tmp` (256 MB, zählt zum RAM).
- `tini` ist PID 1, gibt Signale weiter und räumt Kindprozesse ab. Setuid-Programme sind entschärft.

## SteamCMD liegt im Image
Aufruf im Container: `steamcmd +force_install_dir /server +login anonymous +app_update <id> validate +quit`

- Beim ersten Lauf nachzuladen hieße, es in `/server` abzulegen. Dort könnte ein Spielserver das Programm austauschen und beim nächsten Update Zugangsdaten abgreifen.
- Es muss nicht jeder Server 200 MB eigene Kopie laden.
- Weil SteamCMD in seinen eigenen Ordner schreibt, legt `steam/steamcmd` je Aufruf einen Ordner aus Verweisen unter `/tmp` an.
- Veröffentlicht Valve eine neue Fassung, lädt SteamCMD sie bei jedem Aufruf nach `/tmp`. Dann das Image neu bauen.
- `entrypoint` verknüpft `~/.steam/sdk32` und `sdk64` mit der `steamclient.so` im Image, die viele Server dort suchen.
