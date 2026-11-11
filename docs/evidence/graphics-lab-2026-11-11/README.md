# Graphics laboratory checkpoint

2026-11-11, local macOS/aarch64, Rust 1.98.0. Base: f573926.
This checkpoint is offline only. No real-terminal capability or performance claim.

The frozen implementation passed fmt, Clippy, 49 Rust tests, 20 PTY scenarios,
5 probe safety tests, and cargo-deny advisory/source checks in a separate detached
worktree. Both offline manifests were generated there and accepted by the probe
loader with 12 commands and 2 owned cleanup commands each. See
`verification.txt` for exact commands and outcomes. The default PTY runner remains
unchanged; all-features checks also exercise the experimental graphics modules.

Generate fixtures without accessing a terminal:

```sh
cargo run -p paneskin-runtime --example graphics_fixture --features graphics-lab --locked -- --output /tmp/paneskin-direct.json
cargo run -p paneskin-runtime --example graphics_fixture --features graphics-lab --locked -- --tmux --output /tmp/paneskin-tmux.json
```

The fixture simulates successful completions to construct its expected sequence;
only the separate probe can collect real acknowledgments. Even an acknowledgment
or cursor barrier is not evidence that pixels reached the screen.

A dedicated Ghostty instance was launched with a temporary configuration but no
result file appeared. UI inspection was rejected by the computer-use safety gate.
No bypass was attempted. The owned process was stopped, leaving the pre-existing
user instance untouched. Direct/tmux live validation remains open.
