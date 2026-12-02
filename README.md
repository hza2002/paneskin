# PaneSkin

PaneSkin adds adapter-scoped themes to Codex CLI and Claude Code CLI while
preserving application input and functional content. Rust owns runtime behavior;
Python is used only for explicit offline theme prebuilds.

The overall design is accepted for staged development. Start with
[the design review](docs/09-design-review.md), [the documentation index](docs/00-index.md)
and [the development plan](docs/10-development-plan.md).

The current development build provides a transparent PTY runner, job control,
bounded structured diagnostics, and explicit Huawei and DeepSeek cache preparation and checking.
The installed `codex` and `claude` subcommands default to the Huawei theme on the
Ghostty routes described below. The general-purpose `run` command forwards
the application transparently. Full performance and transport acceptance is
tracked in [the implementation status](docs/11-implementation-status.md).

```sh
cargo build --workspace --locked
cargo run -p paneskin -- run -- PROGRAM ARGS...
```

`run` requires foreground terminal stdin/stdout. It preserves argument boundaries
and does not invoke a shell. Use `paneskin logs --last` for the latest session diagnostics, or add `--json` for
machine-readable output. Logs exclude application input/output and command arguments.
The first built-in theme is Huawei. From this checkout, prepare its four palette
and layout combinations, then check them independently of Python:

```sh
cd /Users/ghot/repo/own/paneskin &&
uv sync --project tools/prebuild --locked &&
cargo build --workspace --locked &&
PATH="$PWD/tools/prebuild/.venv/bin:$PATH" ./target/debug/paneskin build huawei &&
./target/debug/paneskin doctor huawei
```

`build` calls the matching installed prebuild companion explicitly. A valid warm
cache skips drawing. `doctor` verifies the selected cache with Rust and reports
whether the builder is on PATH; it does not run Python or test terminal graphics.
Both commands accept `--json` and `--cache` with an absolute physical directory.
Their defaults use the platform's PaneSkin cache directory. Build/doctor failures
return exit code 1; invalid CLI arguments return 2. Details use the existing logs.
Preparing a cache does not yet activate it in `run`.

### Themed Codex and Claude in Ghostty on macOS

To install this development checkout into `~/.local/bin`, run:

```sh
/bin/sh /Users/ghot/repo/own/paneskin/scripts/install-local.sh
```

The installer builds the release binary, prepares the Huawei cache, and links
the CLI and prebuild companion to this checkout. Keep the
checkout in place. Rerun the installer after updating. With `~/.local/bin` on
PATH, launch from any project directory:

```sh
paneskin        # defaults to Codex with the built-in Huawei theme
paneskin claude
paneskin codex --theme huawei
```

The optional DeepSeek theme displays a blue whale badge and the application
title `DSH · Codex` or `DSH·Claude`. In the welcome area the whale's wake
reveals the Whale Girl before the whale settles into the print on her apron.
Each session chooses one opening, a curtsy (5⅔ seconds) or a wave and peace sign (6⅓ seconds), then enters a two-second breathing loop. A full turn occasionally plays between complete breathing loops.
During the curtsy, the blue DeepSeek wordmark sweeps outward from its center.
When space allows, three lines of Traditional Chinese and English copy fade in
below the wordmark.
To prepare it once with FFmpeg on PATH and check the installed cache:

```sh
paneskin build deepseek
paneskin doctor deepseek
```

Launch either application from your project directory:

```sh
paneskin codex --theme deepseek
paneskin claude --theme deepseek
```

When you return to a tmux window, PaneSkin resumes its animation. With
`allow-passthrough all`, the same Ghostty client can reuse its existing image.
PaneSkin watches window changes on tmux versions with native event support
and checks visibility periodically on older versions.

Both clips use the approved 1440×1440 master at its native 24 fps. The runtime
selects a prebuilt size from the pane’s physical pixel dimensions. The largest
image, including the wordmark, is 1440×1620. The animation masters and badge have separate source credits. See the
[theme notes](themes/README.md#deepseek).

Inside a supported Ghostty/tmux pane, these commands start Codex or Claude
with the selected theme in that pane. PaneSkin uses the
local pane dimensions and the space available in the application layout.
The current route requires UTF-8, truecolor, known client cell dimensions,
and tmux `allow-passthrough` set to `on` or `all`. If the route, layout,
or asset cache is unavailable, the application stays usable and PaneSkin
reports the theme issue after exit. PaneSkin leaves your tmux configuration
as configured.

Use `paneskin codex --new-window` or `paneskin claude --new-window` to open
the dedicated Ghostty preview. Outside tmux the commands open that window
directly. Press Enter in the new window when prompted.

The launcher starts Codex with its defaults and requests fullscreen for Claude
when you supply no application arguments. The fullscreen setting applies to
that launch. In tmux PaneSkin sets `CLAUDE_CODE_NO_FLICKER=1` for the Claude process when the variable is unset. PaneSkin passes arguments after `--` through exactly. Use `paneskin doctor huawei`
to check the cache and `paneskin logs --last` to inspect diagnostics.

For a checkout-only launch, build the preview binary and prepare its native-resolution
assets once. The cache path below is explicit so the preview and doctor examine
the same selection.

```sh
cd /Users/ghot/repo/own/paneskin &&
uv sync --project tools/prebuild --locked &&
cargo build --release -p paneskin --features graphics-lab --locked &&
PATH="$PWD/tools/prebuild/.venv/bin:$PATH" ./target/release/paneskin build huawei --cache "$HOME/Library/Caches/paneskin/assets" &&
./target/release/paneskin doctor huawei --cache "$HOME/Library/Caches/paneskin/assets"
```

Launch either preview from the workspace you want the application to open.
Each command opens a new direct Ghostty window. Press Enter in that window
when it is ready. Subsequent arguments go to the application.

```sh
/bin/sh /Users/ghot/repo/own/paneskin/examples/ghostty-huawei.sh codex "$HOME/Library/Caches/paneskin/assets"
```

```sh
/bin/sh /Users/ghot/repo/own/paneskin/examples/ghostty-huawei.sh claude "$HOME/Library/Caches/paneskin/assets" --settings '{"tui":"fullscreen"}'
```

The adapters identify each application's welcome layout from its rendered header,
directory and composer. A version change alone does not select a layout. The
verified live versions are Codex 0.172.0 and Claude Code 2.1.326 in fullscreen.
Claude handles workspace trust normally. In a supported pane, the Huawei flower
and its wordmark scale together to fit the verified space. The title and the
three lines below the artwork use the terminal font. PaneSkin chooses a
prebuilt image resolution independently for the requested display size.
The wordmark settles near the end of the intro. The copy starts revealing at
2.95 seconds and the idle sheen starts at about 11 seconds of visible playback.
Use `paneskin logs --last --json` to inspect placement, frame and copy counters.

Validation and known gaps are recorded in [implementation status](docs/11-implementation-status.md).
Capabilities are supported only after the corresponding acceptance checks pass.
Repository instructions are in [AGENTS.md](AGENTS.md); CLAUDE.md links to them.

## License

PaneSkin code uses the [MIT License](LICENSE). Bundled artwork retains its [Huawei](tools/prebuild/paneskin_prebuild_data/huawei/SOURCE-LICENSE) and [DeepSeek](tools/prebuild/paneskin_prebuild_data/deepseek/ASSET-LICENSE.md) terms.
