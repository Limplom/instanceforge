#!/usr/bin/env bash
# Baut das Programm und packt es mit den Images für install.sh nach target/paket. Braucht Docker
set -euo pipefail
cd "$(dirname "$0")"
name=instanceforge
version=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
out=target/paket
# In einem alten Debian gebaut, damit es auch mit der glibc älterer Systeme läuft. Die Grenze steht auch in install.sh
glibc=2.31
rust=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/$name-bau
mkdir -p "$cache" target/alt
docker run --rm -u "$(id -u):$(id -g)" -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/src/target/alt -v "$cache:/cargo" -v "$PWD:/src" -w /src \
    "docker.io/library/rust:$rust-bullseye" cargo build --release --locked
newest=$(objdump -T "target/alt/release/$name" | grep -o 'GLIBC_[0-9.]*' | cut -d_ -f2 | sort -Vu | tail -n 1)
[ "$(printf '%s\n' "$newest" "$glibc" | sort -V | tail -n 1)" = "$glibc" ] || { echo "Das Programm braucht glibc $newest, erlaubt ist $glibc" >&2; exit 1; }
rm -rf "$out"; mkdir -p "$out/$name"
install -m 755 "target/alt/release/$name" https.sh befehl.sh netguard.sh "$out/$name/"
cp -R images README.md README.de.md LICENSE THIRD-PARTY.md "$out/$name/"
echo "$version" >"$out/$name/VERSION"
cd "$out"
tar --owner=0 --group=0 --numeric-owner -czf "$name-linux-x86_64.tar.gz" "$name"
sha256sum "$name-linux-x86_64.tar.gz" >"$name-linux-x86_64.tar.gz.sha256"
ls -lh "$name-linux-x86_64.tar.gz"
