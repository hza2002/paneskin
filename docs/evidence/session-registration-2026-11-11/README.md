# Session poll-source ownership — 2026-11-11

The asset worker can keep an Arc<Poller> alive after its handle is dropped. The
previous relay relied on local Poller destruction to remove borrowed sources.
That was sufficient for its unshared topology, not future worker integration.

Session now owns four close-on-exec descriptor duplicates for registration.
add/modify/delete all refer to the same private descriptor; actual byte forwarding
uses the original descriptors. Normal finish and unwinding remove registrations.
The guard records the duplicate before add: polling 3.11's kqueue backend records
a source before modifying interest, so an error can leave partial registration.
Cleanup therefore attempts deletion even after add failure, without touching any
separately registered original descriptor.

If deletion fails, closing and recycling the exact registered descriptor could
violate polling's unsafe add contract while another Arc survives. The guard instead
retains that descriptor; normal return reports TransportFailed without replacing
the child's exit status. At most four can be retained in the one-shot Session.
This exceptional path deliberately trades a bounded descriptor leak for safe
registration lifetime. It is not normal cache retention or an RSS guarantee.

Tests cover a surviving Poller owner, CLOEXEC, partial setup rollback preserving
an unrelated original registration, and injected delete failure preserving the
exact registered descriptor. The failure test explicitly reclaims it afterward.
No new dependency, thread, public option, screen model or graphics activation.

Independent primary-agent review found no blocker. Verification uses a detached
worktree at 9cc071d plus only the session.rs candidate patch. Full workspace tests
with all features passed 115 tests; fmt, all-target/all-feature Clippy with warnings
denied, and default workspace build passed. Raw outputs are adjacent.

All 20 private-PTY scenarios passed against the isolated default build, including
byte preservation, backpressure, job control, child exits and terminal restoration.
Remote Linux CI and real-terminal performance remain unverified.
