#!/bin/sh
set -eu
case "${1-}" in
    codex|claude) ;;
    *) echo "usage: $0 {codex|claude} /absolute/cache [application arguments...]" >&2; exit 2 ;;
esac
application=$1
cache=${2:?Pass the asset cache directory}
shift 2
script_dir=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
exec "$script_dir/../target/release/paneskin" "$application" --new-window --theme huawei --cache "$cache" -- "$@"
