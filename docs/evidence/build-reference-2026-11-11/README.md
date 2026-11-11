# Pinned build-reference checkpoint

2026-11-11. Base: 47dc098. Experimental graphics-lab API only.

## Implemented

`CacheStore::open_build` resolves a bounded (256-byte) strict JSON reference under
one shared catalog lock and obtains the chosen artifact's shared lease before
releasing the catalog. The manifest is then hashed and validated, including exact
build-key agreement. The direct artifact API shares the same pin/load machinery.
The returned handle exposes its pinned identity. No reader creates files.

Worker source selection accepts an artifact or build key. All storage operations
remain on the worker, after the first admitted request. Once opened, the worker
keeps its artifact even if the reference is replaced. A failed open can be retried
by a later request; this is not an automatic performance recovery loop.

## Verification scope

Store tests cover strict reference shape/size, build identity, symlink/nonregular
paths, lock contention/release and publication with an old handle alive. Worker
tests cover missing refs without creation, catalog contention followed by explicit
retry, pinned reads after ref replacement, and rejection by a new reader.
Python builds actual cache objects; Rust inspection verifies the emitted build
reference and rejects references to a different build or corrupt pack.

This establishes cooperative filesystem/lease behavior, not an adversarial
same-user filesystem sandbox. Existing holders deliberately do not hot-reload.
Metadata bootstrap into Presentation/Session, theme selection, repair/GC and
real-terminal acceptance remain separate work. Remote CI was not run locally.

## Results

Independent read-only review found no blocking issues. The frozen isolated
worktree passed 96 Rust tests (including 12 store and 6 worker integration tests),
27 Python prebuild tests, 20 PTY scenarios and 5 probe tests. Formatting, Clippy
with warnings denied, Ruff, default build, shared fixtures, generated schema and
the expanded Python-to-Rust roundtrip all passed; see `verification.txt`.
No dependency or lockfile changed, so dependency audits and wheel installation
were not repeated for this checkpoint. Previous evidence remains in the prebuild
checkpoint; this is not a release or terminal-performance claim.
