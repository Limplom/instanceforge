# Nur für src/steam/tests.rs und tests/run.py: das echte Image, aber mit einem nachgebauten SteamCMD, das nie ins Netz geht
FROM instanceforge/steam:latest
USER root
COPY --chmod=755 steamcmd.sh /opt/steamcmd/steamcmd.sh
