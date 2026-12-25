# PaneSkin CLI

PaneSkin adds themed titles, badges, opening animations and idle artwork to the Codex CLI and Claude Code welcome screens. It leaves the terminal window title to the application. The themed route is available in Ghostty on macOS, including supported tmux panes. PaneSkin keeps the application running when a theme cannot be drawn.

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

## Upgrade and rollback

Start in the same clean checkout on its tracking branch. Record the commit
because two revisions may report the same CLI version. Keep this shell open.

```sh
previous=$(git rev-parse HEAD) &&
  echo "$previous" &&
  git pull --ff-only &&
  sh scripts/install-local.sh
```

The installer builds for the host even when Cargo has a different default
target. It prepares Huawei before replacing `target/release/paneskin` and
keeps the companion in `tools/prebuild/.venv`. To roll back, reinstall the saved
revision without the overrides below. Older installers also require Cargo's
`build.target` to be unset in configuration files or they can run a stale binary.

```sh
git switch --detach "$previous" &&
  env -u CARGO_TARGET_DIR -u CARGO_BUILD_TARGET -u UV_PROJECT_ENVIRONMENT sh scripts/install-local.sh
```

This leaves HEAD detached. Run `git switch - && sh scripts/install-local.sh`
to return to the updated branch. The installer verifies all four Huawei
profiles. A change to the shared prebuilder can invalidate both themes
even when the artwork and CLI version are unchanged. After either change,
rebuild and check DeepSeek if you use it.
Keep the cache in place.

## Launch

From the project directory you want to open, choose either command:

```sh
paneskin codex
```

```sh
paneskin claude
```

After installation on macOS, running `paneskin` with no arguments launches Codex.
For local interactive launches, PaneSkin picks a random eligible theme by
default and keeps it across pane resizes and window switches.
The installer prepares Huawei. To add DeepSeek to the selection, build its cache.

```sh
paneskin build deepseek
paneskin doctor deepseek
```

When both themes are available, each has a 50% chance. To choose one for this
launch, use `paneskin codex --theme deepseek` or `paneskin claude --theme huawei`.
If no theme is eligible or the theme you specify lacks its required cache,
the application runs without a theme. PaneSkin never substitutes another theme.

Within Ghostty and tmux the commands launch in the current pane. This route requires UTF-8, truecolor, known client cell dimensions, and `allow-passthrough` set to `on` or `all`. You can enable passthrough in the current tmux server with:

```sh
tmux set-option -g allow-passthrough on
```

With `on`, the first launch in a single pane can show images. During redraw, tmux can drop image commands. PaneSkin pauses images in two cases, keeps application text, input and any verified native title, and reports the reason after exit.

- A window with multiple panes can lose images during focus changes. The notice is `PS_TMUX_SPLIT_UNVERIFIED`. Zooming one pane still counts as a split.
- The app leaves and re-enters the alternate screen. The notice is `PS_TMUX_REENTRY_UNVERIFIED`.

A client can still be redrawing after the other panes close. Images can resume in this session once a fresh check confirms a compatible `all` route and the app still has a safe target. For a dedicated Ghostty window, use `--new-window` on the next launch. PaneSkin leaves tmux settings unchanged.

If you shrink a pane during a theme update, ordinary tmux can lose application text. Use `--new-window` to avoid this pane-specific risk. The [optional tmux 3.8 patch](../contrib/tmux/README.md) lets a compatible server discard stale pane edits. PaneSkin detects this automatically and does not install the patch.

The pane server must count the image placeholder U+10EEEE as one column and its combining marks as zero columns. PaneSkin also checks `codepoint-widths` against the character widths used to track the application cursor and restore text. If those rules conflict or cannot be verified, the application runs without pane decorations. To inspect the overrides, use `tmux show-options -s codepoint-widths`.

A change that invalidates the grid during display triggers `PS_TMUX_WIDTHS_CHANGED` on exit. PaneSkin requests deletion by image ID and skips cell restoration at stale coordinates. Old cells can remain until the application repaints. Restoring compatible widths still requires fresh application output before the theme can return.

Outside tmux, the commands open a dedicated Ghostty window. To open that window explicitly from within tmux, run `paneskin codex --new-window` or `paneskin claude --new-window`. Press Enter in the new window when prompted.

