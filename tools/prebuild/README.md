# Explicit experimental PNG prebuild

This developer tool proves the Python → Rust asset boundary. Its recipe and
`paneskin-assets` 0.1 manifest are experimental, not the public theme format.
Ordinary PaneSkin playback never imports or launches Python. Generic `--source`
builds consume local PNG inputs. An explicit theme build executes the bundled
generator. DeepSeek's cold build uses FFmpeg to decode the packaged transparent
clips. All frame processing uses local files during prebuild.

From the repository root:

```sh
uv sync --project tools/prebuild --locked
uv run --project tools/prebuild --locked paneskin-prebuild build --source /absolute/source/recipe.json --cache /absolute/cache
uv run --project tools/prebuild --locked paneskin-prebuild check --cache /absolute/cache --build-key BUILD_KEY
uv run --project tools/prebuild --locked paneskin-prebuild check --cache /absolute/cache --artifact LOWERCASE_SHA256
```

The installed companion can prepare all four Huawei palette/layout combinations:

```sh
cd /Users/ghot/repo/own/paneskin &&
uv run --project tools/prebuild --locked paneskin-prebuild build \
  --theme huawei --cache /private/tmp/paneskin-huawei-cache
```

`--source` and `--theme` are mutually exclusive. Use `paneskin build huawei` or
`paneskin build deepseek` from the installed Rust CLI. See the repository README for setup.
It checks that this companion's bundled source identity matches the Rust binary.
Rebuild the binary and install the companion from the same checkout after source
changes. The commands do not install dependencies themselves.

Built-in warm reuse compares source and encoding-toolchain fingerprints and fully
checks every profile before skipping drawing. Failed preparation keeps the previous
selection. A successful build, including warm reuse, attempts bounded retirement
of unselected built-in references and their unleased objects across themes.
The companion rediscovers these from checked build keys and manifests, including
completed profiles from interrupted builds. It tries up to eight candidates on
each success. Manual `--source` builds use a separate input hash domain and
never initiate retirement. See the ownership, retry and resource limits in
[built-in cache selection](../../docs/reference/builtin-cache-contract.md).
This is not the public author-facing theme format.

Success writes one JSON object to stdout. Errors write a code and explanation to
stderr and return nonzero. `check` is read-only and performs full pack/frame
hashing, PNG chunk checksums and pixel decode. Dependency installation may need
network access; the builder itself uses only local input files.

`check` requires exactly one of `--build-key` or `--artifact`. A build key checks
its currently selected reference, pins that artifact before releasing the catalog
lock, and verifies that the manifest declares the requested key. Missing or invalid
references fail without choosing another artifact. Concurrent reference replacement
does not change the pinned check. Success reports the actual `artifact_id` and
manifest `build_key`; it does not promise that a concurrent publisher has left the
reference unchanged. Checks never create cache directories or lock files.

This complete example creates a temporary source/cache, checks the returned key,
and repeats the explicit build to demonstrate reuse:

```sh
uv run --project tools/prebuild --locked python - <<'PY'
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from PIL import Image

with tempfile.TemporaryDirectory(prefix="paneskin-prebuild-demo-") as temporary:
    root = Path(temporary).resolve()
    source = root / "source"
    source.mkdir()
    Image.new("RGBA", (16, 16), (255, 0, 0, 255)).save(source / "red.png")
    recipe = source / "recipe.json"
    recipe.write_text(json.dumps({"clips": [{
        "id": "main", "native_fps": {"num": 60, "den": 1},
        "durations_us": [16667],
        "variants": [{"id": "small", "frames": ["red.png"]}]
    }]}))
    command = [sys.executable, "-m", "paneskin_prebuild"]
    build = command + ["build", "--source", str(recipe), "--cache", str(root / "cache")]
    result = json.loads(subprocess.check_output(build))
    print(json.dumps(result, sort_keys=True), flush=True)
    subprocess.run(command + ["check", "--cache", str(root / "cache"),
                              "--build-key", result["build_key"]], check=True)
    subprocess.run(build, check=True)
PY
```

Paths must use their physical directory names. Every directory is opened with
`NOFOLLOW`, including intermediate components; parent traversal and symlink
aliases such as macOS `/tmp` are rejected. Use a canonical absolute path rather
than a symlink alias. Cache storage must be outside the source tree.

A recipe next to `red.png` and `green.png`:

```json
{
  "clips": [{
    "id": "main",
    "native_fps": {"num": 60, "den": 1},
    "durations_us": [16667, 16667],
    "variants": [{"id": "small", "frames": ["red.png", "green.png"]}]
  }]
}
```

Frames use package-relative POSIX paths. Unknown fields, fractional/bool numbers,
symlinks, nonregular files and APNG inputs are rejected. All variants of one clip
have the same sample count and durations; PNG dimensions must remain fixed within
one variant. Existing files are fully decoded through Pillow and normalized to
RGBA8 PNG with metadata removed. Repeated encoded PNGs share a pack blob.

The bundled generators can supply final PNG bytes directly. The builder checks
all chunk CRCs, including IEND, and decodes every image before accepting a
noninterlaced RGBA8 stream containing only IHDR, IDAT and IEND. Manual sources
still pass through the normal encoder. The DeepSeek 960 px tier keeps level 9
compression to stay within the inline transfer budget.

Full verification reads blobs in physical order and hashes each range and the
whole pack in one pass. Packs of at least 1 MiB use up to four concurrent
decode jobs. This trades temporary build memory for faster verification.
Playback runs independently of these Python workers.

