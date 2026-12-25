#!/bin/sh
# Installs Limora for the current user, without root.
#
#   curl -fsSL https://raw.githubusercontent.com/CoderDayton/limora/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/CoderDayton/limora/main/install.sh | sh -s -- --core
set -eu

repo=CoderDayton/limora
app=$HOME/Applications/Limora.app

usage() {
    cat <<'EOF'
Usage: install.sh [--core] [--version VERSION] [--prefix DIR] [--uninstall]

  --core              only the lc command, for servers
  --version VERSION   a release such as 1.2.3 (default: the latest)
  --prefix DIR        install under DIR (default: ~/.local)
  --uninstall         remove the installed files; sessions and settings stay

On a Mac the app goes in ~/Applications, and DIR gets links to it.
EOF
}

fail() {
    echo "install.sh: $*" >&2
    exit 1
}

fetch() {
    curl -fsSL --proto '=https' --tlsv1.2 --retry 3 "$@"
}

main() {
    name=limora
    version=
    prefix=$HOME/.local
    remove=
    while [ $# -gt 0 ]; do
        case $1 in
        --core) name=limora-core ;;
        --version)
            [ $# -gt 1 ] || fail "--version needs a value"
            version=${2#v}
            shift
            ;;
        --prefix)
            [ $# -gt 1 ] || fail "--prefix needs a value"
            prefix=$2
            shift
            ;;
        --uninstall) remove=1 ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            usage >&2
            fail "unknown option: $1"
            ;;
        esac
        shift
    done
    case $prefix in
    /*) ;;
    *) fail "--prefix must be an absolute path" ;;
    esac

    if [ -n "$remove" ]; then
        uninstall
        exit 0
    fi

    case $(uname -s) in
    Linux)
        [ "$(uname -m)" = x86_64 ] || fail "Limora only has Linux builds for x86_64, not $(uname -m)"
        platform=x86_64-linux
        sha256=sha256sum
        ;;
    Darwin)
        [ "$(uname -m)" = arm64 ] || fail "Limora only has Mac builds for Apple Silicon"
        macos=$(sw_vers -productVersion)
        [ "${macos%%.*}" -ge 14 ] || fail "Limora needs macOS 14 or newer, not $macos"
        platform=arm64-macos
        sha256=shasum
        ;;
    *) fail "Limora only has builds for Linux and macOS" ;;
    esac
    for tool in curl tar "$sha256"; do
        command -v "$tool" >/dev/null || fail "$tool is needed"
    done
    [ "$sha256" = sha256sum ] || sha256="shasum -a 256"

    if [ -z "$version" ]; then
        latest=$(fetch -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest") ||
            fail "no release found at https://github.com/$repo/releases"
        case $latest in
        */tag/v*) version=${latest##*/tag/v} ;;
        *) fail "no release found at https://github.com/$repo/releases" ;;
        esac
    fi
    case $version in
    [0-9]*) ;;
    *) fail "not a version: $version" ;;
    esac
    case $version in
    *[!0-9A-Za-z.-]*) fail "not a version: $version" ;;
    esac

    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    folder=$name-$version-$platform
    base=${LIMORA_DOWNLOADS:-https://github.com/$repo/releases/download/v$version}
    echo "Downloading $folder"
    download "$folder.tar.gz"
    download SHA256SUMS
    line=$(grep -F "  $folder.tar.gz" "$work/SHA256SUMS") || fail "SHA256SUMS does not list $folder.tar.gz"
    # shellcheck disable=SC2086 # the command and its options
    (cd "$work" && printf '%s\n' "$line" | $sha256 -c - >/dev/null) || fail "the download does not match its checksum"
    tar -xzf "$work/$folder.tar.gz" -C "$work"

    if [ "$name" = limora ] && [ "$platform" = x86_64-linux ]; then
        "$work/$folder/bin/limora" --version >/dev/null ||
            fail "limora does not run here; it needs glibc 2.35 or newer and libxkbcommon-x11"
    fi
    if [ "$name" = limora-core ] && [ -e "$prefix/bin/limora" ]; then
        fail "$prefix has the full app, which includes lc; uninstall it first to keep only lc"
    fi

    source=$work/$folder
    if [ -d "$source/Limora.app" ]; then
        place_app
    else
        (cd "$source" && find . -type f) | while IFS= read -r file; do
            place "${file#./}"
        done
    fi
    if [ "$name" = limora ]; then
        rm -rf -- "$prefix/share/licenses/limora-core"
    fi

    echo "Installed $name $version in $prefix"
    case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) echo "Add $prefix/bin to your PATH to run it by name." ;;
    esac
    if [ -d "$source/Limora.app" ]; then
        echo "Open Limora from ~/Applications, or run: limora ."
    elif [ "$name" = limora ]; then
        echo "Open Limora from the app launcher, or run: limora ."
    else
        echo "Start it with: lc restart"
    fi
}

download() {
    case $base in
    https://*) fetch -o "$work/$1" "$base/$1" || fail "cannot download $base/$1" ;;
    /*) cp "$base/$1" "$work/$1" ;;
    *) fail "LIMORA_DOWNLOADS must be an https address or an absolute path" ;;
    esac
}

# Replaces a file in one step, so a running program keeps its old copy.
place() {
    target=$prefix/$1
    mkdir -p "$(dirname -- "$target")"
    cp "$source/$1" "$target.new"
    case $1 in
    # The launcher and the service may not have $prefix/bin on their PATH.
    share/applications/limora.desktop)
        sed "s|exec limora |exec '$prefix/bin/limora' |" "$source/$1" >"$target.new"
        ;;
    share/systemd/user/limora-core.service)
        sed "s|^Environment=PATH=|Environment=PATH=$prefix/bin:|" "$source/$1" >"$target.new"
        ;;
    esac
    mv -f -- "$target.new" "$target"
}

# The Mac app, with links to its programs in $prefix/bin.
place_app() {
    "$source/Limora.app/Contents/MacOS/limora" --version >/dev/null || fail "limora does not run here"
    mkdir -p "$HOME/Applications" "$prefix/bin"
    rm -rf -- "$app.new"
    cp -R "$source/Limora.app" "$app.new"
    rm -rf -- "$app"
    mv -- "$app.new" "$app"
    for program in limora lc; do
        ln -sf "$app/Contents/MacOS/$program" "$prefix/bin/$program"
    done
}

uninstall() {
    [ -e "$prefix/bin/lc" ] || [ -L "$prefix/bin/lc" ] || fail "Limora is not installed in $prefix"
    if [ "$(readlink "$prefix/bin/limora" || true)" = "$app/Contents/MacOS/limora" ]; then
        rm -rf -- "$app"
    fi
    rm -f -- "$prefix/bin/limora" "$prefix/bin/lc" \
        "$prefix/share/applications/limora.desktop" \
        "$prefix/share/systemd/user/limora-core.service"
    rm -rf -- "$prefix/share/licenses/limora" "$prefix/share/licenses/limora-core"
    for size in 16 22 24 32 48 64 128 256 512; do
        rm -f -- "$prefix/share/icons/hicolor/${size}x$size/apps/limora.png"
    done
    echo "Removed Limora from $prefix"
}

main "$@"
