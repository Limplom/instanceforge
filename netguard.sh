#!/usr/bin/env bash
# Hilfsdienst mit Root-Rechten: Aus den Containern des Panels geht es nur ins Internet, nicht an diesen Rechner und nicht
# ins Heimnetz. Er lädt dafür eine eigene Tabelle in nftables, prüft sie laufend und meldet den Stand an das Panel.
# Aufruf: --watch als Dienst, --off zum Abschalten, ohne Angabe einmal einrichten
set -uo pipefail

NAME=instanceforge
SERVICE=$NAME-netguard
LIST=/etc/$NAME-lan.conf
RUN=/run/$SERVICE
STATE=/var/lib/$SERVICE
# So beginnen die Netzschnittstellen des Panels, siehe src/runtime/docker.rs
PREFIX=iforge-
EVERY=30
export LC_ALL=C PATH=$PATH:/usr/sbin:/sbin
umask 022

# Private, lokale und reservierte Bereiche. Bei IPv6 ist umgekehrt nur das öffentliche Netz offen
CLOSED4=(0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.0.0.0/24 192.168.0.0/16 198.18.0.0/15 224.0.0.0/3)
CLOSED6=(2002::/16)

say() { [ "${SAID:-}" = "$*" ] || printf '%s\n' "$*" >&2; SAID=$*; }

# Punkt für Punkt geprüft: Was hier durchkommt, steht so in den Regeln
is_ip4() {
    local n='(0|[1-9][0-9]{0,2})' i
    [[ $1 =~ ^$n\.$n\.$n\.$n$ ]] || return 1
    for i in 1 2 3 4; do [ "${BASH_REMATCH[i]}" -le 255 ] || return 1; done
}

# Ausnahmen lesen. Ungültige Zeilen zählen nicht und öffnen nichts, die übrigen gelten
read_list() {
    OPEN=() SKIPPED=()
    local line rest host port proto n=0
    [ -e "$LIST" ] || return 0
    # Wer die Datei ändern kann, bestimmt die Regeln. Das darf nur Root sein
    if [ ! -f "$LIST" ] || [ "$(stat -Lc %u "$LIST")" != 0 ] || [ $((0$(stat -Lc %a "$LIST") & 022)) != 0 ]; then SKIPPED=(0); return 0; fi
    while IFS= read -r line || [ -n "$line" ]; do
        n=$((n + 1)); line=${line%%#*}; line=${line%$'\r'}
        read -r line rest <<<"$line"
        [ -n "$line" ] || continue
        proto=tcp
        case "$line" in */tcp) line=${line%/tcp} ;; */udp) line=${line%/udp} proto=udp ;; esac
        host=${line%:*} port=${line##*:}
        if [ -z "$rest" ] && [[ $line == *:* && $port =~ ^[1-9][0-9]{0,4}$ ]] && [ "$port" -le 65535 ] && is_ip4 "$host" \
            && [[ ! $host =~ ^(0|127|22[4-9]|2[3-5][0-9])\. ]]; then OPEN+=("$host:$port/$proto"); else SKIPPED+=("$n"); fi
    done <"$LIST"
}

# Netze, in denen dieser Rechner selbst hängt, auch mit öffentlichen Adressen
own_nets() { ip -o "-$1" addr show scope global 2>/dev/null | awk '{print $4; if ($5 == "peer") print $6}' | sort -u; }

