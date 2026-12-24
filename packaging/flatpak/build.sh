#!/usr/bin/env bash
# Builds the Flatpak from dist/bin into an OSTree repo.
#   packaging/flatpak/build.sh REPO [flatpak-builder options, such as --gpg-sign]
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
repo=$(realpath -m -- "$1")
shift
id=io.github.CoderDayton.limora
work=$root/target/flatpak
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)
date=$(git -C "$root" log -1 --format=%cs)

mkdir -p "$work" "$root/dist/flatpak"
sed "s/@VERSION@/$version/; s/@DATE@/$date/" "$root/packaging/flatpak/$id.metainfo.xml" \
    >"$root/dist/flatpak/$id.metainfo.xml"

flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
# Flathub's mirrors drop connections now and then.
for try in 1 2 3; do
    flatpak install --user --noninteractive --or-update flathub \
        org.freedesktop.Platform//26.08 org.freedesktop.Sdk//26.08 && break
    [[ $try != 3 ]] || exit 1
    sleep 10
done

flatpak-builder --user --force-clean --disable-rofiles-fuse \
    --state-dir="$work/state" --default-branch=stable --repo="$repo" "$@" \
    "$work/build" "$root/packaging/flatpak/$id.yaml"
