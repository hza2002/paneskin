# Asset-reader checkpoint

2026-11-11, macOS/aarch64, Rust 1.98.0. Base: f3a83d4.
Scope: experimental frame reads and private cross-language fixtures only.

`verification.txt` records isolated-worktree checks of the frozen source: fmt,
Clippy, 54 Rust tests, 20 PTY scenarios, 5 probe tests, Python fixture reproduction,
build and cargo-deny advisory/source checks all passed. Independent code review
found no blocking issue; the shared-fixture test also asserts exactly two blobs
and exact original PNG bytes to prevent empty-loop success.
No new code is connected to ordinary `run`; live terminal checks remain open.

Tests exercise two independently hashed PNGs, offset selection, retained-byte
ownership, same-inode corruption isolation, overflow/range/size rejection,
wrong dimensions, bad IHDR CRC, truncated header, nonregular files and file
truncation. Python's `--check` verifies committed fixture reproducibility.

Production uses [png read_header_info](https://docs.rs/png/0.18.1/png/struct.Decoder.html#method.read_header_info)
only: no pixel decode, whole-stream validity or APNG/profile certification is
claimed. SHA-256 binds returned bytes to the supplied descriptor; descriptor
trust must be established by the future manifest/catalog layer. It is not a
signature or authorization mechanism.

Path opening and cache leases are deliberately outside this primitive. The
future worker must own those protections before calling it, and enforce the
aggregate session budget separately. No latency/RSS measurements are claimed.

Dependency inspection: png 0.18.1 and sha2 0.10.9 are feature-gated and locked.
The newly resolved metadata declares MIT/Apache alternatives, MIT, or Zlib;
no new native library requirement was introduced. This is source/license metadata
inspection plus the recorded advisory check, not release-license authorization.
