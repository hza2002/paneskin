# Generated asset index and explicit prebuild checkpoint

2026-11-11. Base: a87f303. This is an experimental asset pipeline, not a stable
author-facing theme format or completed application integration.

## Implemented boundary

Rust owns generated index 0.1 types and exports their JSON Schema into the Python
package's data resource. Python uses that same schema plus semantic checks.
Shared fixtures cover valid/rejected cases including strict integers, unsorted
blob records, duplicate IDs, range coverage, dimensions and timeline agreement.
Unsupported fields/versions/features fail closed. A Serde streaming preflight
checks aggregate sample/reference counts before typed vectors are allocated;
individual collections and strings also limit retained allocation while parsing.
The 8 MiB input bound is not an exact total RSS guarantee: escaped JSON text and
validated metadata have separate parsing costs.

The store hashes raw manifest bytes, parses the index, and derives the pack length
from it. Frame requests must exactly match an indexed descriptor. Ordinary frame
reads verify their own hash, RGBA8 IHDR/CRC and bounds, without decoding pixels.
The explicit Rust `asset_inspect` example additionally hashes the whole pack and
checks each frame header. It does not certify the full compressed pixel stream.

The independent Python tool is invoked explicitly. It validates local PNG input,
normalizes it offline through Pillow, builds deduplicated frame packs, and publishes
complete immutable objects before atomically replacing build-key refs. Its `check`
operation validates pack/frame hashes and fully decodes PNGs; it executes no theme
code. The recipe and generated index are experimental developer interfaces, not
the final theme binding/layout format. Python is not called by ordinary `run`.

Build identity includes the bounded complete source tree, schema, recipe, builder
implementation, output-affecting library/encoder identities and options. Valid
warm results are reused after checking; they are not re-encoded. Existing corrupt
objects are refused rather than replacing an active lease inode. Repair/quarantine,
GC, ref-based runtime selection, user CLI build/doctor wiring and full theme package
semantics remain future work.

Failures before ref replacement preserve the previous ref. If ref replacement has
already happened but durability confirmation fails, the tool reports an explicit
uncertain-durability outcome; it does not falsely promise rollback or power-loss
safety. Cooperative catalog/build/lease locks protect publication and readers.

## Review findings addressed

- Limit metadata retention before vector allocation, not only after deserialization.
- Reject duplicate JSON keys and Python numeric representations Rust cannot admit.
- Verify every PNG chunk CRC: Pillow's verification alone skips the IEND CRC.
- Refuse symlink components before creating cache directories.
- Reuse an already valid build before starting PNG encoding.
- Bundle the one generated schema inside the Python wheel and verify an installed
  wheel from outside the checkout.
- Distinguish the atomic ref commit point from subsequent durability checks.

Exact verification and regression evidence are recorded alongside this file.
Real-terminal, visual, performance and remote Linux CI acceptance remain open.

## Final local verification

The isolated worktree passed 90 Rust tests, 27 Python prebuild tests, 20 PTY
scenarios and 5 probe tests. The 21 shared manifest cases, generated schema,
formatting, Clippy, Ruff, default build, Python-to-Rust roundtrip and installed
wheel checks passed. Cargo dependency advisory/source checks and the locked
Python dependency audit passed. Remote CI and Linux execution were not run here.

The initial dependency audit required upgrading Pillow to 13.0.0. A final
regression check found that Python's zlib version differs from Pillow's actual
encoder on this machine. Build identity now includes Pillow's zlib and zlib-ng
versions. Both new tests failed before the fix (`encoder-identity-red.txt`); all
27 Python tests and both end-to-end checks passed after it (`verification.txt`).
Rust, schema, fixtures and dependency locks did not change after their full pass.

`create-race.txt` records the concurrent leaf-creation regression and fix;
`iend-crc.txt` records why explicit verification of the IEND CRC is necessary.
