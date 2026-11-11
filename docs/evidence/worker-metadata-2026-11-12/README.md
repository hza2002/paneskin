# Asynchronous metadata checkpoint

2026-11-12, macOS/aarch64. This is an experimental Assets checkpoint, not live
Session playback or a resource-performance acceptance result.

Open and Frame use one eight-slot, latest-per-layer request lifecycle. Opening,
manifest validation and cache leases stay on the worker. Metadata shares the
validated immutable manifest; its lifetime does not retain the cache lease.
The first successful open pins the artifact even if its completion is superseded.
Frame PNG reservations retain the existing 16 MiB budget; metadata is outside that
payload budget. No dependency, cache schema or public theme format changed.

Real-cache integration covers metadata → playback selection → frame retrieval,
reference replacement while an existing worker remains pinned, and metadata
outliving the worker without preventing lease acquisition. The playback test
remains awaiting commit: a loaded frame is not a presented frame.

## Verification

The three implementation/test files were copied to a detached worktree based on
092a3f7. Final source hashes and commands are in [verification.json](verification.json).
Workspace all-feature tests passed 149/149; all-target/all-feature Clippy and fmt
passed. Default build, schema export and both cross-language fixture checks passed
before the final test-only synchronization correction. Independent review also
ran the 16 worker unit tests and 10 cache integration tests.

The initial isolated suite failed the old exit-notification test. A deterministic
test on the unchanged baseline held the state lock to force a Busy retry notice,
then blocked the reader: Poller woke while `finished` was false and `try_next`
returned `Ok(None)`. The previous single-wake-is-exit assertion failed with exit
101. This was a test oracle defect, not evidence of incorrect worker completion.

The corrected test preserves that early wake, drains retry notices while the
reader is blocked, then waits on the authoritative exit predicate through Poller.
Timeout fails before another state read can mask a missing notification. Related
completion tests also drain old retry notices, and retain Open/Frame coverage
with notifications both before and after waiting. The `finished` flag is not a
file/lease release barrier; lease tests verify actual lock acquisition separately.

No live terminal, model request or user terminal configuration was used.
