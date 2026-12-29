# SteamCMD und Bibliotheken für Steam-Spielserver: docker build -t instanceforge/steam images/steam
FROM docker.io/library/debian:trixie-slim
RUN dpkg --add-architecture i386 \
 && apt-get update \
 && apt-get install -y --no-install-recommends tini ca-certificates curl xz-utils unzip \
      lib32gcc-s1 lib32stdc++6 lib32z1 \
      libsdl2-2.0-0:i386 libcurl4t64:i386 libcurl3t64-gnutls:i386 zlib1g:i386 libtinfo6:i386 libncurses6:i386 \
      libcurl3t64-gnutls libatomic1 libicu76 libtbb12 libc++1 libpulse0 libgdiplus xvfb xauth libxi6 \
      libgl1-mesa-dri \
 && rm -rf /var/lib/apt/lists/* /var/cache/debconf/* /var/log/* \
 # Grafiktreiber: Core Keeper braucht den für 64 Bit, den für 32 Bit niemand (280 MB)
 && rm -f /usr/lib/i386-linux-gnu/libLLVM* /usr/lib/i386-linux-gnu/libgallium* /usr/lib/i386-linux-gnu/libz3* \
 # Kein Weg zu Root-Rechten über setuid-Programme
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} +
# SteamCMD liegt fertig aktualisiert im Image, siehe images/README.md
RUN mkdir /opt/steamcmd \
 && curl -fsSL --proto '=https' --retry 3 https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz | tar -xz -C /opt/steamcmd \
 && (HOME=/tmp/home /opt/steamcmd/steamcmd.sh +quit || HOME=/tmp/home /opt/steamcmd/steamcmd.sh +quit) \
 && test -f /opt/steamcmd/linux64/steamclient.so \
 && rm -rf /tmp/* /opt/steamcmd/package/*.zip* \
 && chown -R root:root /opt/steamcmd && chmod -R a+rX,go-w /opt/steamcmd
# Für Konten, die mit QR-Code angemeldet sind: SteamCMD kann das nicht. Der Pfad muss bleiben, daran findet es seine Anmeldung wieder
RUN curl -fsSL --proto '=https' --retry 3 -o /tmp/dd.zip https://github.com/SteamRE/DepotDownloader/releases/download/DepotDownloader_3.4.0/DepotDownloader-linux-x64.zip \
 && echo 'a999dec66b4850fc961bd50366696d23c2d0fad7b18790e6a5647b2f19097a53  /tmp/dd.zip' | sha256sum -c --quiet \
 && unzip -q /tmp/dd.zip -d /opt/depotdownloader && rm /tmp/dd.zip \
 && chown -R root:root /opt/depotdownloader && chmod 755 /opt/depotdownloader/DepotDownloader \
 && ln -s /opt/depotdownloader/DepotDownloader /usr/local/bin/depotdownloader
COPY steamcmd entrypoint /usr/local/bin/
# Der Eintrag für den Benutzer kommt erst beim Start dazu, siehe entrypoint
RUN chmod 755 /usr/local/bin/steamcmd /usr/local/bin/entrypoint && mv /etc/passwd /etc/passwd.image && ln -s /tmp/passwd /etc/passwd
ENV LANG=C.UTF-8
WORKDIR /server
ENTRYPOINT ["tini", "-g", "--", "entrypoint"]
