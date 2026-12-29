#!/usr/bin/env bash
# Prüft install.sh, https.sh und befehl.sh gegen ein übernommenes Panel: Als Root dürfen sie keinem Verweis folgen, den es in
# seinem Datenordner anlegt. Läuft nur in einem Wegwerf-Container ohne Netz, am Rechner selbst ändert sich nichts.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "${1:-}" != --innen ]; then
    exec docker run --rm --network none --cap-drop ALL --cap-add CHOWN --cap-add DAC_OVERRIDE --cap-add FOWNER --cap-add SETUID --cap-add SETGID \
        -v "$PWD/install.sh:/p/install.sh:ro" -v "$PWD/https.sh:/p/https.sh:ro" -v "$PWD/befehl.sh:/p/befehl.sh:ro" -v "$PWD/tests/installer.sh:/p/tests/installer.sh:ro" \
        docker.io/library/debian:trixie bash /p/tests/installer.sh --innen
fi

bad=0
check() { if [ "$2" = "$3" ]; then echo "ok      $1"; else echo "FEHLER  $1: $2 statt $3"; bad=1; fi; }

# Alles aus install.sh außer dem Aufruf von main. Was es auf dem System nicht gibt, ist nachgestellt
sed '$d' install.sh >/tmp/install.sh
cat >/tmp/nachbau.sh <<'EOF'
. /tmp/install.sh
systemctl() { :; }; journalctl() { :; }; selinux() { return 1; }; build_images() { :; }; healthy() { return "${KRANK:-0}"; }; finish() { :; }
LISTEN='' TMP=/tmp/paket
EOF
echo instanceforge:x:900:900::/:/bin/false >>/etc/passwd; echo instanceforge:x:900: >>/etc/group

fresh() {
    rm -rf /ziel /var/lib/instanceforge /opt/instanceforge* /tmp/paket
    mkdir -p /ziel /tmp/paket/new /opt/instanceforge /etc/systemd/system; echo geheim >/ziel/panel.db
    install -d -o instanceforge -g instanceforge -m 700 /var/lib/instanceforge
    runuser -u instanceforge -- sh -c 'echo alt >/var/lib/instanceforge/panel.db'
    echo 1 >/opt/instanceforge/VERSION; echo 2 >/tmp/paket/new/VERSION; echo alt >/etc/systemd/system/instanceforge.service
}
run() { bash -c '. /tmp/nachbau.sh; eval "$1"' _ "$1" >/tmp/aus 2>&1 || true; }
target() { echo "$(stat -c '%U %a' /ziel) $(cat /ziel/panel.db)"; }

fresh; run update
check "Update" "$(cat /opt/instanceforge/VERSION) $(stat -c '%U %a' /var/lib/instanceforge/{servers,accounts,https,before-update} | sort -u)" "2 instanceforge 700"

check "Härtung des Dienstes" "$(grep -cE '^(NoNewPrivileges|ProtectSystem|ProtectHome|RestrictNamespaces|RestrictRealtime|MemoryDenyWriteExecute|SystemCallArchitectures|RestrictAddressFamilies)=' /etc/systemd/system/instanceforge.service)" 8

for d in servers accounts https; do
    fresh; runuser -u instanceforge -- ln -s /ziel "/var/lib/instanceforge/$d"; run update
    check "Verweis statt $d" "$(target)" "root 755 geheim"
    check "Verweis statt $d: das Panel bleibt, wie es war" "$(cat /opt/instanceforge/VERSION)" 1
done

# Ein eigener Ordner auf einer anderen Platte
fresh; install -d -o instanceforge -m 700 /ziel/platte; runuser -u instanceforge -- ln -s /ziel/platte /var/lib/instanceforge/servers; run update
check "Verweis auf einen eigenen Ordner" "$(cat /opt/instanceforge/VERSION)" 2

fresh; KRANK=1 run update
check "Zurück zur alten Version" "$(cat /opt/instanceforge/VERSION) $(stat -c %U /var/lib/instanceforge/panel.db) $(cat /var/lib/instanceforge/panel.db)" "1 instanceforge alt"

# Der Verweis entsteht erst zwischen Löschen und Kopieren
fresh; KRANK=1 run 'rm() { command rm "$@"; [[ "$*" != "-f "*panel.db* ]] || runuser -u instanceforge -- ln -s /ziel/panel.db /var/lib/instanceforge/panel.db; }; update'
check "Verweis beim Zurückspielen" "$(target)" "root 755 geheim"

