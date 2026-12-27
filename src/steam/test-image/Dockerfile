# Nur für src/steam/tests.rs und tests/run.py: das echte Image, aber mit nachgebauten Programmen für Steam, die nie ins Netz gehen
FROM instanceforge/steam:latest
USER root
COPY --chmod=755 steamcmd.sh /opt/steamcmd/steamcmd.sh
COPY --chmod=755 depotdownloader /opt/depotdownloader/DepotDownloader
