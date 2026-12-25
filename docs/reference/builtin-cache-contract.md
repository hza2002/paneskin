# Built-in cache selection

Internal version 2 record for explicit cache maintenance. Existing asset manifests,
manual PNG build keys and version 1 companion receipts retain their current meaning.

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
retain version 1 support. Built-in playback, doctor, warm reuse and maintenance all
require version 2. An explicit `paneskin build <theme>` replaces an unsupported
selection through the normal build path.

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
selected snapshot remains valid if a later publisher replaces the record. The
Rust orphan collector preserves every normal build ref and lease. Rust readers and GC require an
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

## Automatic retirement

After every successful built-in build, including verified warm reuse, the
Python companion tries one maintenance pass for the whole store. It first
confirms the selection and its directory sync. A failed build or uncertain
publication skips maintenance. A maintenance error cannot fail a successful
build. No daemon, application startup, resize, playback, `doctor` or `check`
path does this work. D39, D40 and D46 still apply.

### Ownership and compatibility

New built-in refs and manifests carry the same self-checking 64 lowercase hex
build key. The input hash uses the existing length-framed fields and
`paneskin-builtin-input-v1` as its format. Take its first 20 bytes as the
input identity. Append the first 12 bytes of SHA-256 over the ASCII bytes
`paneskin-builtin-key-v1`, a NUL and those 20 raw bytes, then hex-encode.
The 160 input bits trade some digest width for a 96-bit domain check. The
artifact ID remains the full SHA-256 of the manifest. The installed themes
can share byte-identical inputs.

Manual `--source` uses the full `paneskin-prebuild-input-v1` digest and
refuses a reserved result before publishing. A uniformly distributed old
digest would pass the domain check with probability 2^-96. These checks
cannot authenticate a hostile cache owner. The collector also requires the
full manifest hash, schema, builder name, matching key, pack length, regular
single-link leaves and the coordinated locks. No old selection, queue,
filename prefix or similarity of artwork confers ownership. Historical
development refs and unrecognized orphans stay in place.

No new manifest fields, ref types or selection versions are involved.
Rust still resolves ordinary keys and leases. Standalone GC retains every
ref and skips private isolation names. The builder keeps permanent per-key
locks for manual builds. Built-ins share 256 permanent lock names selected
by the first input byte. Unrelated keys can serialize on one lock. The
builder syncs the lock directory before publication. No lock file is ever
removed or replaced by maintenance.

### Discovery and recovery

1. Under its theme writer lock, try every other existing theme writer lock.
   A concurrent writer can have completed profiles without a selection.
   Sync the themes directory, then take a shared catalog snapshot of all
   selections and refs. Check the exact verified selection and its artifact
   IDs. Unsupported selection versions, unreadable inventories,
   unknown selections and missing live refs defer the pass.
2. Consider singly referenced, unselected built-ins, unreferenced object
   directories and private isolation names. A failed build may have published
   just one ref or only its object. A reader-style lease pins each candidate
   during manifest verification outside the catalog. Maintenance never reads
   PNG payloads. The normal warm build still fully verifies selected profiles.
3. Try the build locks. Recheck the complete inventory under catalog SH.
   Conversion to EX can release SH, so recheck directory identities and
   metadata, live selections and their refs after conversion. A cooperating
   publisher needs the same build lock to publish this artifact because the
   manifest binds its key. Re-pin and compare the candidate directory, lease,
   data and ref identities. Only with a unique ref and an exclusive lease may
   maintenance unlink the ref. An already orphaned candidate needs zero refs.
4. Release the catalog for the refs directory sync. Keep the build locks
   and exclusive leases so standalone GC cannot take the objects. Repeat
   the snapshot, reject new aliases and recheck the candidate before renaming
   it within `objects`. Release the catalog and sync `objects` before removing
   private data. All maintenance lock attempts are nonblocking.
5. The atomic rename to `.gc-<key>-<artifact>-<checks>` binds the directory
   and each leaf to the isolation name. Four cumulative 96-bit checks cover
   directory identity, lease, pack and manifest in that order. Under the build
   lock and exclusive lease remove only matching leaves in reverse order,
   syncing between removals, then remove the empty directory. A later pass
   verifies the surviving prefix and can finish even an empty directory.
   Republishing the original key cannot redirect cleanup to the new object.

A crash before isolation leaves a canonical object discoverable through its
manifest. A crash after isolation leaves the identity checks in the directory
name. The old `.retired-<theme>.json` files are ignored. A private
`.builtin-gc-cursor` stores only a position in sorted candidate names and
is atomically replaced and synced. It grants no deletion authority. Each pass
tries at most eight candidates and advances past busy or invalid ones.
For a stable inventory with a writable cursor, one rotation visits every
candidate. A missing or damaged cursor starts a new rotation. When the cursor
cannot be saved, a random starting point still allows progress, without a
deterministic bound on retries.

The same eight-candidate budget covers interrupted built-in packing.
Only new `.staging/builtin-<key>-<uuid-hex>` directories qualify. The builder
holds the key lock from before directory creation through publication.
Maintenance must acquire that lock and any existing lease exclusively,
verify the directory identity and accept only regular, single-link
`frames.bin`, `manifest.json` and `lease.lock` files. The lease can be absent
if packing stopped early. Manual and legacy stages remain untouched.

The limits are 32 theme entries, 32 theme writer locks and 100,000 entries
each in `.staging`, `locks`, `refs` and `objects`. The latter two match standalone GC.
The pass reads at most three full ref inventories (256 bytes per ref) and
eight manifests (8 MiB each). Over-limit directories or malformed roots can
defer collection indefinitely. No byte quota, elapsed-time bound or guarantee
against adversarial same-user path changes is implied. Active leases, missing
lock files, unexpected contents, unrecognized stages and repair quarantine can leave data
behind. An upgrade still needs space for both generations. After ENOSPC the
user may need to free space before a build can succeed.

### Local observations

On 2026-12-25, Linux x86_64, CPython 3.14.10 and Pillow 13.0.0, the
[permanent two-theme test](../../tools/prebuild/tests/test_maintenance.py)
used private stores and 16×16 PNG inputs. Only generation and input
fingerprints were substituted. The normal builder packed, checked and
published four Huawei and two DeepSeek profiles each round. Bytes sum
manifest and pack lengths and exclude refs, locks, staging and filesystem
overhead.

| Stage | Refs | Objects | Logical bytes |
|---|---:|---:|---:|
| Both themes installed | 6 | 6 | 4,296 |
| 100 upgrades per theme while another writer lock was held | 606 | 606 | 433,896 |
| After recovery with 12 old leases still held | 18 | 18 | 12,888 |
| Two further warm builds after lease release | 6 | 6 | 4,296 |

Two subprocesses exited abruptly, one after ref removal and one after
isolation. The test corrupted and removed the cursor during recovery.
In one instrumented run, 75 successful Huawei warm builds drained the
unleased backlog. The two final warm builds brought the total to 77 and
reclaimed 429,600 logical bytes overall. The store used 230 built-in lock
files. The longest of 152 measured maintenance catalog EX intervals in the
parent was 1.69 ms. A new reader can still receive `Busy` in those intervals.
These measurements give no timing guarantee for another host or inventory.

Separate cases injected ENOSPC at ref publication and cursor replacement,
interleaved another process with an unpublished theme, added aliases during
lock conversion and directory sync, and retained 8,200 historical lock
files during a successful cleanup. The earlier full Huawei experiment on
the same date measured 109,154,866 bytes across two generations and
54,577,433 bytes after retirement. That measurement used the previous
implementation. This revision used only small inputs for upgrade testing.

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
