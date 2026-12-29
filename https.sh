#!/usr/bin/env bash
# Hilfsdienst mit Root-Rechten: macht das Panel unter dem gewünschten Namen per HTTPS erreichbar oder schaltet das wieder aus.
# systemd startet ihn, sobald sich $WISH ändert. Den Inhalt schreibt das Panel, ihm wird hier nicht vertraut.
set -Eeuo pipefail

NAME=instanceforge
VARS=INSTANCEFORGE
WISH=/var/lib/$NAME/https/domain
STATUS=/run/$NAME-https/status
SITE=/etc/caddy/$NAME.caddy
MAIN=/etc/caddy/Caddyfile
OWN=/usr/local/bin/caddy
OWN_UNIT=/etc/systemd/system/caddy.service
ADMIN=/var/lib/caddy/$NAME-admin.sock
# Was hier umgestellt wurde, steht in $SITE, damit `off` genau das zurücknimmt
UFW='# Port 80 und 443 in ufw geöffnet'
FIREWALLD='# Port 80 und 443 in firewalld geöffnet'
SELINUX='# httpd_can_network_connect in SELinux eingeschaltet'
export LC_ALL=C PATH=$PATH:/usr/local/bin

# Erste Zeile: der Name. Die zweite ändert sich bei jedem Speichern, damit auch derselbe Name einen neuen Versuch auslöst
wish() { head -c 300 "$WISH" 2>/dev/null | tr -d '\r\0' || true; }
# Stand für das Panel: Kennwort, Name, Meldung von Let's Encrypt
report() {
    printf '%s\n%s\n%s\n' "$1" "$DOMAIN" "${2:-}" >"$STATUS.new"
    chmod 644 "$STATUS.new"; mv -f "$STATUS.new" "$STATUS"
}
fail() { report "$1"; echo "$DOMAIN: $1" >&2; }

ready() { curl -sS -m 3 -o /dev/null --resolve "$DOMAIN:443:127.0.0.1" "https://$DOMAIN/" 2>/dev/null; }
# Letzte Begründung, warum es noch kein Zertifikat gibt. Von ZeroSSL, Caddys Ersatz ohne Konto, kommt nichts Brauchbares
reason() {
    journalctl -u caddy --since "@$SINCE" -o cat --no-pager 2>/dev/null \
        | grep -F '"could not get certificate from issuer"' | grep -F "\"identifier\":\"$DOMAIN\"" | grep -v zerossl \
        | sed -n 's/.*"error":"\(\([^"\\]\|\\.\)*\)".*/\1/p' | tail -n 1 \
        | sed 's/.*urn:ietf:params:acme:error:[A-Za-z]* - //' | tr -d '\134' | cut -c1-300 || true
}

marked() { grep -qxF "$1" "$SITE" 2>/dev/null; }
# firewalld merkt sich Regeln für jetzt und für später getrennt
firewalld() { firewall-cmd -q "$@" && firewall-cmd -q --permanent "$@"; }

# Öffnet die Ports in der Firewall und gibt aus, was dafür umgestellt wurde
allow() {
    if marked "$UFW" || { command -v ufw >/dev/null && [[ $(ufw status 2>/dev/null) == "Status: active"* && $(ufw allow 80,443/tcp) == *"Rule added"* ]]; }; then echo "$UFW"; fi
    if marked "$FIREWALLD"; then echo "$FIREWALLD"
    elif command -v firewall-cmd >/dev/null && firewall-cmd -q --state 2>/dev/null && ! firewall-cmd -q --query-port=80/tcp && ! firewall-cmd -q --query-port=443/tcp; then
        if firewalld --add-port=80/tcp --add-port=443/tcp; then echo "$FIREWALLD"; fi
    fi
    # Sonst darf Caddy aus dem Paket nicht mit dem Panel sprechen
    if marked "$SELINUX" || { command -v selinuxenabled >/dev/null && selinuxenabled && [[ $(getsebool httpd_can_network_connect 2>/dev/null) == *off ]] && setsebool -P httpd_can_network_connect 1; }; then echo "$SELINUX"; fi
}

# Caddy aus den Paketquellen, dann kommen Updates mit dem System. Wo es keines gibt, das Programm vom Hersteller
install_caddy() {
    if command -v apt-get >/dev/null; then
        export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
        apt-get -q -o DPkg::Lock::Timeout=300 update || true
        apt-get -q -y -o DPkg::Lock::Timeout=300 install caddy || true
    elif command -v dnf >/dev/null; then dnf -y install caddy || { dnf -y install epel-release && dnf -y install caddy; } || true
    elif command -v zypper >/dev/null; then zypper -n install caddy || true
    elif command -v pacman >/dev/null; then pacman -S --needed --noconfirm caddy || true
    fi
    command -v caddy >/dev/null || own_caddy
}

