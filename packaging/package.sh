#!/usr/bin/env bash
# Packs dist/bin into dist: tarballs, deb, rpm, pacman packages and an
# AppImage. Runs in the packaging container after build.sh.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git -c safe.directory="$root" log -1 --format=%ct)}
export VERSION SOURCE_DATE_EPOCH

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
rm -f dist/*.tar.gz dist/*.deb dist/*.rpm dist/*.pkg.tar.zst dist/*.AppImage

pack() {
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
        -C "$work" -c "$1" | gzip -n9 >"dist/$1.tar.gz"
}

app=limora-$VERSION-x86_64-linux
install -Dm755 -t "$work/$app/bin" dist/bin/limora dist/bin/lc
install -Dm644 -t "$work/$app/share/applications" assets/limora.desktop
install -Dm644 -t "$work/$app/share/systemd/user" assets/limora-core.service
install -Dm644 -t "$work/$app/share/licenses/limora" LICENSE assets/licenses.txt
mkdir -p "$work/$app/share/icons"
cp -R assets/icons/hicolor "$work/$app/share/icons/"
chmod -R u=rwX,go=rX "$work/$app"
pack "$app"

core=limora-core-$VERSION-x86_64-linux
install -Dm755 dist/bin/lc-static "$work/$core/bin/lc"
install -Dm644 -t "$work/$core/share/systemd/user" assets/limora-core.service
install -Dm644 -t "$work/$core/share/licenses/limora-core" LICENSE assets/licenses.txt
pack "$core"

# Named here: nfpm spells a pre-release version differently in each format.
package() {
    nfpm package --config "packaging/nfpm/$1.yaml" --packager "$2" --target "dist/$3"
}
for name in limora limora-core; do
    package "$name" deb "${name}_$VERSION-1_amd64.deb"
    package "$name" rpm "$name-$VERSION-1.x86_64.rpm"
    package "$name" archlinux "$name-$VERSION-1-x86_64.pkg.tar.zst"
done

appdir=$work/AppDir
install -Dm755 -t "$appdir/usr/lib/limora" dist/bin/limora dist/bin/lc
install -Dm755 packaging/launch.sh "$appdir/usr/lib/limora/launch"
cat dist/bin/limora dist/bin/lc | sha256sum | cut -c1-16 >"$appdir/usr/lib/limora/build-id"
install -Dm644 -t "$appdir/usr/share/licenses/limora" LICENSE assets/licenses.txt
ln -s usr/lib/limora/launch "$appdir/AppRun"
sed 's/^Exec=.*/Exec=limora/' assets/limora.desktop >"$appdir/limora.desktop"
cp assets/icons/hicolor/256x256/apps/limora.png "$appdir/limora.png"
ln -s limora.png "$appdir/.DirIcon"
ARCH=x86_64 appimagetool --no-appstream \
    --runtime-file /opt/tools/appimage-runtime "$appdir" "dist/Limora-$VERSION-x86_64.AppImage"

ls -l dist
