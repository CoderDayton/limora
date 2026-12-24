#!/usr/bin/env bash
# Starts Limora from an AppImage or a Flatpak. Terminals outlive both the
# AppImage's mount and an updated Flatpak, so the programs run from a copy in
# the cache folder instead.
# `lc ...` runs the core's command line; no arguments opens the home folder.
set -eu

here=$(dirname -- "$(readlink -f -- "$0")")
build=$(cat "$here/build-id")
copies=${XDG_CACHE_HOME:-$HOME/.cache}/limora/app
bin=$copies/$build

if [ ! -x "$bin/limora" ]; then
    mkdir -p "$copies"
    new=$(mktemp -d "$copies/new.XXXXXX")
    trap 'rm -rf -- "$new"' EXIT
    cp "$here/lc" "$here/limora" "$new/"
    chmod 755 "$new" "$new/lc" "$new/limora"
    # Another start may have finished the same copy first.
    mv -T -- "$new" "$bin" 2>/dev/null || [ -x "$bin/limora" ]
    rm -rf -- "$new"
    trap - EXIT
fi

program=limora
if [ "${1-}" = lc ]; then
    shift
    program=lc
elif [ $# -eq 0 ]; then
    set -- "$HOME"
fi
# zsh would run every command under the name in ARGV0. The AppImage stays
# mounted while its handles, 3 and 1023, are open; one line, as this script
# is on that mount.
unset APPDIR APPIMAGE ARGV0 OWD
exec 3<&- 1023<&- && exec "$bin/$program" "$@"
