#!/usr/bin/env bash
# Installiert oder aktualisiert das Panel auf Linux mit systemd und apt, dnf, zypper oder pacman. Aufruf: siehe README.md
set -Eeuo pipefail

# Der Name steht nur hier. Umgebungsvariablen und Images heißen, wie das Programm sie erwartet.
NAME=instanceforge
TITLE=InstanceForge
REPO=Limplom/instanceforge
VARS=INSTANCEFORGE
IMAGES=instanceforge

APP=/opt/$NAME
DATA=/var/lib/$NAME
CONF=/etc/$NAME.env
UNIT=/etc/systemd/system/$NAME.service
FIRST=/run/$NAME-first.env
WISH=$DATA/https/domain
HTTPS_STATUS=/run/$NAME-https/status
GUARD=$NAME-netguard
GUARD_LIST=/etc/$NAME-lan.conf
PACKAGE=$NAME-linux-x86_64.tar.gz

case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in de*) DE=1 ;; *) DE= ;; esac
t() { if [ -n "$DE" ]; then printf '%s\n' "$1"; else printf '%s\n' "$2"; fi; }
step() { printf '\n==> '; t "$@"; }
die() { { printf '\n'; t "$@"; } >&2; exit 1; }

usage() {
    t "Aufruf: install.sh [Optionen]
  --listen ADRESSE:PORT  Adresse der Oberfläche, nur bei der ersten Installation
  --domain NAME          von außen per HTTPS erreichbar machen, auch später möglich
  --file DATEI           Paket von der Festplatte statt von GitHub
  --remove               Programm entfernen, Server und Welten bleiben erhalten" \
      "Usage: install.sh [options]
  --listen ADDRESS:PORT  address of the web interface, first installation only
  --domain NAME          make it reachable from outside via HTTPS, also possible later
  --file FILE            package from disk instead of GitHub
  --remove               remove the program, servers and worlds are kept"
}

check_system() {
    [ "$(id -u)" = 0 ] || die "Bitte mit sudo oder als root ausführen." "Please run with sudo or as root."
    [ "$(uname -m)" = x86_64 ] || die "Nur für 64-Bit-Prozessoren von Intel und AMD, SteamCMD gibt es für nichts anderes." "Only for 64-bit Intel and AMD processors, SteamCMD does not exist for others."
    [ -d /run/systemd/system ] || die "Hier läuft kein systemd." "systemd is not running here."
    # So alt darf die glibc höchstens sein, siehe paket.sh. Andere C-Bibliotheken (Alpine) kennen den Aufruf nicht
    local libc
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null | cut -d' ' -f2) || true
    if [ -z "$libc" ] || [ "$(printf '%s\n' 2.31 "$libc" | sort -V | head -n 1)" != 2.31 ]; then
        die "Dieses Linux ist zu alt oder nutzt eine andere C-Bibliothek. Nötig ist glibc 2.31 oder neuer, hier: ${libc:-keine}" "This Linux is too old or uses another C library. glibc 2.31 or newer is needed, found: ${libc:-none}"
    fi
    # shellcheck source=/dev/null
    OS=$(. /etc/os-release && echo " $ID ${ID_LIKE:-} ")
    PM=''
    local p
    for p in apt-get dnf zypper pacman; do if command -v "$p" >/dev/null; then PM=$p; break; fi; done
}

# Paketlisten holen. pacman darf das nicht ohne ein Update des ganzen Systems, das entscheidet niemand nebenbei
pkg_refresh() {
    case "$PM" in
        apt-get) LC_ALL=C apt-get -q -o DPkg::Lock::Timeout=300 update ;;
        zypper) zypper -n refresh ;;
    esac
}
pkg_install() {
    case "$PM" in
        apt-get) LC_ALL=C DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 apt-get -q -y -o DPkg::Lock::Timeout=300 install "$@" ;;
        dnf) dnf -y install "$@" ;;
        zypper) zypper -n install "$@" ;;
        pacman) pacman -S --needed --noconfirm "$@" ;;
    esac
}
pkg_known() {
    case "$PM" in
        apt-get) [[ $(LC_ALL=C apt-cache policy "$1") =~ Candidate:\ [^\(] ]] ;;
        dnf) dnf -q list "$1" >/dev/null 2>&1 ;;
        *) return 0 ;;
    esac
}

