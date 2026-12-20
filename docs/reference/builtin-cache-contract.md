# Built-in cache selection

Internal version 2 record for explicit cache maintenance. Existing asset manifests,
raw PNG build keys and version 1 companion receipts retain their current meaning.

`cache/themes/<theme>.json` is a strict JSON object of at most 4096 bytes containing
`version: 2`, `source_stamp`, `toolchain_fingerprint`, `profiles` and
`profile_checksums`. The two fingerprints are lowercase SHA-256 strings.
Profiles map names to existing build keys. Huawei requires exactly
`dark_full`, `dark_mark`, `light_full`, `light_mark`
with distinct keys. Their generated source metadata includes palette/layout even
when two resulting PNG streams happen to match. The generic reader permits up to
32 named profiles within the record size limit. DeepSeek uses `transparent`
and `idle_actions`.

Each profile checksum is lowercase SHA-256 over six ASCII fields separated by
a single NUL byte, without a trailing separator. The ordered fields are
`paneskin-profile-v2`, theme name, source stamp, toolchain fingerprint, profile
name and build key. This detects accidental key swaps. It cannot authenticate
changes by a writer that can replace the entire record. A full check verifies
all profiles. The runtime checks requested slots independently, so a mismatched
optional action profile leaves the main animation usable. Generic store readers
retain version 1 support. Built-in playback, doctor and warm reuse require version
2. An explicit `paneskin build <theme>` upgrades an old selection.

Each theme uses the installed package's `paneskin_prebuild_data/<theme>-inputs.txt`
as its ordered list of source inputs. Add every build-time code/data input there when
extending the generator. Rust `build.rs` and Python hash the same list and file
bytes with length-framed fields and the `paneskin-builtin-source-v1` domain tag.
Build-time readers stream each listed input and permit up to 128 MiB per file
so that lossless video masters fit without splitting them into package parts.
Only the resulting digest enters the Rust binary. The companion separately hashes
the common prebuilder's encoding identity: Python/Pillow/jsonschema/zlib versions,
the actual Pillow codec/plugin and encoder options. Changing these inputs prevents
warm reuse. No manually incremented theme revision substitutes for the digest.

An explicit build takes the theme writer lock, checks existing selections, and on
a miss generates all registered profiles in a private temporary directory
(four for Huawei, two for DeepSeek). Normal cache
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

Both readers expect UTF-8 JSON objects for selections, build references and
manifests. Nested record fields also require objects. Unsigned integers reject
`-0`. Recipe input retains its separate encoding rules. The
[round-trip fixtures](../../tests/prebuild_roundtrip.py) exercise the same
malformed records through both readers.

Rust readers open every directory/leaf without following symlinks, create no files
or locks, and reject duplicate/unknown fields, versions, bad digests and bounds.
One nonblocking shared catalog lock covers the selection snapshot, each build ref
and all object leases. It is released before manifest/payload verification. The
selected snapshot remains valid if a later publisher replaces the record. Existing
GC preserves every normal build ref and lease. Rust readers and GC require an
empty, single-link regular file for the artifact lease, matching the builder.
Rust explicitly unlocks each catalog lock and lease at the end of its
owner's lifetime. A transient duplicate descriptor inherited across a
concurrent fork cannot extend the lock beyond that operation.
GC skips the builder's unpublished `.<32 lowercase hex digits>.json` names in
`refs`, including files left by an interrupted writer. Other unrecognized ref
names still stop collection before deletion.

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

## Runtime subset loading

`CacheStore::open_profiles` opens an explicitly requested subset (one to eight
unique names) in caller order. One catalog snapshot covers selection validation,
reference lookup and all requested lease pins. Unrequested profiles are not
resolved or opened. The catalog lock is released before manifest verification.
Per-profile lookup/validation failures remain in their source slots; usable
siblings retain their leases. Structural selection/store failures reject the open.

`AssetWorker` accepts that selection as a source, performs all this work on its
thread and keeps both successful packs and profile failures fixed after the first
successful subset snapshot. Requests name a source index and the existing layer/
generation/sequence tag; changing layout does not reread mutable build references.
All sources share the worker's existing 16 MiB PNG reservation budget. Open
completions share each validated manifest without transferring file/lease ownership.
The first request loads the requested manifests together, while PNG payload reads
remain on demand. The intended Huawei request is the selected palette's full and
flower-only pair, not all four profiles. The generic runtime contains no Huawei
profile names or application logic.

On macOS the asset worker can make a private APFS copy-on-write snapshot of
the open pack for local file transfer. It verifies individual PNGs from the
same snapshot it exposes to the terminal. The temporary file stays outside the
cache, under a private per-user directory, and the worker removes it on drop.
After an abrupt exit, the next worker creating a local snapshot examines a
bounded number of entries and removes its predecessors’ regular snapshot files
only after the OS confirms that their owning processes are gone. Live or
reused PIDs defer collection.
If snapshot creation or local route verification fails, bounded inline transfer
continues with an admissible raster.

That payload budget excludes retained manifests and parsed metadata, whose actual
memory cost must be measured during Session integration. The eight-source API bound
and per-manifest input bounds are not a total host-memory guarantee. No cache file
or lock is created by this reader path. The default transparent `run` path still
does not read selections, invoke a builder or activate graphics.
