# Explicit fixture lock release — 2026-11-11

An isolated full test run failed at the worker's immediate retry after the test
closed its catalog lock descriptor. The worker correctly returned Busy: flock
ownership follows the open file description. A concurrently forked child can
retain that description until exec even when the parent closes its descriptor.
CLOEXEC does not close it before exec. The integration suite also launches Python.

The lower-level probe demonstrates last-close versus explicit unlock. On baseline
972ab5b, adding a retained try_clone across the existing retry assertion reproduces
Store(Busy) deterministically (red exit 101). Explicit unlock before retry passes
while that duplicate remains alive. The test retains this regression guard;
there is no sleep, automatic worker retry or runtime lock-policy change.

Sibling sweep adds explicit unlock only to fixture publication and deliberate
catalog/lease-contention phase transitions in store unit tests. Actual leased-pack
Drop/GC/ownership tests remain unchanged: pre-unlocking those would weaken the
production invariant they verify. Six worker integration and twelve store tests
passed. Logs preserve red/green evidence; the primary agent separately reran the
six integration tests in its isolated candidate worktree.