# Setzt DOCKER auf die Pakete, die hier Docker enthalten
docker_packages() {
    local p
    DOCKER=()
    case "$PM" in
        apt-get)
            # Je nach Version gibt es Befehl und Baukasten getrennt vom Dienst
            for p in docker.io docker-cli docker-buildx; do if pkg_known "$p"; then DOCKER+=("$p"); fi; done ;;
        dnf)
            if pkg_known moby-engine; then DOCKER=(moby-engine docker-cli docker-buildx)
            elif [[ $OS == *" rhel "* || $OS == *" centos "* ]]; then
                # Dort gibt es Docker nur vom Hersteller. Die Pakete sind signiert, den Schlüssel nennt die Datei
                [ -e /etc/yum.repos.d/docker-ce.repo ] || curl -fsSL --proto '=https' --retry 3 -o /etc/yum.repos.d/docker-ce.repo https://download.docker.com/linux/centos/docker-ce.repo || return 1
                DOCKER=(docker-ce docker-ce-cli containerd.io docker-buildx-plugin)
            else DOCKER=(docker); fi ;;
        zypper | pacman) DOCKER=(docker docker-buildx) ;;
    esac
    [ ${#DOCKER[@]} -gt 0 ]
}

selinux() { command -v selinuxenabled >/dev/null && selinuxenabled; }

# SteamCMD ist ein 32-Bit-Programm. Manche Kernel führen die ab Werk nicht mehr aus, zum Beispiel in openSUSE Leap 16.
# Hier läuft deshalb das kleinste davon: Es beendet sich nur
check_32bit() {
    printf '%b' '\0177\0105\0114\0106\01\01\01\00\00\00\00\00\00\00\00\00\02\00\03\00\01\00\00\00\0124\0200\04\0010\064\00\00\00\00\00\00\00\00\00\00\0000\064\00\040\00\01\00\00\00\00\00\00\00\01\00\00\00\00\00\00\00\00\0200\04\010\00\0200\04\010\0133\00\00\00\0133\00\00\00\05\00\00\00\00\020\00\0000\061\0300\0100\061\0333\0315\0200' >"$TMP/32bit"
    chmod 755 "$TMP/32bit"
    [[ $(LC_ALL=C bash -c '"$1"' _ "$TMP/32bit" 2>&1) == *"Exec format error"* ]] || return 0
    if [[ $OS == *suse* ]]; then
        die "Dieser Kernel führt keine 32-Bit-Programme aus, SteamCMD ist aber eins. Bitte einschalten, neu starten und noch einmal versuchen: zypper install grub2-compat-ia32" "This kernel does not run 32-bit programs, but SteamCMD is one. Please turn them on, reboot and try again: zypper install grub2-compat-ia32"
    fi
    die "Dieser Kernel führt keine 32-Bit-Programme aus, SteamCMD ist aber eins. Bitte mit dem Kernelparameter ia32_emulation=1 neu starten und noch einmal versuchen." "This kernel does not run 32-bit programs, but SteamCMD is one. Please reboot with the kernel parameter ia32_emulation=1 and try again."
}

install_docker() {
    local need=() log=$TMP/packages.log iproute=iproute2
    [ "$PM" != dnf ] || iproute=iproute
    command -v curl >/dev/null || need+=(curl ca-certificates)
    command -v tar >/dev/null || need+=(tar)
    command -v ss >/dev/null || need+=("$iproute")
    # Damit die Freigabe für die Serverdateien auch ein Neubeschriften übersteht
    if selinux && ! command -v semanage >/dev/null; then need+=(policycoreutils-python-utils); fi
    if ! command -v docker >/dev/null; then need+=(docker)
    elif [[ $(docker --version 2>/dev/null) == *[Pp]odman* ]]; then
        die "Hinter dem Befehl docker steckt hier Podman, das geht noch nicht. Bitte das Paket podman-docker entfernen und noch einmal starten." "The docker command is Podman here, which does not work yet. Please remove the package podman-docker and run this again."
    elif [[ $(readlink -f "$(command -v docker)") == *snap* ]]; then
        die "Docker ist hier als Snap installiert, das kommt nicht an die Serverdateien. Bitte Docker als Paket installieren." "Docker is installed as a snap here, which cannot reach the server files. Please install Docker as a package."
    fi
    if [ ${#need[@]} -gt 0 ]; then
        [ -n "$PM" ] || die "Kein bekannter Paketmanager gefunden. Bitte von Hand installieren und noch einmal starten: ${need[*]}" "No known package manager found. Please install by hand and run this again: ${need[*]}"
        if [ -e /run/ostree-booted ]; then die "Auf diesem System lassen sich Pakete nicht im Betrieb installieren. Bitte von Hand hinzufügen, neu starten und noch einmal versuchen: ${need[*]}" "Packages cannot be installed on this running system. Please add them by hand, reboot and try again: ${need[*]}"; fi
        if ! pkg_refresh >"$log" 2>&1; then tail -n 15 "$log" >&2; die "Die Paketlisten ließen sich nicht laden, siehe oben." "The package lists could not be loaded, see above."; fi
        if [ "${need[-1]}" = docker ]; then
            unset 'need[-1]'
            docker_packages || die "Docker ist in den Paketquellen nicht zu finden. Bitte von Hand installieren und noch einmal starten: https://docs.docker.com/engine/install/" "Docker was not found in the package sources. Please install it by hand and run this again: https://docs.docker.com/engine/install/"
            need+=("${DOCKER[@]}")
        fi
        step "Pakete werden installiert: ${need[*]}" "Installing packages: ${need[*]}"
        if ! pkg_install "${need[@]}" >"$log" 2>&1; then
            tail -n 15 "$log" >&2
            [ "$PM" != pacman ] || die "Die Pakete ließen sich nicht installieren, siehe oben. Meist hilft es, erst das System zu aktualisieren: pacman -Syu, dann neu starten." "The packages could not be installed, see above. Updating the system first usually helps: pacman -Syu, then reboot."
            die "Die Pakete ließen sich nicht installieren, siehe oben." "The packages could not be installed, see above."
        fi
    fi
    systemctl enable --now docker >/dev/null 2>&1 || true
    docker info >/dev/null 2>&1 || die "Docker läuft nicht. Näheres: journalctl -u docker" "Docker is not running. Details: journalctl -u docker"
    # Vor Version 23 steckt der neue Baukasten schon in Docker, ist aber noch nicht eingeschaltet
    if ! docker buildx version >/dev/null 2>&1 && [ "$(docker version --format '{{.Server.Version}}' | cut -d. -f1)" -lt 23 ]; then export DOCKER_BUILDKIT=1; fi
}

# Der Datenordner gehört dem Panel, und ihm wird hier nicht vertraut: Root folgte sonst Verweisen, die es dort anlegt.
# Alles darin entsteht deshalb mit den Rechten des Panels. Ein Verweis auf einen eigenen Ordner geht weiterhin
as_panel() { runuser -u "$NAME" -- "$@"; }
# Kennung des Panels, so heißt auch sein Netz in Docker. Leer, wenn sie fehlt oder nicht danach aussieht
instance() { as_panel timeout 5 head -c 100 "$DATA/instance" 2>/dev/null | grep -xE '[a-z0-9][a-z0-9-]*' || true; }
data_dirs() {
    as_panel install -d -m 700 "$DATA/servers" "$DATA/accounts" "$DATA/https" || die "Ein Ordner in $DATA gehört nicht dem Benutzer $NAME, siehe oben." "A folder in $DATA does not belong to the user $NAME, see above."
}

# Container dürfen mit SELinux nur an Dateien mit diesem Etikett. Neue Dateien erben es vom Ordner
label_files() {
    local d
    selinux || return 0
    for d in servers accounts; do
        semanage fcontext -a -t container_file_t "$DATA/$d(/.*)?" 2>/dev/null || semanage fcontext -m -t container_file_t "$DATA/$d(/.*)?" 2>/dev/null || true
        # Alles neu zu beschriften dauert bei großen Servern, nötig ist es nur einmal
        [[ $(stat -c %C "$DATA/$d") == *:container_file_t:* ]] || chcon -R -t container_file_t "$DATA/$d" || t "Achtung: SELinux-Etikett für $DATA/$d ließ sich nicht setzen." "Warning: the SELinux label for $DATA/$d could not be set."
    done
}

# Legt das entpackte Paket nach $TMP/new
fetch_package() {
    if [ -n "$FILE" ]; then cp -- "$FILE" "$TMP/$PACKAGE"
    else
        step "Panel wird heruntergeladen" "Downloading the panel"
        local f url=https://github.com/$REPO/releases/latest/download
        for f in "$PACKAGE" "$PACKAGE.sha256"; do
            curl -fsSL --proto '=https' --retry 3 -o "$TMP/$f" "$url/$f" || die "Herunterladen fehlgeschlagen: $url/$f" "Download failed: $url/$f"
        done
        (cd "$TMP" && sha256sum --quiet -c "$PACKAGE.sha256") || die "Die Prüfsumme stimmt nicht, es wurde nichts verändert." "The checksum does not match, nothing was changed."
    fi
    mkdir "$TMP/new"
    if ! { tar -xzf "$TMP/$PACKAGE" -C "$TMP/new" --no-same-owner --strip-components=1 && [ -x "$TMP/new/$NAME" ] && [ -f "$TMP/new/VERSION" ]; }; then
        die "Das ist kein Paket von $TITLE." "This is not a $TITLE package."
    fi
}

# Baut ein Image neu. Schlägt das bei einem Update fehl, bleibt das alte
build_image() {
    local tag=$1 log=$TMP/${1//[\/:]/-}.log; shift
    if docker build --pull --no-cache --label "$IMAGES.image=1" -t "$tag" "$@" >"$log" 2>&1; then echo "    $tag"; return 0; fi
    tail -n 15 "$log" >&2
    docker image inspect "$tag" >/dev/null 2>&1 || return 1
    t "Achtung: $tag ließ sich nicht erneuern, das bisherige bleibt in Benutzung." "Warning: $tag could not be renewed, the existing one stays in use."
}

build_images() {
    step "Images für die Spielserver werden gebaut, das dauert ein paar Minuten" "Building the images for the game servers, this takes a few minutes"
    local v pid cached
    cached=$(build_cache)
    build_image "$IMAGES/steam:latest" "$TMP/new/images/steam" & pid=$!
    for v in 17 21 25; do
        build_image "$IMAGES/java:$v" --build-arg "JAVA=$v" "$TMP/new/images/java" || { wait "$pid" || true; image_failed; }
    done
    build_image "$IMAGES/native:latest" "$TMP/new/images/native" || { wait "$pid" || true; image_failed; }
    wait "$pid" || image_failed
    # Nur eigene, abgelöste Images, die kein Container mehr benutzt
    docker image prune -f --filter "label=$IMAGES.image=1" >/dev/null || true
    # Mehrere GB, die niemand mehr braucht. War vorher schon etwas da, gehört es anderen: dann bleibt alles
    [ "$cached" != 0 ] || docker builder prune -af >/dev/null 2>&1 || true
}
build_cache() { docker system df --format '{{.Type}}:{{.TotalCount}}' | sed -n 's/^Build Cache://p'; }
image_failed() { die "Ein Image ließ sich nicht bauen, siehe oben. Danach denselben Befehl noch einmal ausführen." "An image could not be built, see above. Then run the same command again."; }

# Im Heimnetz für alle Geräte erreichbar, mit öffentlicher Adresse nur auf dem Rechner selbst: Das Panel spricht kein HTTPS
choose_listen() {
    [ -z "$LISTEN" ] || return 0
    case "$(own_ip)" in
        10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) LISTEN=0.0.0.0:8080 ;;
        *) LISTEN=127.0.0.1:8080 ;;
    esac
}
own_ip() { ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' || true; }

write_unit() {
    cat >"$UNIT" <<EOF
# Wird bei jedem Update überschrieben. Eigenes gehört nach: systemctl edit $NAME
[Unit]
Description=$TITLE
Wants=network-online.target docker.service
# Startet Docker neu, enden alle Server. Das Panel startet dann mit und holt sie zurück
PartOf=docker.service
After=network-online.target docker.service

[Service]
User=$NAME
Group=$NAME
SupplementaryGroups=docker
Environment=NO_COLOR=1
Environment=${VARS}_HTTPS=$HTTPS_STATUS
Environment=${VARS}_NETGUARD=/run/$GUARD/status
EnvironmentFile=$CONF
EnvironmentFile=-$FIRST
WorkingDirectory=$DATA
ExecStart=$APP/$NAME
Restart=always
RestartSec=5
UMask=0077
# Üblich sind 1024, die wären mit offenen Verbindungen schnell belegt
LimitNOFILE=65536
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths=$DATA
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictNamespaces=yes
RestrictRealtime=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK

[Install]
WantedBy=multi-user.target
EOF
    # Richtet HTTPS ein, sobald das Panel einen Namen hinterlegt. Das Panel selbst hat keine Root-Rechte
    cat >"/etc/systemd/system/$NAME-https.path" <<EOF
[Unit]
Description=$TITLE: HTTPS

[Path]
PathChanged=$WISH

[Install]
WantedBy=multi-user.target
EOF
    cat >"/etc/systemd/system/$NAME-https.service" <<EOF
[Unit]
Description=$TITLE: HTTPS

[Service]
Type=oneshot
ExecStart=$APP/https.sh
RuntimeDirectory=$NAME-https
RuntimeDirectoryPreserve=yes
TimeoutStartSec=20min
EOF
    systemctl daemon-reload
    systemctl enable --quiet --now "$NAME-https.path"
}

# Sperrt den Containern des Panels den Weg zu diesem Rechner und ins Heimnetz, siehe netguard.sh. Geht das hier nicht,
# läuft das Panel trotzdem
setup_guard() {
    if ! command -v nft >/dev/null && [ -n "$PM" ]; then { pkg_refresh && pkg_install nftables; } >"$TMP/nftables.log" 2>&1 || tail -n 5 "$TMP/nftables.log" >&2; fi
    # Nur root darf sie ändern können, sonst gilt sie nicht
    [ -e "$GUARD_LIST" ] || (umask 022; cat >"$GUARD_LIST") <<EOF || true
# Game servers and their mods can reach the internet, but neither this machine nor your home network.
# If a plugin needs a device there, for example a database, allow it here: one address with port per line.
# Changes take effect within a minute, invalid lines are ignored. The panel shows the result: Settings, Network protection.
#
# Spielserver und ihre Mods erreichen das Internet, aber weder diesen Rechner noch dein Heimnetz.
# Braucht ein Plugin dort ein Gerät, zum Beispiel eine Datenbank, gib es hier frei: je Zeile eine Adresse mit Port.
# Änderungen gelten nach höchstens einer Minute, ungültige Zeilen zählen nicht. Den Stand zeigt das Panel: Einstellungen, Netzschutz.
#
# 192.168.1.10:3306
# 192.168.1.10:9987/udp
EOF
    cat >"/etc/systemd/system/$GUARD.service" <<EOF || true
# Wird bei jedem Update überschrieben
[Unit]
Description=$TITLE: network protection
Wants=network-online.target
After=network-online.target nftables.service
# Die Regeln stehen, bevor der erste Container startet
Before=docker.service $NAME.service

[Service]
ExecStartPre=$APP/netguard.sh
ExecStart=$APP/netguard.sh --watch
Restart=always
RestartSec=5
RuntimeDirectory=$GUARD
RuntimeDirectoryPreserve=yes
StateDirectory=$GUARD
CapabilityBoundingSet=CAP_NET_ADMIN
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    systemctl enable --quiet "$GUARD" || true
    # Kein alter Stand, falls der Dienst hier nicht startet
    rm -f "/run/$GUARD/status"
    systemctl restart "$GUARD" || true
    # Netze aus älteren Versionen haben keinen festen Namen. Hängt gerade kein Server daran, legt das Panel sie neu an,
    # sonst merkt sich netguard.sh den alten
    local id
    id=$(instance)
    if [ -n "$id" ] && [[ $(docker network inspect -f '{{index .Options "com.docker.network.bridge.name"}}' "$id" 2>/dev/null) != iforge-* ]]; then docker network rm "$id" >/dev/null 2>&1 || true; fi
}
# Aufruf mit dem Ordner, in dem netguard.sh liegt
guard_off() {
    systemctl disable --now --quiet "$GUARD" 2>/dev/null || true
    bash "$1/netguard.sh" --off || true
    rm -f "/etc/systemd/system/$GUARD.service"; systemctl daemon-reload
}

# Denselben Weg nimmt das Panel unter „Einstellungen“, „Zugriff von außen“
setup_https() {
    [ -z "$DOMAIN" ] || printf '%s\n' "$DOMAIN" | as_panel tee "$WISH" >/dev/null
    HTTPS=''
    [ -n "$(head -n 1 "$WISH" 2>/dev/null)" ] || return 0
    step "HTTPS wird eingerichtet" "Setting up HTTPS"
    systemctl stop "$NAME-https.service" 2>/dev/null || true
    rm -f "$HTTPS_STATUS"
    systemctl start --no-block "$NAME-https.service"
    local i=0
    while [ $((i += 1)) -le 240 ]; do
        HTTPS=$(head -n 1 "$HTTPS_STATUS" 2>/dev/null || true)
        case "$HTTPS" in '' | busy) ;; wait) [ "$i" -lt 45 ] || break ;; *) break ;; esac
        sleep 1
    done
}

