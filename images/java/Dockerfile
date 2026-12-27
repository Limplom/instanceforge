# Java-Laufzeit für Minecraft: docker build --build-arg JAVA=21 -t instanceforge/java:21 images/java
ARG JAVA=21
FROM docker.io/library/eclipse-temurin:${JAVA}-jre-noble AS jre

# Nur die JRE übernehmen: das Temurin-Image bringt Pakete mit (curl, wget, gnupg, python …), die ein Server nicht braucht.
FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends tini ca-certificates libfontconfig1 \
 && rm -rf /var/lib/apt/lists/* /var/cache/debconf/* /var/log/* \
 # Kein Weg zu Root-Rechten über setuid-Programme
 && find / -xdev -type f -perm /6000 -exec chmod a-s {} +
COPY --from=jre /opt/java/openjdk /opt/java
# UTF-8, sonst gehen Umlaute in Konsole und Dateinamen verloren
ENV JAVA_HOME=/opt/java PATH=/opt/java/bin:/usr/local/bin:/usr/bin:/bin LANG=C.UTF-8
RUN java -version
WORKDIR /server
# tini als PID 1 gibt Signale weiter und räumt beendete Kindprozesse ab
ENTRYPOINT ["tini", "--"]
