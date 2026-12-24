#!/bin/bash
# Runs the bundled Limora on the host, with the display this launch was given.
set -eu

app=$(sed -n 's/^app-path=//p' /.flatpak-info)
options=(--host)
for name in DISPLAY WAYLAND_DISPLAY XAUTHORITY XDG_ACTIVATION_TOKEN DESKTOP_STARTUP_ID; do
    [[ -z ${!name-} ]] || options+=("--env=$name=${!name}")
done
exec flatpak-spawn "${options[@]}" "$app/lib/limora/launch" "$@"
