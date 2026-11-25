# Built-in cache selection

Internal version 1 record for explicit cache maintenance. This is neither a public
theme format nor permission to display a target. Existing asset manifests and raw
PNG build keys retain their current meaning.

`cache/themes/huawei.json` is a strict JSON object of at most 4096 bytes containing
`version: 1`, `source_stamp`, `toolchain_fingerprint` and `profiles`. The two
fingerprints are lowercase SHA-256 strings. Profiles map names to existing build
keys; Huawei requires exactly `dark_full`, `dark_mark`, `light_full`, `light_mark`
with distinct keys. Their generated source metadata includes palette/layout even
when two resulting PNG streams happen to match. The generic reader permits up to
32 named profiles; Huawei-specific checks remain outside the runtime crate.

The installed package's `paneskin_prebuild_data/huawei-inputs.txt` is the single
ordered list of source inputs. Add every build-time code/data input there when
extending the generator. Rust `build.rs` and Python hash the same list and file
bytes with length-framed fields and the `paneskin-builtin-source-v1` domain tag.
Only the resulting digest enters the Rust binary. The companion separately hashes
the common prebuilder's encoding identity: Python/Pillow/jsonschema/zlib versions,
the actual Pillow codec/plugin and encoder options. Changing these inputs prevents
warm reuse. No manually incremented theme revision substitutes for the digest.

An explicit build takes the theme writer lock, checks existing selections, and on
a miss generates all four profiles in a private temporary directory. Normal cache
publication still owns the per-build locks, objects, leases and references. Once
all profiles validate and the input fingerprints are rechecked, a short catalog
exclusive lock covers selection publication: temporary file, fsync, atomic replace,
directory fsync. Lock order is theme → per-build → catalog. Rendering and PNG
verification never run under the selection publication's catalog lock.

Preparation failure leaves the previous selection unchanged; individually completed
build refs may remain. A failure after selection replacement reports uncertain
durability, since the new record may already be selected. Directory identity checks
detect ordinary cache-root/theme-directory moves between path-based operations;
they do not prevent an adversarial same-user process racing those checkpoints.
Unsafe symlinks and nonregular leaves are refused rather than repaired in place.

Rust readers open every directory/leaf without following symlinks, create no files
or locks, and reject duplicate/unknown fields, versions, bad digests and bounds.
One nonblocking shared catalog lock covers the selection snapshot, each build ref
and all object leases. It is released before manifest/payload verification. The
selected snapshot remains valid if a later publisher replaces the record. Existing
GC preserves every normal build ref and lease, so it needs no theme-specific logic.

`doctor huawei` verifies four distinct profiles, expected clip/timeline/variant
structure, pack/frame hashes and PNG headers. It requires no Python, does not decode
pixels and does not probe terminal graphics. Builder availability means only an
executable was found on PATH; its dependencies are not executed or validated.
The Python builder additionally validates every PNG chunk CRC and decodes pixels.
Standalone command results share diagnostic codes, session IDs and bounded logs.
The companion is trusted installed code. Its captured stdout/stderr are bounded
to 16 KiB each; this is not an execution deadline or supervision guarantee for
arbitrary replacement programs that leave descendants holding their output pipes.
The bundled builder does not spawn such descendants.

The default transparent `run` path does not read selections, invoke a builder or
activate graphics. Live integration must load only needed profiles on the asset
worker; the explicit maintenance command's four-pack lease set is not a Session
memory budget or a runtime loading policy.