# Der Befehl `instanceforge` ist ein Verweis auf befehl.sh. Erst nach dem Start der neuen Version anlegen: Frühere kennen ihn
# nicht und starteten stattdessen ein zweites Panel. Fremdes unter diesem Namen bleibt, wie es ist
COMMAND=/usr/local/bin/$NAME
command_path() {
    # Auf Rocky, Alma, RHEL und openSUSE sucht sudo nicht in /usr/local/bin
    local path
    path=$(sudo -n printenv PATH 2>/dev/null) || path=''
    if [ -n "$path" ] && [[ :$path: != *:/usr/local/bin:* ]]; then COMMAND=/usr/bin/$NAME; fi
}
install_command() {
    command_path
    if [ "$(readlink "$COMMAND" || true)" = "$APP/befehl.sh" ]; then return 0; fi
    if [ -e "$COMMAND" ] || [ -L "$COMMAND" ] || ! { mkdir -p "${COMMAND%/*}" && ln -s "$APP/befehl.sh" "$COMMAND"; }; then
        t "Achtung: $COMMAND ließ sich nicht anlegen oder gehört zu etwas anderem. Passwort zurücksetzen geht mit: sudo $APP/befehl.sh reset-password" "Warning: $COMMAND could not be created or belongs to something else. To reset a password use: sudo $APP/befehl.sh reset-password"
    fi
}
remove_command() {
    local f
    for f in "/usr/local/bin/$NAME" "/usr/bin/$NAME"; do if [ "$(readlink "$f" || true)" = "$APP/befehl.sh" ]; then rm -f "$f"; fi; done
}