# Hauptversion des laufenden Docker. Nach einem Update ist das Programm oft schon neuer als der Dienst, deshalb wird der
# gefragt. Beim Hochfahren läuft er noch nicht, dann zählt das Programm
docker_version() {
    { if systemctl is-active --quiet docker; then curl -fsS -m 5 --unix-socket /var/run/docker.sock http://docker/version; echo; fi; dockerd --version; } 2>/dev/null \
        | grep -oE '^Docker version [0-9]+|"Version":"[0-9]+' | head -n 1 | grep -oE '[0-9]+$'
}

# DNS-Server im Heimnetz, die Docker aus dem Container heraus fragt. Seit Version 28 tut es das bei denen des Rechners
# selbst nicht mehr, sondern nur noch bei eigens in daemon.json eingetragenen
dns_servers() {
    local file=/etc/resolv.conf major ip
    major=$(docker_version)
    {
        if [ "${major:-0}" -lt 28 ]; then
            # Steht dort nur systemd-resolved, nimmt Docker dessen Liste
            [ "$(sed -n 's/^nameserver[[:space:]]*//p' "$file" 2>/dev/null | sort -u)" != 127.0.0.53 ] || file=/run/systemd/resolve/resolv.conf
            sed -n 's/^nameserver[[:space:]]*\([0-9.]*\).*/\1/p' "$file" 2>/dev/null
        fi
        tr -d ' \t\n' 2>/dev/null </etc/docker/daemon.json | sed -n 's/.*"dns":\[\([^]]*\)\].*/\1/p' | tr -d '"' | tr ',' '\n'
    } | sort -u | while IFS= read -r ip; do if is_ip4 "$ip" && [[ $ip != 127.* ]]; then echo "$ip"; fi; done
}

# Netze aus älteren Versionen haben keinen festen Namen. Docker läuft beim Hochfahren noch nicht, deshalb gemerkt
old_bridges() {
    local ids id driver bridge
    if systemctl is-active --quiet docker && ids=$(timeout 10 docker network ls -q --no-trunc --filter "label=$NAME.instance" 2>/dev/null); then
        for id in $ids; do
            read -r driver bridge < <(timeout 10 docker network inspect -f '{{.Driver}} {{index .Options "com.docker.network.bridge.name"}}' "$id" 2>/dev/null)
            [ "${driver:-}" = bridge ] || continue
            [[ $bridge == "$PREFIX"* ]] || echo "${bridge:-br-${id:0:12}}"
        done | sort >"$STATE/bridges.new" && mv "$STATE/bridges.new" "$STATE/bridges"
    fi
    grep -xE '[A-Za-z0-9_.-]{1,15}' "$STATE/bridges" 2>/dev/null
}

elements() { [ $# = 0 ] || (IFS=,; echo "elements = { $* }"); }

rules() {
    local b o tcp=() udp=() dns=() bridges=("$PREFIX*") closed4 closed6
    mapfile -t -O 1 bridges < <(old_bridges)
    mapfile -t closed4 < <(own_nets 4); mapfile -t closed6 < <(own_nets 6); mapfile -t dns < <(dns_servers)
    for o in "${OPEN[@]}"; do
        b=${o%/*}; b="${b%:*} . ${b##*:}"
        if [[ $o == */udp ]]; then udp+=("$b"); else tcp+=("$b"); fi
    done
    cat <<END
table inet $NAME
delete table inet $NAME
table inet $NAME {
    set closed4 { type ipv4_addr; flags interval; auto-merge; $(elements "${CLOSED4[@]}" "${closed4[@]}"); }
    set closed6 { type ipv6_addr; flags interval; auto-merge; $(elements "${CLOSED6[@]}" "${closed6[@]}"); }
    set dns { type ipv4_addr; $(elements "${dns[@]}"); }
    set open_tcp { type ipv4_addr . inet_service; $(elements "${tcp[@]}"); }
    set open_udp { type ipv4_addr . inet_service; $(elements "${udp[@]}"); }
    chain allowed {
        ct direction reply accept
        ip daddr @dns udp dport 53 accept
        ip daddr @dns tcp dport 53 accept
        ip daddr . tcp dport @open_tcp accept
        ip daddr . udp dport @open_udp accept
    }
    chain host {
        jump allowed
        icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit } accept
        reject with icmpx type admin-prohibited
    }
    chain lan {
        jump allowed
        ip daddr @closed4 reject with icmpx type admin-prohibited
        ip6 daddr != 2000::/3 reject with icmpx type admin-prohibited
        ip6 daddr @closed6 reject with icmpx type admin-prohibited
    }
    chain input {
        type filter hook input priority -10; policy accept;
$(printf '        iifname "%s" jump host\n' "${bridges[@]}")
    }
    chain forward {
        type filter hook forward priority -10; policy accept;
$(printf '        iifname "%s" jump lan\n' "${bridges[@]}")
    }
}
END
    # Untereinander: schon Docker trennt die Container (enable_icc), das hier gilt auch, wenn dessen Regeln fehlen
    printf 'table bridge %s\ndelete table bridge %s\ntable bridge %s {\n    chain forward {\n        type filter hook forward priority 0; policy accept;\n' "$NAME" "$NAME" "$NAME" >"$RUN/bridge.nft"
    printf '        meta ibrname "%s" drop\n' "${bridges[@]}" >>"$RUN/bridge.nft"
    printf '    }\n}\n' >>"$RUN/bridge.nft"
}

loaded() { nft -s list table inet "$NAME" 2>/dev/null; nft -s list table bridge "$NAME" 2>/dev/null; }

# Die erste Zeile liest das Panel als Zustand, die zweite als offene Ausnahmen, die dritte als übergangene Zeilen
report() {
    printf '%s\n%s\n%s\n' "$1" "${OPEN[*]}" "${SKIPPED[*]}" >"$RUN/status.new" && mv "$RUN/status.new" "$RUN/status"
}

apply() {
    local want error
    read_list
    if ! command -v nft >/dev/null; then say "nft fehlt. Bitte das Paket nftables installieren."; report nft; return 1; fi
    want=$(rules; cat "$RUN/bridge.nft")
    # Neu laden nur, wenn sich etwas geändert hat oder jemand die Tabelle gelöscht oder verändert hat
    if [ "$want" != "${LAST:-}" ] || [ "$(loaded)" != "${SEEN:-}" ]; then
        if ! error=$(nft -f - <<<"${want%%table bridge*}" 2>&1); then say "Die Regeln ließen sich nicht laden: $error"; report rules; LAST=''; return 1; fi
        error=$(nft -f "$RUN/bridge.nft" 2>&1) || say "Die zusätzliche Trennung der Container ließ sich nicht laden, es bleibt die von Docker: $error"
        LAST=$want SEEN=$(loaded)
        say "Regeln geladen. Ausnahmen: ${OPEN[*]:-keine}.${SKIPPED[*]:+ In $LIST übergangene Zeilen: ${SKIPPED[*]} (0: die ganze Datei, sie darf nur root gehören und nur für root änderbar sein)}"
        SAID=''
    fi
    report on
}

watch() {
    local events='' line until
    while :; do
        apply
        until=$((SECONDS + EVERY))
        # Jede Änderung an den eigenen Tabellen meldet nft sofort, zum Beispiel wenn ein Neustart von nftables.service alles
        # löscht. „monitor destroy tables“ statt allem steht zwar in der Anleitung, nft 1.0.9 kennt es aber nicht
        if [ -z "$events" ] && command -v nft >/dev/null; then exec {events}< <(exec nft monitor 2>/dev/null); fi
        while [ "$SECONDS" -lt "$until" ]; do
            if [ -z "$events" ]; then sleep "$EVERY"; break; fi
            if read -r -t "$((until - SECONDS + 1))" -u "$events" line; then
                [[ $line =~ \ (inet|bridge)\ $NAME(\ |$) ]] || continue
                # Den Rest derselben Änderung mitnehmen, auch der eigenen aus apply
                while read -r -t 0.1 -u "$events" line; do :; done
                break
            elif [ $? -lt 128 ]; then exec {events}<&-; events=''; fi
        done
    done
}

off() {
    systemctl disable --now --quiet "$SERVICE" 2>/dev/null
    if command -v nft >/dev/null; then nft delete table inet "$NAME" 2>/dev/null; nft delete table bridge "$NAME" 2>/dev/null; fi
    rm -rf "$RUN" "$STATE"
}

case "${1:-}" in
    --off) off; exit 0 ;;
    --watch) mkdir -p "$RUN" "$STATE"; watch ;;
    # Auch ohne Erfolg geht es weiter: Der Dienst versucht es erneut, und das Panel zeigt den Stand
    *) mkdir -p "$RUN" "$STATE"; apply || true; exit 0 ;;
esac
