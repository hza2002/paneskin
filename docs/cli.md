# PaneSkin CLI

PaneSkin adds themed titles, badges, opening animations and idle artwork to Codex CLI and Claude Code. The themed route is available in Ghostty on macOS, including supported tmux panes. PaneSkin keeps the application running when a theme cannot be drawn.

[Theme gallery](https://hza2002.github.io/paneskin/) · [简体中文安装指南](install.md)

## Install from source

Install Git, [Rustup](https://rustup.rs/), [uv](https://docs.astral.sh/uv/getting-started/installation/) and at least one of Codex CLI and Claude Code. The checkout pins the Rust toolchain. The prebuild environment requires Python 3.12 or newer and is managed by uv. Preparing the optional DeepSeek theme also requires FFmpeg on PATH.

```sh
git clone --depth 1 https://github.com/hza2002/paneskin.git &&
  cd paneskin &&
  sh scripts/install-local.sh &&
  export PATH="$HOME/.local/bin:$PATH" &&
  paneskin --version
```

The installer builds the release binary, prepares the Huawei cache, and links the CLI and prebuild companion into `~/.local/bin`. Keep the checkout in place and rerun the installer after updating. Add the PATH line to your shell configuration to make it available in new sessions.

## Launch

From the project directory you want to open, choose either command:

```sh
paneskin codex
```

```sh
paneskin claude
```

Running `paneskin` with no arguments launches Codex. Each new session picks one
eligible theme at random and keeps it across pane resizes and window switches.
The installer prepares Huawei. To add DeepSeek to the selection, build its cache.

```sh
paneskin build deepseek
paneskin doctor deepseek
```

When both themes are available, each has a 50% chance. To choose one for this
launch, use `paneskin codex --theme deepseek` or `paneskin claude --theme huawei`.

Within Ghostty and tmux the commands launch in the current pane. This route requires UTF-8, truecolor, known client cell dimensions, and `allow-passthrough` set to `on` or `all`. You can enable passthrough in the current tmux server with:

```sh
tmux set-option -g allow-passthrough on
```

Outside tmux, the commands open a dedicated Ghostty window. To open that window explicitly from within tmux, run `paneskin codex --new-window` or `paneskin claude --new-window`. Press Enter in the new window when prompted.

Put application options after `--`. For example:

```sh
paneskin claude -- --settings '{"tui":"fullscreen"}'
```

When no application arguments are supplied, PaneSkin requests fullscreen for Claude. Within tmux it sets `CLAUDE_CODE_NO_FLICKER=1` for the Claude process when the variable is unset.

## Check the cache and session diagnostics

```sh
paneskin doctor huawei
paneskin doctor deepseek
paneskin logs --last
paneskin logs --last --json
```

`build` calls the offline prebuild companion. A valid warm cache skips drawing. `doctor` verifies the cache in Rust. It reports whether the companion is on PATH. Check live graphics by launching a themed session. Both commands accept `--json` and `--cache <ABS>` for a custom absolute cache directory. Diagnostic logs exclude application input, output and command arguments.

Session summaries record whether PaneSkin observed the primary screen and the
first observed alternate-screen time. In tmux, first hero placement, removal
and region recovery times survive transition-history rollover. Capture retry
records group each reason with its count and first and last timestamps.
A child that exits unsuccessfully before a welcome candidate is recognized
keeps its exit status. Only independently observed theme failures add a warning
in that case.

## Development

```sh
cargo build --workspace --locked
cargo run -p paneskin -- run -- PROGRAM ARGS...
```

`run` is a transparent PTY wrapper. It requires a foreground terminal, preserves argument boundaries and executes the program directly.

See the [documentation index](00-index.md), [current compatibility and verification status](11-implementation-status.md), and [theme and asset notes](../themes/README.md).