# https.sh: Nur ein Name darf bis in die Caddyfile kommen, und nichts vom Inhalt fremder Dateien in den Stand
mkdir -p /etc/caddy /run/instanceforge-https /tmp/bin; echo INSTANCEFORGE_LISTEN=0.0.0.0:8080 >/etc/instanceforge.env
for p in caddy ss systemctl journalctl sleep; do printf '#!/bin/sh\n' >/tmp/bin/$p; done; printf '#!/bin/sh\n' >/tmp/bin/curl; chmod 755 /tmp/bin/*
https() { rm -f /etc/caddy/* /run/instanceforge-https/*; PATH=/tmp/bin:$PATH bash https.sh >/dev/null 2>&1 || true; echo "$(head -n 2 /run/instanceforge-https/status | tr '\n' ' ')$(ls /etc/caddy)"; }
fresh; mkdir /var/lib/instanceforge/https; wish=/var/lib/instanceforge/https/domain
# shellcheck disable=SC2016
for text in 'a.example {' 'a.example, b.example' 'a.example}' '{$HOME}.example' '../x.example' 'a.example#' $'a.example\timport /etc/shadow' '*.example' 'a.example:443' 'http://a.example' $'a.example\v{'; do
    printf '%s\n1\n' "$text" >"$wish"; check "https.sh lehnt ab: $(printf %q "$text")" "$(https)" "name  "
done
printf 'a.example\nimport /etc/shadow\n' >"$wish"; check "https.sh nimmt nur die erste Zeile" "$(https | head -n 1)$(grep -c shadow /etc/caddy/*.caddy)" "ready a.example Caddyfile0"
ln -sf /etc/shadow "$wish"; check "https.sh verrät keine fremde Datei" "$(https)" "name  "
rm "$wish"; printf 'a.example\n' >"$wish"
check "https.sh verlegt Caddys Verwaltung" "$(https >/dev/null; head -n 2 /etc/caddy/instanceforge.caddy | tail -n 1)" "    admin unix//var/lib/caddy/instanceforge-admin.sock"
printf ':81 {\n}\n' >/tmp/eigene
check "https.sh lässt eine eigene Caddyfile in Ruhe" "$(rm -f /etc/caddy/*; cp /tmp/eigene /etc/caddy/Caddyfile; PATH=/tmp/bin:$PATH bash https.sh >/dev/null 2>&1; grep -c admin /etc/caddy/*.caddy; head -n 1 /etc/caddy/Caddyfile)" "0
:81 {"

# Der Befehl instanceforge
command=/usr/local/bin/instanceforge
fresh; run update
check "Befehl angelegt" "$(readlink $command)" /opt/instanceforge/befehl.sh
run update; check "Befehl nach einem weiteren Update" "$(readlink $command) $(grep -c Achtung /tmp/aus)" "/opt/instanceforge/befehl.sh 0"
run remove_command; check "Befehl entfernt" "$(ls -A /usr/local/bin)" ""
fresh; KRANK=1 run update; check "Kein Befehl für eine alte Version, die ihn nicht kennt" "$(ls -A /usr/local/bin)" ""
# shellcheck disable=SC2016
for foreign in 'echo fremd >$command' 'ln -s /ziel/panel.db $command' 'ln -s /gibt/es/nicht $command'; do
    eval "$foreign"; before=$(ls -l $command; cat $command 2>&1 || true); fresh; run update; hint=$(grep -c "$command" /tmp/aus); run remove_command
    check "Fremdes bleibt: $foreign" "$hint $(ls -l $command; cat $command 2>&1 || true)" "1 $before"; rm $command
done
# Auf manchen Systemen findet sudo nichts in /usr/local/bin
fresh; run 'sudo() { echo /usr/sbin:/usr/bin; }; update'; check "Befehl in /usr/bin" "$(readlink /usr/bin/instanceforge) $(ls -A /usr/local/bin)" "/opt/instanceforge/befehl.sh "
run remove_command; check "auch dort entfernt" "$(readlink /usr/bin/instanceforge || echo weg)" weg

# befehl.sh startet das Programm nie als root und verrät ihm kein Terminal. Das Programm ist hier nachgestellt
fresh; cp befehl.sh /opt/instanceforge/; chmod 755 /opt/instanceforge/befehl.sh
# shellcheck disable=SC2016
printf '#!/bin/sh\necho "$(id -un) $PWD $INSTANCEFORGE_DATA $GEHEIM $*"; (: </dev/tty) 2>/dev/null && echo Terminal; printf "a\\033[31mb\\n"; exit 7\n' >/opt/instanceforge/instanceforge; chmod 755 /opt/instanceforge/instanceforge
for line in 'INSTANCEFORGE_DATA=/srv/mit leer' 'INSTANCEFORGE_DATA="/srv/mit leer"  ' "INSTANCEFORGE_DATA='/srv/mit leer'"; do
    printf 'INSTANCEFORGE_DATA=/alt\n%s\nINSTANCEFORGE_LISTEN=x\n' "$line" >/etc/instanceforge.env
    check "Befehl mit $line" "$(GEHEIM=x script -qec '/opt/instanceforge/befehl.sh reset-password "a b"; echo $?' /dev/null | tr -d '\r')" $'instanceforge / /srv/mit leer  reset-password a b\na[31mb\n7'
done
check "Befehl ohne root" "$(LANG=de_DE.UTF-8 runuser -u instanceforge -- /opt/instanceforge/befehl.sh reset-password 2>&1)" "Bitte mit sudo oder als root ausführen."
exit $bad
