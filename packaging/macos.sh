#!/usr/bin/env bash
# Builds and packs Limora for Apple Silicon, on a Mac, into dist:
#   Limora-VERSION-arm64.dmg                  the app, to drag to Applications
#   limora-VERSION-arm64-macos.tar.gz         the app, for install.sh
#   limora-core-VERSION-arm64-macos.tar.gz    lc alone
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
target=${CARGO_TARGET_DIR:-$root/target/package}
export CARGO_TARGET_DIR=$target
export MACOSX_DEPLOYMENT_TARGET=14.0
# Keeps bsdtar from adding ._ files.
export COPYFILE_DISABLE=1

cargo build --locked --release --target aarch64-apple-darwin --workspace --bins
bin=$target/aarch64-apple-darwin/release

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir -p dist
rm -f dist/*.dmg dist/*-arm64-macos.tar.gz

pack() {
    tar --uid 0 --gid 0 -C "$work" -czf "dist/$1.tar.gz" "$1"
}

name=limora-$VERSION-arm64-macos
app=$work/$name/Limora.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$bin/limora" "$bin/lc" "$app/Contents/MacOS/"
install -m 644 assets/icons/limora.icns LICENSE assets/licenses.txt "$app/Contents/Resources/"
# The bundle version takes numbers only, so a pre-release drops its suffix.
sed -e "s/@VERSION@/$VERSION/" -e "s/@NUMBER@/${VERSION%%-*}/" packaging/Info.plist \
    >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
# An ad-hoc signature: Apple Silicon runs nothing unsigned.
codesign --force --sign - --identifier io.github.CoderDayton.limora.lc "$app/Contents/MacOS/lc"
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"
pack "$name"

mkdir "$work/dmg"
cp -R "$app" "$work/dmg/"
ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname Limora -srcfolder "$work/dmg" -fs HFS+ -format UDZO \
    "dist/Limora-$VERSION-arm64.dmg"

core=limora-core-$VERSION-arm64-macos
mkdir -p "$work/$core/bin" "$work/$core/share/licenses/limora-core"
install -m 755 "$app/Contents/MacOS/lc" "$work/$core/bin/lc"
install -m 644 LICENSE assets/licenses.txt "$work/$core/share/licenses/limora-core/"
pack "$core"

# Only what macOS itself has.
for binary in limora lc; do
    if otool -L "$bin/$binary" | tail -n +2 | grep -v -e '^[[:space:]]*/usr/lib/' -e '^[[:space:]]*/System/'; then
        echo "$binary needs a library macOS does not have" >&2
        exit 1
    fi
done

ls -l dist
