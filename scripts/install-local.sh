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
# The installer runs the result locally. An explicit host target overrides
# both CARGO_BUILD_TARGET and build.target in Cargo configuration.
host=$(rustc --print host-tuple)
binary="$root/target/$host/release/paneskin"
UV_PROJECT_ENVIRONMENT="$root/tools/prebuild/.venv" uv sync --locked --project tools/prebuild
CARGO_TARGET_DIR="$root/target" cargo build --release --locked --target "$host" -p paneskin --features graphics-lab --bin paneskin
PATH="$root/tools/prebuild/.venv/bin:$PATH" "$binary" build huawei
# Keep existing links and older installers working. Activate the complete
# binary only after the new build has prepared its required theme.
mkdir -p target/release
staged=$(mktemp target/release/.paneskin.XXXXXX)
trap 'rm -f "$staged"' EXIT
cp -p "$binary" "$staged"
mv -f "$staged" target/release/paneskin
trap - EXIT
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
