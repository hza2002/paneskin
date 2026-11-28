set -eu
binary=$1
application=$2
cache=$3
shift 3
if [ "$#" -eq 0 ]; then
    case "$application" in
        codex) set -- --no-daemon ;;
        claude) set -- --settings '{"tui":"fullscreen"}' ;;
    esac
fi
exec /usr/bin/open -na Ghostty --args --config-default-files=false \
    --window-save-state=never --shell-integration=none --wait-after-command=true \
    --fullscreen=true --font-size=12 --window-padding-x=0 --window-padding-y=0 \
    --background=0e0f12 --foreground=eee9e4 "--working-directory=$(pwd -P)" \
    -e /usr/bin/env -u TMUX -u TMUX_PANE -u STY -u SSH_TTY -u SSH_CONNECTION \
    -u SSH_CLIENT "PATH=$PATH" /bin/sh -c '
        printf "Press Enter to start %s.\n" "$0"
        IFS= read -r ready || exit 1
        exec "$@"
    ' "$application" "$binary" owned-preview --owned-terminal --animation-trial \
    --app "$application" --cache "$cache" -- "$@"
