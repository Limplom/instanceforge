#!/usr/bin/env bash
# Der Befehl `instanceforge`, install.sh legt einen Verweis hierher an. Bisher kann er nur ein Passwort zurücksetzen.
# Der Datenordner gehört dem Panel, und ihm wird hier nicht vertraut: Root folgte sonst Verweisen, die es dort anlegt.
# Deshalb öffnet nur das Programm selbst die Datenbank, mit den Rechten des Panels.
set -euo pipefail

NAME=instanceforge
VARS=INSTANCEFORGE
APP=/opt/$NAME
CONF=/etc/$NAME.env

case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in de*) LANGUAGE=de ;; *) LANGUAGE=en ;; esac
[ $# -gt 0 ] || set -- --help
for a in "$@"; do case "$a" in -h | --help) exec env "LC_ALL=$LANGUAGE" "$APP/$NAME" --help ;; esac; done
if [ "$(id -u)" != 0 ]; then
    if [ "$LANGUAGE" = de ]; then echo "Bitte mit sudo oder als root ausführen." >&2; else echo "Please run with sudo or as root." >&2; fi
    exit 1
fi

# Wie systemd: Der letzte Eintrag zählt, Anführungszeichen gehören nicht dazu
DATA=$(sed -n "s/^[[:space:]]*${VARS}_DATA=//p" "$CONF" | tail -n 1 | sed "s/[[:space:]]*\$//; s/^\"\(.*\)\"\$/\1/; s/^'\(.*\)'\$/\1/")
cd /
# Ohne Terminal: Ein übernommenes Panel darf Prozesse mit seinen Rechten steuern und tippte sonst als root Befehle ein.
# Aus demselben Grund kommen keine Steuerzeichen durch
setsid -w runuser -u "$NAME" -- env -i "PATH=$PATH" "LC_ALL=$LANGUAGE" "${VARS}_DATA=${DATA:-/var/lib/$NAME}" "$APP/$NAME" "$@" </dev/null 2>&1 | LC_ALL=C tr -d '\000-\010\013-\037\177'
