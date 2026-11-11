# PaneSkin

PaneSkin adds adapter-scoped themes to Codex CLI and Claude Code CLI while
preserving application input and functional content. Rust owns runtime behavior;
Python is used only for explicit offline theme prebuilds.

The overall design is accepted for staged development. Start with
[the design review](docs/09-design-review.md), [the documentation index](docs/00-index.md)
and [the development plan](docs/10-development-plan.md).

The first development checkpoint contains an experimental transparent PTY runner.
It is not a released theme runtime: graphics, adapters and theme caching are not
implemented. The proxy now includes job control and bounded structured diagnostics;
real TUI/terminal compatibility and performance still require separate acceptance.

```sh
cargo build --workspace --locked
cargo run -p paneskin -- run -- PROGRAM ARGS...
```

`run` requires foreground terminal stdin/stdout. It preserves argument boundaries
and does not invoke a shell. Use `paneskin logs --last` for the latest session diagnostics, or add `--json` for
machine-readable output. Logs exclude application input/output and command arguments.
Only run/logs/help/version are exposed at this checkpoint.
Validation and known gaps are recorded in [implementation status](docs/11-implementation-status.md).
Capabilities are supported only after the corresponding acceptance checks pass.
Repository instructions are in [AGENTS.md](AGENTS.md); CLAUDE.md links to them.
