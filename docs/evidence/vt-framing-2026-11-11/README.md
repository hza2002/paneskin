# Bounded streaming syntax checkpoint

2026-11-11. Research uses synthetic bytes and allocator counters in a private
scratch process. No user terminal, application output, credentials or legacy
repository was accessed. The executable research source and locked dependencies
are preserved here; run with `cargo run --manifest-path PATH/Cargo.toml --locked`
or add `--features std-parser` to reproduce the compared feature profiles.

`REPORT.md` records the observed limitations. The runtime introduces only the
optional `vtparse` syntax tracker, not vt100 or a new screen emulator. The tracker
keeps mature parser state across arbitrary chunks and never resets an unfinished
string to manufacture a boundary. No output, terminal queries, target recognition
or live Session graphics is enabled by this change.

The fixed-buffer profile is vtparse 0.7.0 with default features disabled and
`no_std` enabled. Its OSC storage is bounded at 1024 bytes; APC payload is not
retained. Default std/alloc features instead grow buffers with the input, so a
Cargo metadata gate rejects feature unification that reintroduces those features.
The gate's tests admit the bounded graph and reject unsafe/missing/version-changed
graphs. This does not make `is_ground()` an authorization: codec compatibility,
application sync updates, pending queries, region leases and cursor preservation
still require separate checks and real terminal evidence.

Important research observations: vt100 ignores several modes and truncates long
cell contents; it does not expose intermediate damage or implement real-terminal
resize reflow. Main and alternate grids both consume memory. Its callback types
for a UTF-8-encoded C1 control differ with chunking, and its C1 interpretation
differs from vtparse. These are reasons not to enable a trusted observer merely
because a parser accepts a fixture. Actual Claude/Codex captures and Ghostty
comparison remain prerequisites for recognition/authorization.

## Verified checkpoint

Independent review found no blockers. Frozen-worktree checks passed 112 Rust
tests, 3 dependency-gate tests, the actual Cargo metadata gate, fmt/Clippy/Ruff,
default build, and all-features dependency advisory/source checks. The default
runtime dependency tree excludes vtparse and vt100. Both preserved research
profiles also compile and run from this standalone evidence directory; see
`verification.txt`. No remote CI or real-terminal acceptance is claimed.

License/source review found permissive MIT paths for vtparse 0.7.0, heapless
0.8.0, hash32 0.3.1, byteorder 1.5.0, stable_deref_trait 1.2.1 and utf8parse
0.2.2. This does not select the project's release license. The runtime's pinned
Cargo graph enables exactly vtparse's `no_std` feature; CI requires that exact
reviewed profile rather than merely checking its declaration in Cargo.toml.