# Installiert oder erneuert das Programm von github.com/caddyserver
own_caddy() {
    local url=https://github.com/caddyserver/caddy/releases version file dir
    version=$(curl -fsSI --proto '=https' --retry 3 "$url/latest" | tr -d '\r' | sed -n 's|^[Ll]ocation: .*/tag/v\([0-9.]*\)$|\1|p')
    [ -n "$version" ] || return 1
    if [ -x "$OWN" ] && [[ $("$OWN" version) == "v$version "* ]]; then return 0; fi
    file=caddy_${version}_linux_amd64.tar.gz; dir=$(mktemp -d)
    if ! { curl -fsSL --proto '=https' --retry 3 -o "$dir/$file" "$url/download/v$version/$file" \
        && curl -fsSL --proto '=https' --retry 3 -o "$dir/sums" "$url/download/v$version/caddy_${version}_checksums.txt" \
        && (cd "$dir" && grep -F "  $file" sums | sha512sum --quiet -c) && tar -xzf "$dir/$file" -C "$dir" --no-same-owner caddy; }; then rm -rf "$dir"; return 1; fi
    # Erst daneben, dann tauschen: Ein laufendes Programm lässt sich nicht überschreiben
    install -D -m 755 "$dir/caddy" "$OWN.new"; mv -f "$OWN.new" "$OWN"; rm -rf "$dir"
    getent passwd caddy >/dev/null || useradd --system --user-group --home-dir /var/lib/caddy --create-home --shell "$(command -v nologin || echo /bin/false)" caddy
    mkdir -p /etc/caddy
    cat >"$OWN_UNIT" <<EOF
# Angelegt von $NAME, weil es hier kein Paket für Caddy gibt
[Unit]
Description=Caddy
After=network-online.target
Wants=network-online.target

[Service]
Type=notify
User=caddy
Group=caddy
ExecStart=$OWN run --environ --config $MAIN
ExecReload=$OWN reload --config $MAIN --force
TimeoutStopSec=5s
LimitNOFILE=1048576
PrivateTmp=true
ProtectSystem=full
AmbientCapabilities=CAP_NET_BIND_SERVICE

[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    # Ein schon laufendes Caddy übernimmt die neue Version erst so
    systemctl try-restart caddy || true
}
is_own() { grep -qs "^# Angelegt von $NAME," "$OWN_UNIT"; }

# Zieht die Verwaltung um, erreicht das Neuladen das laufende Caddy nicht mehr. Dann hilft nur ein Neustart
apply() { systemctl reload-or-restart caddy || systemctl restart caddy; }
# Caddys Verwaltung lauscht sonst auf 127.0.0.1:2019 und gibt jedem Programm auf diesem Rechner die Schlüssel der Zertifikate.
# In eine eigene Caddyfile greift das Panel nicht ein: Dort dürfen globale Einstellungen nur einmal stehen
write_site() {
    {
        if [ "$1" = private ]; then printf '{\n    admin unix/%s\n}\n' "$ADMIN"; fi
        echo '# Vom Panel angelegt: Einstellungen, Zugriff von außen'
        [ -z "$changed" ] || echo "$changed"
        printf '%s {\n    encode gzip\n    header Strict-Transport-Security max-age=15552000\n    reverse_proxy %s\n}\n' "$DOMAIN" "$target"
    } >"$SITE"
}

off() {
    [ -f "$SITE" ] || return 0
    if marked "$UFW"; then ufw delete allow 80,443/tcp >/dev/null 2>&1 || true; fi
    if marked "$FIREWALLD"; then firewalld --remove-port=80/tcp --remove-port=443/tcp || true; fi
    if marked "$SELINUX"; then setsebool -P httpd_can_network_connect 0 || true; fi
    rm -f "$SITE"; sed -i "\#^import $SITE\$#d" "$MAIN"
    # Eine leere Datei nimmt Caddy nicht an und behielte die alte Weiterleitung
    if [ -s "$MAIN" ]; then apply || true; else systemctl disable --now --quiet caddy || true; fi
}

on() {
    local port who changed target admin fresh=''
    if ! [[ $DOMAIN =~ ^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]$ ]]; then DOMAIN=''; fail name; return 1; fi
    report busy
    for port in 80 443; do
        who=$(ss -Hltnp "sport = :$port")
        if [ -n "$who" ] && [[ $who != *'"caddy"'* ]]; then fail "port-$port"; return 1; fi
    done
    if ! command -v caddy >/dev/null; then
        fresh=1
        if ! install_caddy; then fail install; return 1; fi
    # Um dieses Caddy kümmert sich sonst niemand. Ohne Verbindung läuft das alte weiter
    elif is_own; then own_caddy || true
    fi
    # Die mitgelieferte Beispielseite braucht niemand. Eine eigene Caddyfile bleibt, wie sie ist
    [ -z "$fresh" ] || : >"$MAIN"
    changed=$(allow)
    target=$(sed -n "s/^${VARS}_LISTEN=//p" "/etc/$NAME.env" | sed 's/^0\.0\.0\.0:/127.0.0.1:/')
    grep -qxF "import $SITE" "$MAIN" 2>/dev/null || printf 'import %s\n' "$SITE" >>"$MAIN"
    if grep -vxF "import $SITE" "$MAIN" | grep -q '[^[:space:]]'; then admin=shared; else admin=private; fi
    write_site "$admin"
    if ! caddy validate --config "$MAIN" --adapter caddyfile; then off; fail caddy; return 1; fi
    systemctl enable --quiet caddy
    apply && return 0
    # Etwa wenn SELinux den Socket verbietet: lieber wie früher als gar nicht
    if [ "$admin" = private ]; then write_site shared; systemctl restart caddy && return 0; fi
    fail caddy; return 1
}

if [ "${1:-}" = --off ]; then
    off
    # Das Programm vom Hersteller geht mit, solange niemand sonst es benutzt
    if is_own && [ ! -s "$MAIN" ]; then rm -f "$OWN" "$OWN_UNIT"; systemctl daemon-reload; fi
    exit 0
fi

# Ändert sich der Wunsch während der Arbeit, geht es von vorn los: systemd startet den Dienst dann nicht noch einmal
while :; do
    WANTED=$(wish); DOMAIN=${WANTED%%$'\n'*}; SINCE=$(date +%s)
    if [ -z "$DOMAIN" ]; then off; report off
    elif on; then
        report wait
        for _ in $(seq 100); do
            if ready; then report ready; break; fi
            [ "$(wish)" = "$WANTED" ] || break
            report wait "$(reason)"
            sleep 3
        done
    fi
    [ "$(wish)" != "$WANTED" ] || break
done
