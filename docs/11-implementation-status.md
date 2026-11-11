# Implementation checkpoint: transparent PTY foundation

2026-11-11. Baseline commit: `0a3dc0d`. This is a development checkpoint, not a
completed foundation milestone, product release or graphics-performance result.

## Implemented

- Two-crate Cargo workspace, Edition 2024, pinned Rust 1.98.0, committed lockfile.
- clap CLI: run/help/version, raw OsString arguments, stderr-only diagnostics and
  preserved child exit/signal result on normal completion.
- Unix PTY runner: controlling child terminal, isolated nonblocking host-terminal
  descriptor, bounded 256 KiB queues per direction, 16 KiB operations, readiness
  polling, partial writes, resize, external signals and terminal-mode restoration.
- One-shot process-owned runtime signal handling; no embedding/multiple-session
  promise. The CLI exits after run returns; custom competing signal handlers are
  rejected. No daemon, terminal emulator, image decoder or runtime Python added.
- Private outer-PTY smoke harness; no access to the user's active terminal.
- macOS/Linux CI workflow configured; remote CI has not run in this session.

## Review findings handled

- macOS kqueue rejects the /dev/tty alias: independently open the actual terminal
  device rather than modifying inherited stdin/stdout descriptor flags.
- Track waitpid reaping immediately; drain failures must not kill a reused child PID.
- Register signal handling before spawn; prevent empty handlers from swallowing
  default termination after the one-shot session, retaining inherited ignore behavior.
- Output-drain timeout reports failure rather than silently claiming all output sent.
- Terminal identity checks account for Linux /dev/tty alias device identity.

## Validation

Local environment: macOS/aarch64, Rust 1.98.0. Final frozen source was applied to an
independent worktree from baseline0a3dc0d; the following checks passed there:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`: 16 tests passed, none failed/ignored.
- `cargo build --workspace --locked`
- `python3 tests/pty_smoke.py`: 9 scenarios passed, none skipped.
- CLI help and run-help output inspected.

Only this documentation evidence was updated after the frozen source check.
The harness checks canonical and raw/binary I/O, 1 MiB output plus tail, actual child
signal status, external TERM with handled child exit, Ctrl-C, initial/changed size,
spawn failure recovery, explicit wrapper stop/resume and termios restoration.

Existing evidence: nine PTY scenarios passed, then the test author repeated them
10 times without failures. This does not replace the final frozen-snapshot check.

Dependency metadata was inspected for the resolved graph: third-party declarations
are MIT/Apache-compatible alternatives, with Unicode-3.0 for unicode-ident. Project
license remains undecided and both crates are publish=false. This is not a completed
advisory audit; cargo-deny and nextest were not installed at this checkpoint. Standard
Cargo tests were used. Exact versions are in Cargo.lock; library API checks used
[clap documentation](https://docs.rs/clap/latest/clap/),
[signal-hook documentation](https://docs.rs/signal-hook/latest/signal_hook/) and
[Cargo workspace documentation](https://doc.rust-lang.org/cargo/reference/workspaces.html).

## Remaining foundation gates

1. Keyboard Ctrl-Z: a direct child's session-leading process group can be orphaned,
   so line-discipline SIGTSTP does not reliably stop it. Explicit wrapper SIGTSTP
   passing is not proof of keyboard job control. Reproduce against a normal shell
   baseline and select a minimal lifecycle design before accepting transparent use.
2. Structured bounded persistent logs and post-restoration failure summaries are
   not implemented. Current errors use stderr codes; no application text is logged.
3. Slow/closed outer terminal, descendant-held PTY, repeated interrupts and exceptional
   cleanup need expanded tests. A fixed two-second post-exit drain can report failure;
   richer exit+diagnostic outcomes are needed to preserve child status on cleanup errors.
4. Linux tests are configured but not locally executed; real Ghostty/tmux, application
   fixtures, visual quality, latency and memory acceptance remain unexecuted.
5. No adapters, theme parser, builder, graphics playback or doctor/build/logs commands
   yet. Do not infer these features from the accepted design or CLI description.

Next work remains in foundation: job control and exit/diagnostic semantics, bounded
logging, then terminal-protocol tests. If evidence requires changing the architecture
or product scope, escalate with a concrete comparison; routine fixes remain agent-owned.
