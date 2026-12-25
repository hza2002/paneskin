set -eu
if [ "$1" = --cwd ]; then
    directory=$2
    shift 2
else
    directory=$(pwd -P) || directory=
fi
binary=$1
application=$2
cache=$3
theme=$4
shift 4
if [ "$#" -eq 0 ] && [ "$application" = claude ]; then
    set -- --settings '{"tui":"fullscreen"}'
fi
set -- -- "$@"
if [ -n "$theme" ]; then
    set -- --theme "$theme" "$@"
fi
exec /usr/bin/open -na Ghostty --args --config-default-files=false \
    --window-save-state=never --shell-integration=none --wait-after-command=true \
    --fullscreen=true --font-size=12 --window-padding-x=0 --window-padding-y=0 \
    --background=0e0f12 --foreground=eee9e4 "--working-directory=$directory" \
    -e /usr/bin/env -u TMUX -u TMUX_PANE -u STY "PATH=$PATH" /bin/sh -c '
        printf "Press Enter to start %s.\n" "$0"
        IFS= read -r ready || exit 1
        exec "$@"
    ' "$application" "$binary" owned-preview --owned-terminal --animation-trial \
    --app "$application" --cache "$cache" "$@"
