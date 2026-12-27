# SteamCMD und Bibliotheken für Steam-Spielserver: docker build -t instanceforge/steam images/steam
FROM docker.io/library/debian:trixie-slim
RUN dpkg --add-architecture i386 \
 && apt-get update \
 && apt-get install -y --no-install-recommends tini ca-certificates curl xz-utils \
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
 && curl -fsSL https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz | tar -xz -C /opt/steamcmd \
 && (HOME=/tmp/home /opt/steamcmd/steamcmd.sh +quit || HOME=/tmp/home /opt/steamcmd/steamcmd.sh +quit) \
 && test -f /opt/steamcmd/linux64/steamclient.so \
 && rm -rf /tmp/* /opt/steamcmd/package/*.zip* \
 && chown -R root:root /opt/steamcmd && chmod -R a+rX,go-w /opt/steamcmd
COPY steamcmd entrypoint /usr/local/bin/
# Der Eintrag für den Benutzer kommt erst beim Start dazu, siehe entrypoint
RUN chmod 755 /usr/local/bin/steamcmd /usr/local/bin/entrypoint && mv /etc/passwd /etc/passwd.image && ln -s /tmp/passwd /etc/passwd
ENV LANG=C.UTF-8
WORKDIR /server
ENTRYPOINT ["tini", "-g", "--", "entrypoint"]