Bounds: 4 MiB per output PNG, 16 MiB decoded RGBA per frame, 1 GiB pack, 8 MiB
manifest, 100,000 aggregate timeline samples/references, 256 clips and 32 variants
per clip. A referenced source PNG is at most 64 MiB; the complete source tree is
bounded to 1 GiB, 100,000 entries and 64 directory levels. These are prebuild/tool
bounds, not claims about total runtime RSS.

The build key includes the complete bounded source tree, recipe, exact generated
schema, builder source, Pillow PNG plugin source, Python/Pillow/jsonschema/zlib
versions, Pillow’s actual zlib/zlib-ng codec versions, and encoding options. Source bytes are checked against the snapshot and
the tree is rehashed before publication. Build output excludes machine paths and
timestamps. Identical builds validate and reuse an existing ref without encoding.

Publication locks each key (256 shared lock slots for built-ins, one file per
manual key) and uses unique staging on the cache filesystem,
file/directory fsync, a short exclusive catalog lock, immutable object rename,
and atomic ref replacement. Existing objects are pinned by a shared lease and
verified outside the catalog lock. Publishing a new version does not wait for old
readers. Explicit `build` can replace a damaged regular ref or an unleased corrupt
same-ID object, after fully validating a fresh stage. A live shared lease returns
`ARTIFACT_BUSY`; the object and its lease inode stay unchanged. Unsafe paths,
missing or invalid leases, unknown object entries and system I/O errors are refused.

Repair briefly isolates the corrupt object in `.quarantine` while holding its
exclusive lease and the catalog lock. Ordinary precommit failures attempt rollback
and preserve the old ref; an unchanged ref does not guarantee the object is usable.
An interrupted publication can leave an isolated object or the replacement in
place. Inspect the reported paths and run `check` before relying on the cache.
Keyboard interruption exits 130. A leftover quarantine blocks further corrupt-object
replacement rather than accumulating more residual objects; cleanup/recovery of
that residue is deliberately manual. This tool does not promise crash recovery.
If replacement succeeded but durability confirmation fails, the tool reports
`REF_DURABILITY_UNCERTAIN` with the artifact ID: read it back with `check`; do not
assume the old ref is still selected. Readback proves integrity/readability, not
that a failed fsync completed.

The canonical schema is the Rust-generated package resource
`paneskin_prebuild_data/asset-manifest-v0.1.json`; it is also bundled in wheels.
Python checks structure against that schema and mirrors Rust's semantic checks.
Shared valid/invalid cases live at `tests/fixtures/assets/cases.json` in the root.

```sh
uv run --project tools/prebuild --locked ruff check tools/prebuild
uv run --project tools/prebuild --locked ruff format --check tools/prebuild
uv run --project tools/prebuild --locked pytest tools/prebuild/tests
```

Tests use private temporary stores, source fixtures, deterministic failure
injection, shared leases and concurrent builders. They never use the old project
or the user's terminal. The installed wheel and Rust roundtrip are checked by the
root integration harnesses.

### Repeated frame verification

Within one build, equal source lengths and SHA-256 digests share a frame index.
Assuming the digest identifies the bytes and normalization is deterministic,
the first occurrence writes exactly the blob the uncached algorithm would
write. Every later occurrence would find that same normalized blob and append
only its index. Induction over the frame order gives the same pack and timeline.
The final source snapshot still covers every path. Builder changes affect build
keys and built-in stamps, so use matching binaries and rebuild the caches.

On 2026-12-19, macOS 26.7.1 arm64, Python 3.14.7 and Pillow 13.0.0, five
alternating runs per version timed `build()` against `4de93f7` in fresh caches.
The recipe used one 60 fps clip, one variant and 600 references to the bundled
320×236 `deepseek/brand/whale.png`, each lasting 16,667 µs. Median time fell
from 11.688 s to 31.75 ms (368×), with byte-identical packs. The one-frame
control took 23.78 ms and 23.44 ms. This measures duplicate-heavy prebuild
work. It gives no estimate for distinct animation frames or live playback.

## Rust inspection by build key

The developer inspector can follow the `build_key` emitted by `build`:

```sh
cargo run -p paneskin-runtime --example asset_inspect --features graphics-lab --locked -- \
  --cache /absolute/canonical/cache --build-key BUILD_KEY
```

Use exactly one of `--build-key` or `--artifact`. The inspector pins the selected
artifact before releasing the catalog lock and checks its declared build key.
Its JSON output reports the actual `artifact_id`. Rust inspection checks hashes,
index and PNG headers; Python `check` additionally decodes pixels. Neither check
repairs a cache or executes theme code.

## Explicit orphan collection

```sh
cargo run -p paneskin-runtime --example cache_collect --features graphics-lab --locked -- \
  --cache /absolute/canonical/cache
```

This developer command preserves every referenced or leased object. It removes
at most 128 recognized orphan objects per call, after validating bounded directory
inventories. It does not enforce a total disk quota, remove build references, or
clean staging/quarantine/lock files. New readers may receive `Busy` during the
catalog-exclusive metadata scan; already leased readers continue normally.
Invalid refs abort before deletion. The exact unpublished temporary names
(`.<32 lowercase hex digits>.json`) are ignored.
Unexpected object contents are retained. JSON reports logical bytes unlinked,
partial failures and durability status; failures return nonzero. A failed unlink
can leave a partially removed orphan requiring explicit inspection; GC does not
promise transactional deletion or automatically repair that object.
