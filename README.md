# PaneSkin

PaneSkin adds adapter-scoped themes to Codex CLI and Claude Code CLI while
preserving application input and functional content. Rust owns runtime behavior;
Python is used only for explicit offline theme prebuilds.

The overall design is accepted for staged development. Start with
[the design review](docs/09-design-review.md), [the documentation index](docs/00-index.md)
and [the development plan](docs/10-development-plan.md).

The current development build provides a transparent PTY runner, job control,
bounded structured diagnostics, and explicit Huawei cache preparation and checking.
Application recognition and graphics remain experimental components; `run` does
not yet display a theme. Real TUI integration, visual quality and performance
still require separate acceptance.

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

Validation and known gaps are recorded in [implementation status](docs/11-implementation-status.md).
Capabilities are supported only after the corresponding acceptance checks pass.
Repository instructions are in [AGENTS.md](AGENTS.md); CLAUDE.md links to them.