# Adresse, unter der das Panel auf diesem Rechner antwortet
local_address() { sed -n "s/^${VARS}_LISTEN=//p" "$CONF" | sed 's/^0\.0\.0\.0:/127.0.0.1:/'; }

# Wartet, bis die Oberfläche antwortet und der Dienst dabei am Leben bleibt
healthy() {
    local url
    url=http://$(local_address)/
    for _ in $(seq 60); do
        if systemctl is-active --quiet "$NAME" && curl -fsS -m 3 -o /dev/null "$url" 2>/dev/null; then return 0; fi
        [ "$(systemctl show -p NRestarts --value "$NAME")" -lt 3 ] || return 1
        sleep 1
    done
    return 1
}

first_install() {
    choose_listen
    local port=${LISTEN##*:} password
    if [ -n "$(ss -Hltn "sport = :$port")" ]; then
        die "Port $port ist schon belegt. Einen anderen wählen, zum Beispiel: --listen ${LISTEN%:*}:8090" "Port $port is already in use. Choose another one, for example: --listen ${LISTEN%:*}:8090"
    fi
    [ "$(df --output=avail -k /var/lib | tail -n 1)" -gt 6000000 ] || die "Unter /var/lib sind weniger als 6 GB frei, das reicht nicht." "Less than 6 GB are free under /var/lib, that is not enough."
    build_images
    step "Panel wird eingerichtet" "Setting up the panel"
    getent passwd "$NAME" >/dev/null || useradd --system --user-group --home-dir "$DATA" --no-create-home --shell "$(command -v nologin || echo /bin/false)" "$NAME"
    install -d -o "$NAME" -g "$NAME" -m 700 "$DATA"
    data_dirs
    label_files
    # Nur bei leerem Datenordner legt das Panel einen Admin an
    if [ ! -e "$DATA/panel.db" ]; then
        password=$(head -c 300 /dev/urandom | base64 -w0 | tr -d '/+=IlO0' | cut -c1-16)
        (umask 077; echo "${VARS}_ADMIN_PASSWORD=$password" >"$FIRST")
    fi
    rm -rf "$APP"; cp -R "$TMP/new" "$APP"; chmod -R u=rwX,go=rX "$APP"
    printf '%s_DATA=%s\n%s_LISTEN=%s\n' "$VARS" "$DATA" "$VARS" "$LISTEN" >"$CONF"
    write_unit
    setup_guard
    systemctl enable --quiet "$NAME"
    systemctl restart "$NAME"
    if ! healthy; then
        journalctl -u "$NAME" -n 15 --no-pager -o cat >&2
        # Zurück auf Anfang, damit der nächste Versuch wieder als erste Installation zählt
        systemctl disable --now --quiet "$NAME" || true
        systemctl disable --now --quiet "$NAME-https.path" || true
        guard_off "$APP"
        rm -rf "$APP" "$CONF" "$UNIT" "/etc/systemd/system/$NAME-https."{path,service} "$FIRST"; systemctl daemon-reload
        [ -z "${password:-}" ] || rm -f "$DATA"/panel.db*
        die "Das Panel startet nicht, siehe oben." "The panel does not start, see above."
    fi
    # Neu starten, damit das Passwort auch nicht in der Umgebung des Programms stehen bleibt
    if [ -n "${password:-}" ]; then rm -f "$FIRST"; systemctl restart "$NAME"; healthy; fi
    install_command
    if [ -n "${password:-}" ]; then finish "$password"; else finish "" kept; fi
}

update() {
    [ -z "$LISTEN" ] || die "Die Adresse steht in $CONF. Dort ändern, dann: systemctl restart $NAME" "The address is set in $CONF. Change it there, then: systemctl restart $NAME"
    local before after save=$DATA/before-update
    before=$(cat "$APP/VERSION"); after=$(cat "$TMP/new/VERSION")
    data_dirs
    build_images
    step "Update von $before auf $after, laufende Server bleiben an" "Updating from $before to $after, running servers stay up"
    rm -rf "$APP.new"; cp -R "$TMP/new" "$APP.new"; chmod -R u=rwX,go=rX "$APP.new"
    systemctl stop "$NAME"
    rm -rf "$save" "$APP.old"
    if ! { as_panel mkdir -m 700 "$save" && as_panel cp -p "$DATA"/panel.db* "$save"/ && cp -p "$UNIT" "$APP/unit.bak"; }; then
        systemctl start "$NAME"
        die "Die Datenbank ließ sich nicht sichern, das Update ist abgebrochen." "The database could not be backed up, the update was cancelled."
    fi
    mv "$APP" "$APP.old"; mv "$APP.new" "$APP"
    label_files
    write_unit
    setup_guard
    systemctl reset-failed "$NAME" 2>/dev/null || true
    systemctl start "$NAME" || true
    if ! healthy; then
        journalctl -u "$NAME" -n 15 --no-pager -o cat >&2
        systemctl stop "$NAME" || true
        rm -rf "$APP"; mv "$APP.old" "$APP"; mv "$APP/unit.bak" "$UNIT"
        rm -f "$DATA"/panel.db*; as_panel cp -p "$save"/panel.db* "$DATA"/
        # Versionen vor dem Netzschutz kennen ihn nicht
        if [ -x "$APP/netguard.sh" ]; then systemctl restart "$GUARD" || true; else guard_off "$TMP/new"; fi
        systemctl daemon-reload; systemctl reset-failed "$NAME" 2>/dev/null || true; systemctl start "$NAME"
        die "Die neue Version startet nicht. Es läuft wieder $before, deine Daten sind unverändert." "The new version does not start. $before is running again, your data is unchanged."
    fi
    rm -rf "$APP.old"
    install_command
    finish ""
}

finish() {
    setup_https
    local addr port ip domain=''
    case "$HTTPS" in ready | wait) domain=$(sed -n 2p "$HTTPS_STATUS") ;; esac
    addr=$(sed -n "s/^${VARS}_LISTEN=//p" "$CONF"); port=${addr##*:}; ip=$(own_ip)
    step "Fertig, $TITLE $(cat "$APP/VERSION") läuft." "Done, $TITLE $(cat "$APP/VERSION") is running."
    echo
    [ -z "$domain" ] || t "  Von außen: https://$domain" "  Outside:   https://$domain"
    case "$addr" in
        0.0.0.0:*) t "  Adresse:   http://${ip:-$(uname -n)}:$port" "  Address:   http://${ip:-$(uname -n)}:$port" ;;
        127.*) [ -n "$domain" ] || {
            t "  Adresse:   http://127.0.0.1:$port (nur auf diesem Rechner)" "  Address:   http://127.0.0.1:$port (on this machine only)"
            t "  Von deinem PC aus: ssh -L $port:127.0.0.1:$port BENUTZER@${ip:-SERVER}  und dann diese Adresse öffnen" "  From your PC: ssh -L $port:127.0.0.1:$port USER@${ip:-SERVER}  then open this address"; } ;;
        *) t "  Adresse:   http://$addr" "  Address:   http://$addr" ;;
    esac
    if [ -n "$1" ]; then
        t "  Name:      admin" "  Name:      admin"
        t "  Passwort:  $1" "  Password:  $1"
        echo
        t "Das Passwort wird nur jetzt angezeigt." "The password is shown only now."
        t "Vergessen? Auf diesem Rechner: sudo $NAME reset-password" "Forgotten? On this machine: sudo $NAME reset-password"
    fi
    [ -z "${2:-}" ] || t "Die bisherigen Konten, Server und Welten sind wieder da." "Your existing accounts, servers and worlds are back."
    [[ $addr == 127.* ]] || t "Gib den Port $port nicht am Router frei, er ist unverschlüsselt und nur fürs Heimnetz." "Do not forward port $port on your router, it is unencrypted and only meant for your home network."
    case "$HTTPS" in
        ready) ;;
        '') t "Zugriff von außen richtest du im Panel ein: Einstellungen, Zugriff von außen." "You can set up access from outside in the panel: Settings, Access from outside." ;;
        wait)
            echo
            t "Das Zertifikat für $domain fehlt noch. Dafür muss
  - $domain auf deine öffentliche Adresse zeigen (ohne feste Adresse: DynDNS)
  - der Router die Ports 80 und 443 (TCP) an diesen Rechner weitergeben, hier: ${ip:-?}
