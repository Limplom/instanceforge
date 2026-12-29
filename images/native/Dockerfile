# Für Server, die ein fertiges Linux-Programm sind (Minecraft Bedrock, Pumpkin): docker build -t instanceforge/native images/native
# Ubuntu statt Debian: Mojang unterstützt Bedrock nur dort, und Pumpkin braucht glibc 2.43
FROM docker.io/library/ubuntu:26.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends tini ca-certificates libcurl4t64 \
 && rm -rf /var/lib/apt/lists/* /var/cache/debconf/* /var/log/* \
 # Kein Weg zu Root-Rechten über setuid-Programme
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} +
ENV LANG=C.UTF-8
WORKDIR /server
ENTRYPOINT ["tini", "--"]
