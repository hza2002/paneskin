# Safe cache access and bounded worker

2026-11-11. Base: 6e04188. macOS/aarch64, pinned Rust 1.98.0.
Experimental `graphics-lab` scope; ordinary sessions do not instantiate this worker.

The store resolves absolute directory components using descriptor-relative
`openat` with `NOFOLLOW`, and checks nonblocking-opened leaves are regular files.
The reader creates neither directories nor lock files. It acquires shared catalog
and artifact locks with `try_lock_shared`, releases catalog immediately after the
lease is acquired, then reads/hash-checks at most 8 MiB of manifest bytes. No public
manifest schema or ref resolution is implemented; frame descriptors still come
from the caller and require future manifest semantic validation.

An artifact handle owns its lease. A per-session worker opens that handle lazily,
performs file I/O outside the caller, and holds it until the worker exits. Submission,
result polling and invalidation use `try_lock`; contention is explicit `Busy`.
The caller must retry/coalesce requests without blocking application I/O.
Completed results wake a supplied shared `polling::Poller`; notifications are
coalescible hints to recheck state even when wait returns zero descriptor events.
A contended state access rearms the notification before returning `Busy`, avoiding
a silent lost retry when the reactor waits again. Notification failure is explicit
and stops the worker; a failed notifier cannot guarantee waking an already waiting
reactor, so its failure is also observable at subsequent worker API calls.

Eight layer slots hold at most one latest request and one result each; one read
runs at a time, with round-robin selection. Increasing generation/sequence tags
reject stale submissions and late completions. Invalidation cancels a layer without
requesting a replacement frame. Owned PNG reservations include in-flight reads,
queued results and consumer-held frames, capped at 16 MiB per worker. This is not
an end-to-end session memory claim: manifest/parser metadata, allocator/thread
costs and encoded graphics buffers need separate/shared Session admission.

Drop cancels and unparks without joining. A blocked OS read cannot be forcefully
cancelled; its bounded reservation and lease can survive until that read returns
or the process exits. The shared Poller can also outlive the caller; Session must
explicitly deregister borrowed event sources before closing their descriptors,
rather than relying on Poller destruction order. This integration obligation does
not alter the current transparent Session, which has no asset worker.
There is no idle timer: park/unpark retains wake tokens.
Completion notification is tested with a real Poller and no application file
descriptors, including a result ready before wait begins. Session itself still does
not create the experimental worker, and no terminal performance conclusion is
implied by these tests.

Validation includes a real worker reading the shared Python-generated frame pack,
missing-cache error without automatic creation, same-inode corrupt-frame isolation,
and a separate Python `fcntl.flock` process that verifies Rust's shared lease
excludes an exclusive lock while the catalog remains available. The lease becomes
available after the artifact handle is dropped. Deterministic worker tests use
controlled channels rather than assumed disk timing for concurrency boundaries.

Protocol sources: [Rust File locks](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock_shared),
[rustix openat](https://docs.rs/rustix/1.1.6/rustix/fs/fn.openat.html), and
[Python flock](https://docs.python.org/3/library/fcntl.html#fcntl.flock).
Advisory locking assumes cooperating publishers/GC; it is not protection against
malicious same-user code. Hashes bind bytes to supplied identities, not authorship.

## Final validation

Frozen-source independent worktree: fmt, Clippy, 78 Rust tests, 20 PTY scenarios,
5 probe tests, Python fixture reproduction, build and cargo-deny advisory/source
checks passed. See `verification.txt`. No dependency was added in this checkpoint.
Independent review covered store, worker and integration tests with no remaining
blocking finding. Session FD lifetime requirements were added to AGENTS.md.

The Busy retry test was also run with only its re-notification removed: its reactor
wait failed as expected. `rearm-regression-red.txt` records that mutation; the
original source was restored byte-for-byte before the full green verification.
No injected mutation was committed. Local checks do not constitute remote Linux CI
or real-terminal graphics/performance acceptance.