Es wird von selbst weiter versucht. Den Stand zeigt das Panel: Einstellungen, Zugriff von außen." "The certificate for $domain is still missing. For that,
  - $domain must point to your public address (without a fixed address: dynamic DNS)
  - the router must forward ports 80 and 443 (TCP) to this machine, here: ${ip:-?}
It keeps trying by itself. The panel shows the current state: Settings, Access from outside." ;;
        port-*) t "HTTPS ging nicht: Port ${HTTPS#port-} ist schon belegt. Mit einem eigenen Reverse-Proxy: siehe README." "HTTPS failed: port ${HTTPS#port-} is already in use. With your own reverse proxy: see the README." ;;
        *) t "HTTPS ließ sich nicht einrichten. Näheres: journalctl -u $NAME-https" "HTTPS could not be set up. Details: journalctl -u $NAME-https" ;;
    esac
    if [ "$(head -n 1 "/run/$GUARD/status" 2>/dev/null)" = on ]; then
        t "Spielserver und Mods erreichen das Internet, aber weder diesen Rechner noch dein Heimnetz. Ausnahmen: $GUARD_LIST" "Game servers and mods can reach the internet, but neither this machine nor your home network. Exceptions: $GUARD_LIST"
    else
        t "Achtung: Der Netzschutz ließ sich nicht einrichten. Spielserver und ihre Mods erreichen diesen Rechner und dein Heimnetz. Das Panel läuft trotzdem. Näheres: journalctl -u $GUARD" "Warning: the network protection could not be set up. Game servers and their mods can reach this machine and your home network. The panel works anyway. Details: journalctl -u $GUARD"
    fi
    if [[ $addr != 127.* ]] && command -v ufw >/dev/null && [[ $(LC_ALL=C ufw status 2>/dev/null) == "Status: active"* ]]; then
        t "Die Firewall ist an. Für andere Geräte: ufw allow $port/tcp" "The firewall is on. For other devices: ufw allow $port/tcp"
    elif [[ $addr != 127.* ]] && command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
        t "Die Firewall ist an. Für andere Geräte: firewall-cmd --permanent --add-port=$port/tcp && firewall-cmd --reload" "The firewall is on. For other devices: firewall-cmd --permanent --add-port=$port/tcp && firewall-cmd --reload"
    fi
}

