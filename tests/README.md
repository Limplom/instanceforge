# Tests

`tests/run.py` prüft ein laufendes Panel nur von außen über HTTP.

```
cargo build && tests/run.py
tests/run.py --thema config --nur whitelist      nur ein Teil
tests/run.py --echt                              echte Minecraft-Server aus dem Internet, mehrere Minuten
```

Gebraucht werden Docker, die Images aus `images/README.md`, Python ab 3.11 und `openssl`. Ports: 28200 bis 28299 (`--ports`). Höchstens zwei Java-Server laufen gleichzeitig (`--java`).

## Aufbau
- Jedes Thema (`tests/http/test_*.py`) bekommt ein eigenes Panel mit frischem Datenordner und läuft gleichzeitig mit den anderen. Jeder Test legt Benutzer und Server selbst an und räumt sie weg.
- `quelle.py` bildet PaperMC, Mojang, Fabric, Forge, NeoForge, Modrinth und CurseForge nach. Das Panel landet dort über `HTTPS_PROXY`, `HTTP_PROXY` und `SSL_CERT_FILE`. Der HTTP-Client des Panels muss diese Variablen beachten; `reqwest` mit `rustls` tut das von sich aus.
- `nachbau/Nachbau.java` ist ein kleiner nachgebauter Minecraft-Server (und Forge-Installer), den die Gegenstellen als `server.jar` ausliefern. Übersetzt liegt er daneben, er läuft ab Java 17.
- `nachbau/spiele/` enthält ein Testspiel mit Beschreibung und kleinem Server (Perl). `INSTANCEFORGE_GAMES` lädt sie zusätzlich zu den eingebetteten, das wirkt nur im Debug-Build.
- `nachbau/steamcmd.sh` spielt SteamCMD, nur mit Bash. `run.py` baut daraus auf `instanceforge/steam` ein eigenes Image und entfernt es am Ende; `INSTANCEFORGE_STEAM_IMAGE` stellt das Panel darauf um, das wirkt nur im Debug-Build.

## Ergebnis
- **FEHLER**: Verhalten weicht ab. Rückgabewert 1.
- **fehlt noch**: Das Panel kennt den Endpunkt nicht (404 oder 405 ohne `{"error": …}`, oder 501). Zählt nicht als Fehler.
