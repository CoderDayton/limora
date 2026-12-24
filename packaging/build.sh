#!/usr/bin/env bash
# Builds the release binaries in the packaging container, into dist/bin:
#   limora, lc    the desktop app and its core
#   lc-static     the core alone, linked statically, for any x86_64 Linux
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
target=${CARGO_TARGET_DIR:-$root/target/package}
export CARGO_TARGET_DIR=$target

cargo build --manifest-path "$root/Cargo.toml" --locked --release --workspace --bins
cargo build --manifest-path "$root/Cargo.toml" --locked --release \
    --target x86_64-unknown-linux-musl -p limora-core --bin lc

mkdir -p "$root/dist/bin"
install -m 755 "$target/release/limora" "$target/release/lc" "$root/dist/bin/"
install -m 755 "$target/x86_64-unknown-linux-musl/release/lc" "$root/dist/bin/lc-static"

# The oldest glibc the README promises.
for binary in limora lc; do
    newest=$(objdump -T "$root/dist/bin/$binary" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)
    echo "$binary needs $newest"
    [[ $(printf '%s\n' "$newest" GLIBC_2.35 | sort -V | tail -1) == GLIBC_2.35 ]]
done
if [[ $(readelf -d "$root/dist/bin/lc-static") == *NEEDED* ]]; then
    echo "lc-static is not static" >&2
    exit 1
fi