remove() {
    [ -f "$UNIT" ] || die "$TITLE ist nicht installiert." "$TITLE is not installed."
    local id
    id=$(instance)
    if [ -n "$id" ] && [ -n "$(docker ps -q --filter "label=instanceforge.instance=$id")" ]; then
        die "Es laufen noch Server. Bitte erst im Panel stoppen." "Servers are still running. Please stop them in the panel first."
    fi
    systemctl disable --now --quiet "$NAME" "$NAME-https.path"
    systemctl stop "$NAME-https.service" 2>/dev/null || true
    "$APP/https.sh" --off
    remove_command
    if [ -x "$APP/netguard.sh" ]; then guard_off "$APP"; fi
    rm -f "$GUARD_LIST"
    # Kein Server läuft mehr, das Netz braucht niemand. Das Panel legt es bei Bedarf neu an
    [ -z "$id" ] || docker network rm "$id" >/dev/null 2>&1 || true
    rm -rf "$APP" "$UNIT" "/etc/systemd/system/$NAME-https."{path,service} "$CONF"; systemctl daemon-reload
    if selinux; then local d; for d in servers accounts; do semanage fcontext -d "$DATA/$d(/.*)?" 2>/dev/null || true; done; fi
    t "$TITLE ist entfernt. Server, Welten und Backups liegen weiter in $DATA, Docker bleibt installiert." "$TITLE is removed. Servers, worlds and backups are still in $DATA, Docker stays installed."
}

