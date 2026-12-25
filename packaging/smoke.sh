#!/bin/sh
# Installs one package from dist in a clean container and runs a session.
#   packaging/smoke.sh IMAGE FILE     such as debian:13 limora_1.0.0-1_amd64.deb,
#                                     or install.sh, which needs dist/SHA256SUMS
#   packaging/smoke.sh --inside FILE  the same on this machine, for a Mac's files
set -eu

root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)

if [ "${1-}" != --inside ]; then
    exec docker run --rm --init -v "$root:/src:ro" "$1" sh /src/packaging/smoke.sh --inside "$2"
fi

file=$root/dist/$2
quiet() { "$@" >/tmp/log 2>&1 || { cat /tmp/log; exit 1; }; }
case $2 in
*.deb)
    quiet apt-get update
    quiet apt-get install -y "$file"
    ;;
*.rpm)
    if command -v dnf >/dev/null; then
        quiet dnf install -y "$file"
    else
        quiet zypper --non-interactive --no-gpg-checks install --allow-unsigned-rpm "$file"
    fi
    ;;
*.pkg.tar.zst)
    quiet pacman -Sy
    quiet pacman -U --noconfirm "$file"
    ;;
*.tar.gz)
    mkdir /tmp/app
    tar -xzf "$file" -C /tmp/app --strip-components=1
    PATH=/tmp/app/bin:$PATH
    ;;
*.dmg)
    quiet hdiutil attach -nobrowse -mountpoint /tmp/dmg "$file"
    mkdir /tmp/dragged
    cp -R /tmp/dmg/Limora.app /tmp/dragged/
    quiet hdiutil detach /tmp/dmg
    PATH=/tmp/dragged/Limora.app/Contents/MacOS:$PATH
    ;;
install.sh)
    platform=arm64-macos
    if [ "$(uname -s)" = Linux ]; then
        platform=x86_64-linux
        quiet apt-get update
        quiet apt-get install -y ca-certificates curl libxkbcommon-x11-0
    fi
    version=$(basename "$root"/dist/limora-core-*-$platform.tar.gz "-$platform.tar.gz")
    LIMORA_DOWNLOADS=$root/dist sh "$root/install.sh" --version "${version#limora-core-}"
    PATH=$HOME/.local/bin:$PATH
    ;;
*)
    echo "smoke.sh: do not know how to install $2" >&2
    exit 1
    ;;
esac

case $2 in
limora-core*) ;;
*) limora --version ;;
esac
lc --version

quiet lc restart
# shellcheck disable=SC2016 # the session's shell expands it
id=$(lc new /tmp -- sh -c 'echo limora-$((40 + 2)); sleep 60')
id=${id#*\"directory\":\"}
id=$(basename "${id%%\"*}")
tries=0
until lc read "$id" | grep -q limora-42; do
    tries=$((tries + 1))
    if [ "$tries" -gt 50 ]; then
        echo "smoke.sh: the session printed nothing" >&2
        lc ls >&2
        exit 1
    fi
    sleep 0.2
done
quiet lc end "$id"
quiet lc stop
echo "ok: $2"
