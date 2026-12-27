#!/bin/bash
# Nachgebautes SteamCMD. Der Accountname bestimmt das Verhalten; gemerkt wird sich ein erkennbares Token.
user= app= out=
while [ $# -gt 0 ]; do
  case $1 in +login) user=$2; shift ;; +app_update) app=$2; shift ;; +logout) out=1 ;; esac
  shift
done
token=$HOME/Steam/config/config.vdf
echo "Arbeitsordner $PWD"
ask() { printf '\e[1m%s\e[0m' "$1"; IFS= read -r answer; }
if [ "$user" = anonymous ]; then echo "Connecting anonymously to Steam Public...OK"
elif grep -qs "ANMELDETOKEN-$user" "$token"; then echo "Logging in user '$user' [U:1:4711] to Steam Public...OK"
else
  printf 'Cached credentials not found.\n\n'
  ask 'password: ' || { echo 'ERROR (Invalid Password)'; exit 5; }
  mkdir -p "${token%/*}"
  printf %s "$answer" | sha256sum | cut -d' ' -f1 > "$HOME/pruefsumme"
  printf '\nProceeding with login using username/password.\nGeschwätzig: %s\nLogging in user...' "$answer"
  sleep .3
  code() { while ask "$(printf '\nEnter it\n%s' "$1")"; [ "$answer" != AB2CD ]; do printf '\nFAILED (Two-factor code mismatch)\n'; done; }
  case $user in
    falsch) echo 'ERROR (Invalid Password)'; exit 5 ;;
    nochmal) echo; ask 'password: ' ;;
    limit) echo 'FAILED (Rate Limit Exceeded)'; exit 5 ;;
    handy) printf '\nPlease confirm the login in the Steam Mobile app on your phone.\n'; sleep 2 ;;
    app) code 'Two-factor code:' ;;
    mail) code 'Steam Guard code:' ;;
  esac
  [ "$user" = abgelaufen ] || echo "ANMELDETOKEN-$user" > "$token"
  echo OK
fi
[ -z "$out" ] || rm -f "$token"
if [ -n "$app" ]; then
  [ ! -e /server/steamapps/appmanifest_999.acf ] || echo "FALLE: fremde Buchführung"
  [ ! -e "/server/steamapps/appmanifest_$app.acf" ] || echo "Buchführung vorhanden"
  # Schreibt wie das echte SteamCMD durch Verweise hindurch
  for f in config/config.vdf start.sh gut/spiel.dat steamapps/downloading/x; do
    mkdir -p "$(dirname "/server/$f")"
    echo Spieldatei > "/server/$f"
  done
  printf '"AppState"\n{\n\t"appid"\t\t"%s"\n\t"buildid"\t\t"42"\n\t"LastUpdated"\t\t"1798148646"\n}\n' "$app" > "/server/steamapps/appmanifest_$app.acf"
  sleep .5
  echo "Success! App '$app' fully installed."
fi
