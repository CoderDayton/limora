#!/usr/bin/env bash
# Builds the signed Flatpak repo and the site around it, for GitHub Pages.
#   packaging/flatpak/publish.sh SITE
# Needs dist/bin, and the one signing key in $GNUPGHOME.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
site=$(realpath -m -- "$1")
url=${LIMORA_PAGES:-https://coderdayton.github.io/limora}
id=io.github.CoderDayton.limora
repo=$site/repo
export GNUPGHOME

[[ ! -e $site ]] || { echo "publish.sh: $site already exists" >&2; exit 1; }
key=$(gpg --batch --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')
[[ -n $key ]] || { echo "publish.sh: no signing key in $GNUPGHOME" >&2; exit 1; }
mkdir -p "$site"
gpg --batch --export "$key" >"$site/limora.gpg"

# Start from what is published, so updates download only what changed.
status=$(curl -sSL --retry 3 -o /dev/null -w '%{http_code}' "$url/repo/summary")
case $status in
200)
    ostree init --repo="$repo" --mode=archive-z2
    ostree remote add --repo="$repo" --set=gpg-verify-summary=true \
        --gpg-import="$site/limora.gpg" limora "$url/repo"
    ostree pull --repo="$repo" --mirror --depth=1 limora
    ostree remote delete --repo="$repo" limora
    ;;
404) echo "Nothing is published yet; starting a new repo" ;;
*)
    echo "publish.sh: $url/repo/summary answered $status" >&2
    exit 1
    ;;
esac

sign=(--gpg-sign="$key" --gpg-homedir="$GNUPGHOME")
"$root/packaging/flatpak/build.sh" "$repo" "${sign[@]}"
flatpak build-update-repo --title=Limora --default-branch=stable \
    --generate-static-deltas --prune --prune-depth=1 "${sign[@]}" "$repo"

# A client with nothing but the key has to accept the result.
check=$(mktemp -d)
trap 'rm -rf -- "$check"' EXIT
FLATPAK_USER_DIR=$check flatpak remote-add --user --gpg-import="$site/limora.gpg" limora "file://$repo"
FLATPAK_USER_DIR=$check flatpak remote-info --user limora "$id//stable"

encoded=$(base64 -w0 "$site/limora.gpg")
cat >"$site/limora.flatpakrepo" <<EOF
[Flatpak Repo]
Title=Limora
Url=$url/repo/
Homepage=https://github.com/CoderDayton/limora
Comment=Terminal workspace for coding agents
Icon=$url/limora.png
DefaultBranch=stable
GPGKey=$encoded
EOF
cat >"$site/limora.flatpakref" <<EOF
[Flatpak Ref]
Title=Limora
Name=$id
Branch=stable
Url=$url/repo/
SuggestRemoteName=limora
Homepage=https://github.com/CoderDayton/limora
Icon=$url/limora.png
RuntimeRepo=https://flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
GPGKey=$encoded
EOF
cp "$root/assets/icons/hicolor/256x256/apps/limora.png" "$site/limora.png"
cp "$root/packaging/flatpak/site/index.html" "$site/index.html"
touch "$site/.nojekyll"
du -sh "$site"
