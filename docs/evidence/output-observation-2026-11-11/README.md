# Session output observation — 2026-11-11

The real relay observes the bytes received from the child separately from the
prefix actually accepted by a terminal write. The same bounded queue operations
serve production and tests; failed, interrupted, zero and blocked operations do
not advance observations. Default builds have an empty observer and no vtparse
dependency. graphics-lab builds maintain two bounded parser instances, retaining
no extra application transcript and emitting no query or decoration.

The framing observer additionally tracks observed DEC 2026 as Unknown, Enabled or
Disabled. Only a complete, well-formed private set/reset updates known state.
Truncated/full parameter arrays, saturated numbers, private mode restore, reset
and DCS conservatively invalidate it. The vtparse 0.7.0 callback does not reliably
flag a full 32-element parameter array; that size is independently rejected.
No timeout manufactures a mode reset. This state is not screen trust: a later
DEC reset cannot prove earlier nested/legacy DCS effects have been resolved.

Protocol source: [synchronized-output extension specification](https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md),
read 2026-11-11. Exact bounded parser implementation was inspected locally at the
pinned vtparse 0.7.0 source. This is parser behavior, not terminal differential proof.

Tests exercise arbitrary UTF-8/CSI/OSC/APC/DCS and sync-mode chunk splits through
real socket queues. Real backpressure demonstrates received state ahead of
committed state; both byte traces agree with real input/output. Deterministic
syscall-error injection covers Interrupted, WouldBlock, failures and zero writes.
Independent review found no blocker for this observational scope.

In an isolated worktree based on f0fb461 with only candidate runtime changes,
120 workspace tests passed with all features; Clippy all-targets/all-features,
fmt and the bounded-parser feature gate passed. The all-feature executable also
passed all 20 private-PTY scenarios. Adjacent logs preserve those checks.

Ordinary run remains transparent, with no adapter, screen grid, authorized region,
query filtering or graphics. Actual terminal semantic compatibility, added latency
and visual behavior remain separate acceptance gates.

The default executable separately passed all 20 private-PTY scenarios; its runtime
dependency tree contains no vtparse. Both build profiles were checked.