main() {
    FILE='' LISTEN='' DOMAIN='' REMOVE=''
    while [ $# -gt 0 ]; do
        case "$1" in
            --file | --listen | --domain)
                [ $# -ge 2 ] || { usage >&2; exit 2; }
                case "$1" in --file) FILE=$2 ;; --listen) LISTEN=$2 ;; *) DOMAIN=${2,,} ;; esac
                shift ;;
            --remove) REMOVE=1 ;;
            -h | --help) usage; exit 0 ;;
            *) usage >&2; exit 2 ;;
        esac
        shift
    done
    [[ -z $LISTEN || $LISTEN =~ ^[0-9.]+:[0-9]+$ ]] || die "Ungültige Adresse, zum Beispiel: 0.0.0.0:8080" "Invalid address, for example: 0.0.0.0:8080"
    [[ -z $DOMAIN || $DOMAIN =~ ^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z][a-z0-9-]*[a-z0-9]$ ]] || die "Ungültiger Name, zum Beispiel: panel.example.org" "Invalid name, for example: panel.example.org"
    [ -z "$FILE" ] || [ -f "$FILE" ] || die "Datei nicht gefunden: $FILE" "File not found: $FILE"
    check_system
    # Nie zwei auf einmal
    exec 9>"/run/$NAME-install.lock"
    flock -n 9 || die "Der Installer läuft schon." "The installer is already running."
    if [ -n "$REMOVE" ]; then remove; exit 0; fi
    TMP=$(mktemp -d)
    trap 'rm -rf "$TMP" "$FIRST"' EXIT
    check_32bit
    install_docker
    fetch_package
    if [ -f "$UNIT" ] && [ -f "$CONF" ] && [ -f "$APP/VERSION" ]; then update; else first_install; fi
}

# Erst hier geht es los, damit ein abgebrochener Download nichts halb ausführt
main "$@"
