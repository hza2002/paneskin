# Bounded terminal-write transactions — 2026-11-11

The real Session terminal writable branch now uses one dispatcher. Application
output retains its existing bounded queue and successful-prefix observation.
Under graphics-lab the dispatcher also supports one owned Prepared transaction,
without copying encoded bytes. Once started, the entire envelope must finish
before any application output; each write attempt remains bounded at 16 KiB.
Only application bytes advance the committed application observer.

Test-only admission bounds an encoded transaction to 256 KiB. Cancellation before
any byte is written returns Prepared/ticket and Image::cancel_unsent restores only
new reservations. Existing slots, placed state and previous poison survive. A
started revocation finishes framing and reports stale. Hard/zero write failure
poisons the writer: it cannot fall back to application output inside an incomplete
escape. No Sent outcome is promoted to protocol acknowledgment or screen-present.

Admission and revocation entry points are compiled only in tests at this checkpoint.
Ordinary run always denies starting graphics; it has no input filter, region lease
or image ticket ledger. Future fixture admission must explicitly integrate those,
plus exit/drain, cancellation, cleanup and sustained-output fairness. Parser ground
or mode-off alone is never authorization. The fixture mechanism is not advertised
as a working theme runtime or a tested latency guarantee.

Independent review covered ownership/cancellation and real dispatcher integration.
Tests cover every tiny direct/tmux partial split, real socket backpressure, stale
completion, returned ownership, retryable/hard failures, one continuous envelope
between application before/after bytes, and original-only committed observation.
Cancellation tests include existing second-slot editing and stale-ticket rejection.

Verification was isolated at 972ab5b plus candidate runtime changes and the explicit
fixture-lock correction later committed as 2315cfe. An initial full run uncovered
the old lock-test race; [its deterministic red/green evidence](../worker-lock-fixture-2026-11-11/README.md)
is separate. The final full run passed 131 Rust tests. Both default and all-feature
executables passed 20 private-PTY scenarios each. fmt and all-target/all-feature
Clippy with warnings denied passed. Actual pixels, timing, input latency and live
application coexistence remain unverified by these synthetic tests.
