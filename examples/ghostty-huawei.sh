#!/bin/sh
# Launch the developer preview in its own direct macOS Ghostty window.
set -eu

if [ "${1-}" = --in-window ]; then
    shift
    printf 'Press Enter to start %s when the window is ready.\n' "$2"
    IFS= read -r ready || exit 1
    binary=$1
    application=$2
    cache=$3
    shift 3
    exec "$binary" owned-preview --owned-terminal --animation-trial \
        --app "$application" --cache "$cache" -- "$@"
fi

script_dir=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
launcher="$script_dir/${0##*/}"
if [ "${0##*/}" = paneskin-preview ]; then
    usage='paneskin-preview {codex|claude} [application arguments...]'
    case "${1-}" in
        -h|--help) echo "usage: $usage"; exit 0 ;;
        codex|claude) ;;
        *) echo "usage: $usage" >&2; exit 2 ;;
    esac
    application=$1
    shift
    cache="$HOME/Library/Caches/paneskin/assets"
    binary="$script_dir/paneskin"
    if [ "$#" -eq 0 ]; then
        case "$application" in
            codex) set -- --no-daemon ;;
            claude) set -- --settings '{"tui":"fullscreen"}' ;;
        esac
    fi
else
    case "${1-}" in
        codex|claude) ;;
        *) echo "usage: $0 {codex|claude} /absolute/cache [application arguments...]" >&2; exit 2 ;;
    esac
    case "${2-}" in
        /*) ;;
        *) echo "Pass the absolute path used with paneskin build huawei --cache." >&2; exit 2 ;;
    esac
    application=$1
    cache=$2
    shift 2
    binary="$script_dir/../target/release/paneskin"
fi
if [ ! -x "$binary" ]; then
    echo "Build the release binary with the graphics-lab feature first." >&2
    exit 1
fi
exec /usr/bin/open -na Ghostty --args --config-default-files=false \
    --window-save-state=never --shell-integration=none --wait-after-command=true \
    --fullscreen=true --font-size=12 --window-padding-x=0 \
    --window-padding-y=0 --background=0e0f12 --foreground=eee9e4 \
    "--working-directory=$(pwd -P)" -e /usr/bin/env -u TMUX -u TMUX_PANE \
    -u STY -u SSH_TTY -u SSH_CONNECTION -u SSH_CLIENT "PATH=$PATH" \
    /bin/sh "$launcher" --in-window "$binary" "$application" "$cache" "$@"
