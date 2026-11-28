#!/bin/sh
# Link this development checkout into the current user's bin directory.
set -eu
root=$(CDPATH='' cd -P "$(dirname "$0")/.." && pwd)
bin="$HOME/.local/bin"
mkdir -p "$bin"
cd "$root"
for source in target/release/paneskin tools/prebuild/.venv/bin/paneskin-prebuild; do
    name=${source##*/}
    if [ -e "$bin/$name" ] || [ -L "$bin/$name" ]; then
        if [ "$(readlink "$bin/$name" || true)" != "$root/$source" ]; then
            echo "Install stopped: $bin/$name already exists and belongs to another installation." >&2
            exit 1
        fi
    fi
done
uv sync --locked --project tools/prebuild
cargo build --release --locked -p paneskin --features graphics-lab --bin paneskin
PATH="$root/tools/prebuild/.venv/bin:$PATH" "$root/target/release/paneskin" build huawei
link() {
    [ -L "$bin/$2" ] || ln -s "$root/$1" "$bin/$2"
}
link target/release/paneskin paneskin
link tools/prebuild/.venv/bin/paneskin-prebuild paneskin-prebuild
# Migrate only the alias created by the earlier version of this installer.
if [ "$(readlink "$bin/paneskin-preview" || true)" = "$root/examples/ghostty-huawei.sh" ]; then
    rm "$bin/paneskin-preview"
fi
PATH="$bin:$PATH" "$bin/paneskin" doctor huawei
