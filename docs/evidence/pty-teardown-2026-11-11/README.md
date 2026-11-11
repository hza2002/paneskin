# PTY teardown ownership regression

2026-11-11, macOS arm64. Baseline: `ea8a7a0`. Private test terminals only.

## Cause and correction

When an application was blocked writing 8 MiB, killing its monitor could leave
that monitor in Darwin terminal session-leader exit. Disconnecting the outer
terminal then stopped the relay. `ChildGuard::drop` waited for the monitor while
`run` still held the inner PTY master; closing that master was needed to release
the exit. The compound experiment reproduced this three times. Killing only the
owned blocked application released each baseline wrapper immediately.

The guard now owns the master and closes it after requesting ABORT, before any
wait. This also covers raw-mode setup errors after monitor spawn. Normal output
forwarding, queue bounds and application exit-status handling are unchanged.

Outer disconnect alone and monitor death with normal draining did not reproduce
the defect. Monitor death while the outer terminal merely remains blocked is not
by itself proof of a cleanup defect: resuming drain released that case.

## Verification

The checked-in Darwin regression first confirms unread output and a sleeping
producer, then confirms the monitor has entered exit before disconnecting the
outer terminal. A 30-second child alarm cannot satisfy its 3-second exit deadline.
The same test failed on an isolated baseline and passed after the fix; logs are
`regression-red.txt` and `regression-green.txt`. The initial three compound failures
are retained in `compound-red.json`.

Primary-agent independent verification applied only the runtime/test diff to a
detached baseline worktree. Logs `isolated-check-0` through `6` correspond to:

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
3. `cargo test --workspace --all-features --locked` — 131 passed
4. `cargo build --workspace --locked`
5. `python3 tests/pty_smoke.py` — 21 passed
6. `cargo build --workspace --all-features --locked`
7. `python3 tests/pty_smoke.py` — 21 passed

All commands exited zero. This is process-lifecycle evidence, not visual evidence.
Linux execution remains a CI gate; the Darwin-specific regression skips there.

## Sibling review and remaining boundary

The production monitor's own child wait does not hold the controller and follows
an explicit application kill. Unit-test waits either drain bounded output first
or use a child with no output. Neither required the same change.

Normal `PollerSources` cleanup closes its privately registered master duplicate
before the relay returns. Its existing exceptional unregister-error path retains
the exact descriptor to preserve the polling lifetime contract. A retained master
can still prevent this teardown strategy from releasing the controller; bounded
exit under that exceptional failure is not established. No unsafe close of a
possibly registered descriptor was introduced. Future worker integration must
preserve controller ownership and cleanup ordering.
