#!/bin/bash
# Nachgebautes SteamCMD. Es spricht nie mit Steam. Das Verhalten hängt vom Accountnamen ab:
#   falsch     Passwort wird abgelehnt          limit   zu viele Versuche
#   app, mail  fragt nach einem Code (AB2CD)     handy   wartet auf die Bestätigung in der App
#   langsam*   Laden dauert länger               andere  Anmeldung klappt sofort
# Aufrufe landen in aufrufe.txt, das zuletzt empfangene Passwort in empfangen.txt (beides neben diesem Skript).
# In der Rust-Fassung läuft es in einem Container und beides verschwindet mit ihm. Deshalb nennt es anonyme Aufrufe und
# die Prüfsumme des Passworts auch in seiner Ausgabe und meldet, wenn das Passwort in der Befehlszeile stand.
here=$(dirname "$0")
printf '%s\t%s\n' "$HOME" "$*" >> "$here/aufrufe.txt"
alles=" $* "
login= app= dir=. logout=
while [ $# -gt 0 ]; do
  case "$1" in
    +login) login=$2; shift;;
    +force_install_dir) dir=$2; shift;;
    +app_update) app=$2; shift;;
    +logout) logout=1;;
  esac
  shift
done
token="$HOME/Steam/config/config.vdf"

if [ -n "$logout" ]; then rm -f "$token"; exit 0; fi

if [ -n "$app" ]; then
  if [ "$login" != anonymous ]; then
    if ! grep -qs "TOKEN-$login-" "$token"; then echo "Cached credentials not found."; echo "FAILED (No cached credentials)"; exit 5; fi
    echo "Logging in user '$login' [U:1:12345678] to Steam Public...OK"
  else echo "Aufruf:$alles"; echo "Connecting anonymously to Steam Public...OK"; fi
  if [ "$app" = 666 ]; then echo "ERROR! Failed to install app '666' (No subscription)"; exit 8; fi
  if [ "$app" = 602 ] && [ ! -f "$dir/angefangen" ]; then touch "$dir/angefangen"; echo "Error! App '602' state is 0x602 after update job."; exit 8; fi
  if [ "$app" = 777 ]; then sleep 60; fi
  # Belegt beim ersten Mal 1,1 GB und wird nicht fertig
  if [ "$app" = 888 ] && [ ! -f "$dir/angefangen" ]; then touch "$dir/angefangen"; mkdir -p "$dir/steamapps/downloading/888"; fallocate -l 1100M "$dir/steamapps/downloading/888/x"; sleep 60; fi
  case "$login" in langsam*) sleep 2;; *) sleep 0.4;; esac
  mkdir -p "$dir/steamapps"
  printf '"AppState"\n{\n\t"appid"\t\t"%s"\n\t"LastUpdated"\t\t"1766500000"\n\t"buildid"\t\t"17654321"\n}\n' "$app" > "$dir/steamapps/appmanifest_$app.acf"
  echo "Success! App '$app' fully installed."
  exit 0
fi

ask() { printf '\033[1m%s\033[0m' "$1"; IFS= read -r answer; }
printf 'Cached credentials not found.\n\n'
ask "password: "
printf '%s' "$answer" > "$here/empfangen.txt"
echo "Proceeding with login using username/password."
echo "Prüfsumme: $(printf %s "$answer" | sha256sum | cut -d" " -f1)"
case "$alles" in *" $answer "*) echo "PASSWORT IN DER BEFEHLSZEILE";; esac
printf 'Logging in user...'
sleep 0.4
case "$login" in
  falsch) echo "ERROR (Invalid Password)"; exit 5;;
  limit) echo "FAILED (Rate Limit Exceeded)"; exit 5;;
  handy) printf '\nPlease confirm the login in the Steam Mobile app on your phone.\n'; sleep 0.8;;
  app|mail)
    [ "$login" = app ] && question="Two-factor code:" || question="Steam Guard code:"
    while printf '\nEnter it\n'; ask "$question"; [ "$answer" != AB2CD ]; do echo "FAILED (Two-factor code mismatch)"; done;;
esac
mkdir -p "$HOME/Steam/config"
echo "TOKEN-$login-geheim" > "$token"
echo OK