Put application options after `--`. For example:

```sh
paneskin claude -- --settings '{"tui":"fullscreen"}'
```

When no application arguments are supplied, PaneSkin requests fullscreen for Claude. Within tmux it sets `CLAUDE_CODE_NO_FLICKER=1` for the Claude process when the variable is unset.

Help, version and recognized machine-output modes, including `codex exec`
and `claude -p`, run directly with the caller's streams and exit status.
If any of `SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY` is present, interactive
launches stay in the current terminal even with `--new-window`. PaneSkin attempts
`PS_SSH_FALLBACK` once before starting the application. It waits up to 5 ms
for the warning. A blocked stderr can leave the warning incomplete or absent.
SSH graphics stay hidden until a safe static route is verified. Direct execution bypasses
the PTY and session logger. The internal `owned-preview` entry uses the same
SSH and machine-output checks before inspecting the terminal or theme cache.

## Check the cache and session diagnostics

The default `--last` selects the most recently started command with a log.
Check it before running `doctor` or `build`, which also write logs.
For a specific run, use `paneskin logs --session ID --json`, replacing `ID`
with the session ID from the warning.

```sh
paneskin logs --last
paneskin logs --last --json
paneskin doctor huawei
paneskin doctor deepseek
```

`build` calls the offline prebuild companion. A valid warm cache skips drawing. `doctor` verifies the cache in Rust. It reports whether the companion is on PATH. Check live graphics by launching a themed session. Both commands accept `--json` and `--cache <ABS>` for a custom absolute cache directory. Diagnostic logs exclude application input, output and command arguments.

After restoring the terminal, PaneSkin finishes the bounded session log, then
gives the complete stderr summary up to two seconds to reach the reader. This
is separate from the two-second final output drain. If stderr stays blocked
or closes, the summary may be incomplete or absent. Check `paneskin logs --last`
when logging was available. The `next` field of each new `session_warning`
record gives the same recovery advice as the terminal summary.
`PS_LOG_INCOMPLETE` means some records may be missing. PaneSkin includes a
log path only when it can confirm a saved record. The reporting deadline
cannot bound OS teardown of a controlling terminal whose output is still queued.

If `doctor` reports an outdated selection or a mismatched build fingerprint,
use the matching `paneskin build huawei` or `paneskin build deepseek` with
the companion from the same checkout. Launches never rebuild the cache.

An `animation_trial=true` summary identifies playback without verified host
and terminal frame rates. Frame counts alone do not establish display speed.
`PS_ANIMATION_RATE_UNAVAILABLE` means the rate check paused animation because
a required ceiling was missing or too low.

Session summaries record whether PaneSkin observed the primary screen and the
first observed alternate-screen time. In tmux, first hero placement, removal
and region recovery times survive transition-history rollover. Capture retry
records group each reason with its count and first and last timestamps.
A child that exits unsuccessfully before a welcome candidate is recognized
keeps its exit status. Only independently observed theme failures add a warning
in that case.

When a pane closes, PaneSkin gives the application up to 250 ms to handle
`SIGHUP` and report its exit. A recovered `session_finished` record carries
`terminal_hangup=true` and the application's exit code or signal. A timeout
is a `session_failed` record. Sending `SIGHUP` while the terminal remains
connected does not start this timeout.
If the application is stopped, the monitor resumes the stopped group so it
can handle the hangup. The timeout does not expand forced cleanup to other
process groups. A terminal restoration warning may accompany a session failure.

For session errors, check `operation`, `error_kind` and `os_code` when present.
If the monitor exited without reporting application status, `monitor_exit_code`
or `monitor_signal` describes the monitor only. For graphics warnings, inspect
the transitions' `state` and `detail`. For example, `session_ended_before_metadata`
means the session ended before metadata was available. It does not establish
that the cache was invalid.

## Development

```sh
cargo build --workspace --locked
cargo run -p paneskin -- run -- PROGRAM ARGS...
```

The default Cargo build omits the themed launch commands. The installer enables them on macOS with `graphics-lab`. `run` is a transparent PTY wrapper that never applies a theme. It requires a foreground terminal, preserves argument boundaries and executes the program directly.

See the [documentation index](00-index.md), [current compatibility and verification status](11-implementation-status.md), and [theme and asset notes](../themes/README.md).
