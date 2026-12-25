"""Explicit experimental PNG prebuilds; never imported by the Rust runtime."""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import importlib.metadata
import importlib.resources
import io
import json
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import sys
import threading
import uuid
import warnings
import zlib

from jsonschema import Draft202012Validator, ValidationError
from PIL import Image, PngImagePlugin, features, __version__ as PILLOW_VERSION

from paneskin_prebuild_data import frame_jobs

VERSION = "0.1.0"
MAX_PACK = 1024**3
MAX_MANIFEST = 8 * 1024**2
MAX_FRAME = 4 * 1024**2
MAX_RGBA = 16 * 1024**2
MAX_SOURCE_PNG = 64 * 1024**2
MAX_ITEMS = 100_000
U64 = 2**64 - 1
U32 = 2**32 - 1
ID = re.compile(r"[a-z][a-z0-9_-]{0,63}\Z")
HEX = re.compile(r"[0-9a-f]{64}\Z")
READ_SIZE = 64 * 1024
NOFOLLOW = os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | NOFOLLOW
SCHEMA_PACKAGE = "paneskin_prebuild_data"
ENCODER_OPTIONS = {"mode": "RGBA", "compress_level": 9, "optimize": False, "metadata": "none"}
_PNG_OPEN = threading.Lock()


class BuildError(Exception):
    def __init__(
        self, code: str, message: str, *, artifact_id: str | None = None, exit_code: int = 1
    ):
        super().__init__(message)
        self.code = code
        self.artifact_id = artifact_id
        self.exit_code = exit_code


def _fail(code, message):
    raise BuildError(code, message)


def _integer(value, name, minimum=0, maximum=U64):
    # JSON Schema treats 1.0 as mathematical integer; Rust's u64 does not.
    if type(value) is not int or not minimum <= value <= maximum:
        _fail("INVALID_NUMBER", f"{name} must be an integer in [{minimum}, {maximum}]")
    return value


def _identifier(value, name):
    if not isinstance(value, str) or ID.fullmatch(value) is None:
        _fail("INVALID_ID", f"{name} is not a supported identifier")
    return value


def _keys(value, keys, name):
    if not isinstance(value, dict) or set(value) != set(keys):
        _fail("INVALID_FIELDS", f"{name} has missing or unknown fields")


def _array(value, name, minimum=1, maximum=MAX_ITEMS):
    if not isinstance(value, list) or not minimum <= len(value) <= maximum:
        _fail("INVALID_ARRAY", f"{name} must contain {minimum}..{maximum} entries")
    return value


def _json_bytes(value):
    return (
        json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode() + b"\n"
    )


def _cache_integer(token):
    # Rust's unsigned fields reject -0. Python's int would silently fold it into 0.
    if token == "-0":
        _fail("INVALID_NUMBER", "negative zero in unsigned cache field")
    return int(token)


def _decode_json(data, *, cache=False):
    def unique_object(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                _fail("INVALID_JSON", "duplicate JSON object key")
            result[key] = value
        return result

    try:
        # Rust reads cache records as UTF-8. json.loads(bytes) also accepts
        # byte order marks and UTF-16/32, which would make broken refs reusable.
        if cache:
            data = data.decode("utf-8")
        return json.loads(
            data,
            parse_int=_cache_integer if cache else int,
            object_pairs_hook=unique_object,
            parse_constant=lambda _: _fail("INVALID_JSON", "non-finite JSON"),
        )
    except (UnicodeError, ValueError, RecursionError) as error:
        raise BuildError("INVALID_JSON", "invalid JSON document") from error


def schema_bytes():
    data = (
        importlib.resources.files(SCHEMA_PACKAGE).joinpath("asset-manifest-v0.1.json").read_bytes()
    )
    if not 0 < len(data) <= MAX_MANIFEST:
        _fail("INVALID_SCHEMA", "generated schema is empty or oversized")
    return data


def validate_manifest(value, schema=None):
    """Validate generated structure and the same semantic limits as Rust."""
    try:
        Draft202012Validator(
            _decode_json(schema if schema is not None else schema_bytes())
        ).validate(value)
    except ValidationError as error:
        raise BuildError(
            "MANIFEST_SCHEMA", f"manifest field {error.json_path} is invalid"
        ) from error
    _integer(value["version"]["major"], "version.major")
    _integer(value["version"]["minor"], "version.minor")
    _identifier(value["builder"]["name"], "builder.name")
    for digest in (
        value["build_key"],
        value["pack"]["sha256"],
        *(blob["sha256"] for blob in value["blobs"]),
    ):
        if HEX.fullmatch(digest) is None:
            _fail("MANIFEST_DIGEST", "digest must be lowercase hexadecimal SHA-256")
    if value["version"] != {"major": 0, "minor": 1} or value["required_features"]:
        _fail("MANIFEST_VERSION", "unsupported asset version or required feature")
    if (
        not value["builder"]["version"].isascii()
        or not 1 <= len(value["builder"]["version"]) <= 128
    ):
        _fail("MANIFEST_BUILDER", "builder version must be bounded nonempty ASCII")
    pack_bytes = _integer(value["pack"]["bytes"], "pack.bytes", 1, MAX_PACK)
    end = 0
    for blob in value["blobs"]:
        offset = _integer(blob["offset"], "blob.offset")
        length = _integer(blob["length"], "blob.length", 1, MAX_FRAME)
        width = _integer(blob["width"], "blob.width", 1, U32)
        height = _integer(blob["height"], "blob.height", 1, U32)
        if length > U64 - offset or width * height * 4 > MAX_RGBA:
            _fail("MANIFEST_BOUNDS", "blob range or decoded source budget is invalid")
    for blob in sorted(value["blobs"], key=lambda blob: blob["offset"]):
        if blob["offset"] != end:
            _fail("MANIFEST_BOUNDS", "blob ranges overlap or leave gaps")
        end += blob["length"]
    if end != pack_bytes:
        _fail("MANIFEST_BOUNDS", "blobs must exactly cover the pack")
    _validate_clips(value["clips"], blobs=value["blobs"])
    return value


def _recipe(value):
    _keys(value, {"clips"}, "recipe")
    _validate_clips(_array(value["clips"], "clips", maximum=256))
    return value


def _validate_clips(clips, *, blobs=None):
    """Recipes reference paths. Schema-checked manifests reference packed blobs."""
    kind = "RECIPE" if blobs is None else "MANIFEST"
    clip_ids = set()
    total_refs = 0
    for clip in clips:
        if blobs is None:
            _keys(clip, {"id", "native_fps", "durations_us", "variants"}, "clip")
            _keys(clip["native_fps"], {"num", "den"}, "native_fps")
        ident = _identifier(clip["id"], "clip.id")
        if ident in clip_ids:
            _fail(f"{kind}_DUPLICATE", "duplicate clip identifier")
        clip_ids.add(ident)
        for part in ("num", "den"):
            _integer(clip["native_fps"][part], f"native_fps.{part}", 1, U32)
        durations = _array(clip["durations_us"], "durations_us")
        total = 0
        for duration in durations:
            total += _integer(duration, "duration", 1)
            if total > U64:
                _fail(f"{kind}_DURATION", "clip duration overflows u64")
        variant_ids = set()
        for variant in _array(clip["variants"], "variants", maximum=32):
            if blobs is None:
                _keys(variant, {"id", "frames"}, "variant")
            ident = _identifier(variant["id"], "variant.id")
            if ident in variant_ids:
                _fail(f"{kind}_DUPLICATE", "duplicate variant identifier")
            variant_ids.add(ident)
            if blobs is None:
                frames = _array(variant["frames"], "frames")
                if len(frames) != len(durations):
                    _fail("RECIPE_SAMPLES", "variant frame count differs from clip durations")
                for path in frames:
                    _parts(path)
            else:
                _validate_blob_indices(variant, blobs, len(durations))
            total_refs += len(durations)
    # Every clip has at least one variant covering its entire timeline.
    # Bounding references therefore also bounds the number of samples.
    if total_refs > MAX_ITEMS:
        _fail(f"{kind}_COUNT", "timeline exceeds the aggregate sample/reference limit")


def _validate_blob_indices(variant, blobs, samples):
    width = _integer(variant["width"], "variant.width", 1, U32)
    height = _integer(variant["height"], "variant.height", 1, U32)
    indices = variant["frame_blob_indices"]
    if len(indices) != samples:
        _fail("MANIFEST_SAMPLES", "all variants must share the clip sample timeline")
    for index in indices:
        index = _integer(index, "frame_blob_index", 0, U32)
        if index >= len(blobs):
            _fail("MANIFEST_REFERENCE", "frame index is outside the blob table")
        blob = blobs[index]
        if (width, height) != (blob["width"], blob["height"]):
            _fail("MANIFEST_DIMENSIONS", "variant and referenced frame dimensions differ")


def _parts(value):
    if not isinstance(value, str) or "\\" in value or "\0" in value:
        _fail("SOURCE_PATH", "frame paths must be package-relative POSIX paths")
    parts = value.split("/")
    if any(part in ("", ".", "..") for part in parts):
        _fail("SOURCE_PATH", "absolute, empty and traversal path components are forbidden")
    return parts


@contextlib.contextmanager
def _fd(value):
    try:
        yield value
    finally:
        os.close(value)


def _leaf(parent, name, *, write=False, create=False, exclusive=False):
    flags = (os.O_RDWR if write else os.O_RDONLY) | NOFOLLOW
    if create:
        # First create exclusively, then open an existing inode without O_CREAT.
        # Concurrent O_CREAT|O_NOFOLLOW on macOS can spuriously return ENOENT.
        # Neither branch truncates or replaces shared catalog/lease inodes.
        try:
            fd = os.open(name, flags | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=parent)
        except FileExistsError:
            if exclusive:
                raise
            fd = os.open(name, flags, dir_fd=parent)
    else:
        fd = os.open(name, flags, dir_fd=parent)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        os.close(fd)
        _fail("NOT_REGULAR", "expected a regular file")
    return fd


def _directory(parent, name, create=False):
    if create:
        try:
            os.mkdir(name, 0o700, dir_fd=parent)
        except FileExistsError:
            pass
        else:
            os.fsync(parent)
    return os.open(name, DIRECTORY, dir_fd=parent)


def _root(path, create=False):
    path = Path(path).absolute()
    if ".." in path.parts:
        _fail("ROOT_PATH", "source/cache path must not contain parent traversal")
    current = os.open("/", DIRECTORY)
    try:
        for part in path.parts:
            if part in ("/", "."):
                continue
            child = _directory(current, part, create)
            os.close(current)
            current = child
        return path, current
    except BaseException:
        os.close(current)
        raise


def _identity(metadata):
    return (
        metadata.st_dev,
        metadata.st_ino,
        metadata.st_size,
        metadata.st_mtime_ns,
        metadata.st_ctime_ns,
    )


def _read(fd, limit):
    before = os.fstat(fd)
    if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= limit:
        _fail("FILE_BOUNDS", "file is empty, oversized or not regular")
    data = bytearray()
    while len(data) <= limit:
        chunk = os.read(fd, min(READ_SIZE, limit + 1 - len(data)))
        if not chunk:
            break
        data.extend(chunk)
    if len(data) != before.st_size or _identity(before) != _identity(os.fstat(fd)):
        _fail("SOURCE_CHANGED", "file changed while it was being read")
    return bytes(data)


def _snapshot(root_fd):
    files = {}
    total = 0
    entries = 0

    def walk(directory, prefix):
        nonlocal total, entries
        if len(prefix) > 64:
            _fail("SOURCE_BUDGET", "source tree nesting exceeds its bound")
        names = []
        with os.scandir(directory) as listing:
            for entry in listing:
                if entries >= MAX_ITEMS:
                    _fail("SOURCE_BUDGET", "source tree entry count exceeds its bound")
                entries += 1
                names.append(entry.name)
        for name in sorted(names, key=os.fsencode):
            metadata = os.stat(name, dir_fd=directory, follow_symlinks=False)
            relative = "/".join((*prefix, name))
            if stat.S_ISDIR(metadata.st_mode):
                files[relative + "/"] = (0, hashlib.sha256(b"directory").hexdigest())
                with _fd(_directory(directory, name)) as child:
                    walk(child, (*prefix, name))
            elif stat.S_ISREG(metadata.st_mode):
                with _fd(_leaf(directory, name)) as source:
                    before = os.fstat(source)
                    digest = hashlib.sha256()
                    count = 0
                    while True:
                        chunk = os.read(source, READ_SIZE)
                        if not chunk:
                            break
                        count += len(chunk)
                        total += len(chunk)
                        if total > MAX_PACK:
                            _fail(
                                "SOURCE_BUDGET",
                                "source tree exceeds the bounded prebuild input budget",
                            )
                        digest.update(chunk)
                    if count != before.st_size or _identity(before) != _identity(os.fstat(source)):
                        _fail("SOURCE_CHANGED", "source tree changed while hashing")
                    files[relative] = (count, digest.hexdigest())
            else:
                _fail("SOURCE_TYPE", "source tree contains a symlink or nonregular file")

    walk(root_fd, ())
    return files


@contextlib.contextmanager
def _open_source(root, path):
    parts = _parts(path)
    with contextlib.ExitStack() as stack:
        for part in parts[:-1]:
            root = stack.enter_context(_fd(_directory(root, part)))
        yield stack.enter_context(_fd(_leaf(root, parts[-1])))


def _source_bytes(root_fd, path, snapshot, limit=MAX_SOURCE_PNG):
    if path not in snapshot:
        _fail("SOURCE_MISSING", "referenced PNG is not a regular file in the source snapshot")
    with _open_source(root_fd, path) as leaf:
        data = _read(leaf, limit)
    if (len(data), hashlib.sha256(data).hexdigest()) != snapshot[path]:
        _fail("SOURCE_CHANGED", "referenced PNG changed after the source snapshot")
    return data


def _png(data, *, normalized=False, builtin=False):
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        _fail("PNG_FORMAT", "source is not a PNG")
    # Only the private generators may supply final PNGs. Require a single
    # noninterlaced RGBA8 header, IDAT chunks and IEND, with no metadata.
    ready = (
        builtin
        and len(data) <= MAX_FRAME
        and data[8:16] == b"\0\0\0\rIHDR"
        and data[24:29] == b"\x08\x06\0\0\0"
    )
    offset = 8
    while offset < len(data):
        if len(data) - offset < 12:
            _fail("PNG_FORMAT", "truncated PNG chunk")
        length = struct.unpack_from(">I", data, offset)[0]
        kind = data[offset + 4 : offset + 8]
        end = offset + 12 + length
        if end > len(data) or kind in (b"acTL", b"fcTL", b"fdAT"):
            _fail("PNG_FORMAT", "truncated or animated PNG is not supported")
        stored_crc = struct.unpack_from(">I", data, end - 4)[0]
        if zlib.crc32(memoryview(data)[offset + 4 : end - 4]) & 0xFFFFFFFF != stored_crc:
            _fail("PNG_CRC", "PNG chunk checksum is invalid")
        if kind == b"IEND":
            if length or end != len(data):
                _fail("PNG_FORMAT", "PNG has trailing data or malformed IEND")
            break
        if offset != 8 and kind != b"IDAT":
            ready = False
        offset = end
    else:
        _fail("PNG_FORMAT", "PNG has no IEND")
    try:
        # The warnings filter can be process-wide. Serialize both opens
        # (including Pillow's bomb check) and let pixel decoding overlap.
        with _PNG_OPEN, warnings.catch_warnings():
            warnings.simplefilter("error", Image.DecompressionBombWarning)
            with Image.open(io.BytesIO(data), formats=["PNG"]) as image:
                width, height = image.size
                if width == 0 or height == 0 or width * height * 4 > MAX_RGBA:
                    _fail("PNG_BUDGET", "decoded PNG source exceeds the pixel budget")
                if image.n_frames != 1 or getattr(image, "is_animated", False):
                    _fail("PNG_ANIMATED", "APNG is not an accepted source")
                if normalized and (image.mode != "RGBA" or data[24:26] != b"\x08\x06"):
                    _fail("PNG_PROFILE", "cached PNG must use RGBA8")
                image.verify()
            decoded = Image.open(io.BytesIO(data), formats=["PNG"])
        with decoded:
            decoded.load()
            if normalized:
                return width, height
            if ready and decoded.mode == "RGBA":
                return data, width, height
            clean = decoded.convert("RGBA")
        clean.info.clear()
        output = io.BytesIO()
        clean.save(output, format="PNG", compress_level=9, optimize=False)
        encoded = output.getvalue()
        if len(encoded) > MAX_FRAME:
            _fail("PNG_BUDGET", "normalized PNG exceeds the encoded frame budget")
        return encoded, width, height
    except (
        OSError,
        ValueError,
        SyntaxError,
        Image.DecompressionBombError,
        Image.DecompressionBombWarning,
    ) as error:
        raise BuildError("PNG_DECODE", "PNG verification or decode failed") from error


def _field(digest, name, data):
    for value in (name.encode(), data):
        digest.update(len(value).to_bytes(8, "big"))
        digest.update(value)


def _builtin_key(identity):
    # Keep 160 input bits and a 96-bit domain check in the existing 64 hex
    # digits. This identifies publisher output, not an authenticated writer.
    tag = hashlib.sha256(b"paneskin-builtin-key-v1\0" + bytes.fromhex(identity))
    return identity + tag.hexdigest()[:24]


def _is_builtin_key(key):
    return HEX.fullmatch(key) is not None and key == _builtin_key(key[:40])


def _build_lock_name(key):
    # Never unlink a lock inode another builder might already have open.
    # Only the new, independently recognizable keys share these 256 locks.
    return f"builtin-{key[:2]}.lock" if _is_builtin_key(key) else f"{key}.lock"


def _build_key(snapshot, recipe, schema, *, builtin=False):
    digest = hashlib.sha256()
    # A manual --source build must never adopt a retireable built-in ref,
    # even for a byte-identical generated tree. Built-ins can still share keys.
    domain = b"paneskin-builtin-input-v1" if builtin else b"paneskin-prebuild-input-v1"
    _field(digest, "format", domain)
    for path, (length, sha) in sorted(snapshot.items()):
        _field(digest, "source-path", os.fsencode(path))
        _field(digest, "source-length", length.to_bytes(8, "big"))
        _field(digest, "source-sha256", bytes.fromhex(sha))
    _field(digest, "recipe", recipe)
    _field(digest, "schema", schema)
    _toolchain_fields(digest)
    key = digest.hexdigest()
    if builtin:
        return _builtin_key(key[:40])
    if _is_builtin_key(key):
        _fail("BUILD_KEY_RESERVED", "manual input digest falls in the reserved built-in domain")
    return key


def _toolchain_fields(digest):
    _field(digest, "builder", Path(__file__).read_bytes())
    _field(digest, "png-plugin", Path(PngImagePlugin.__file__).read_bytes())
    _field(
        digest,
        "versions",
        _json_bytes(
            {
                "builder": VERSION,
                "python": list(sys.version_info[:3]),
                "pillow": PILLOW_VERSION,
                "pillow_zlib": features.version_codec("zlib"),
                "pillow_zlib_ng": features.version_feature("zlib_ng"),
                "jsonschema": importlib.metadata.version("jsonschema"),
                "zlib_build": zlib.ZLIB_VERSION,
                "zlib_runtime": zlib.ZLIB_RUNTIME_VERSION,
                "encoder": ENCODER_OPTIONS,
            }
        ),
    )


def _write_all(fd, data):
    view = memoryview(data)
    while view:
        written = os.write(fd, view)
        if written == 0:
            _fail("WRITE_ZERO", "file write made no progress")
        view = view[written:]


def _write_new(parent, name, data):
    with _fd(_leaf(parent, name, write=True, create=True, exclusive=True)) as output:
        _write_all(output, data)
        os.fsync(output)


@contextlib.contextmanager
def _temporary_json(parent, raw):
    name = f".{uuid.uuid4().hex}.json"
    fd = _leaf(parent, name, write=True, create=True, exclusive=True)
    try:
        with _fd(fd):
            _write_all(fd, raw)
            os.fsync(fd)
        yield name
    finally:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(name, dir_fd=parent)


def _make_pack(stage, root_fd, snapshot, recipe, build_key):
    builtin = _is_builtin_key(build_key)
    blobs = []
    by_source = {}
    by_digest = {}
    clips = []
    pack_hash = hashlib.sha256()
    pack_bytes = 0

    def frame_index(frame):
        nonlocal pack_bytes
        # The full tree is hashed again before publication. Keep only indices,
        # never decoded pixels or encoded frames, across timeline samples.
        source = snapshot.get(frame)
        if source in by_source:
            return by_source[source]
        data = _source_bytes(root_fd, frame, snapshot)
        encoded, width, height = _png(data, builtin=True) if builtin else _png(data)
        sha = hashlib.sha256(encoded).hexdigest()
        if sha not in by_digest:
            if pack_bytes + len(encoded) > MAX_PACK or len(blobs) >= MAX_ITEMS:
                _fail("PACK_BUDGET", "generated pack exceeds its bounded budget")
            by_digest[sha] = len(blobs)
            blobs.append(
                {
                    "offset": pack_bytes,
                    "length": len(encoded),
                    "sha256": sha,
                    "width": width,
                    "height": height,
                }
            )
            _write_all(pack, encoded)
            pack_hash.update(encoded)
            pack_bytes += len(encoded)
        by_source[source] = by_digest[sha]
        return by_source[source]

    with _fd(_leaf(stage, "frames.bin", write=True, create=True, exclusive=True)) as pack:
        for clip in recipe["clips"]:
            variants = []
            for variant in clip["variants"]:
                indices = []
                size = None
                for frame in variant["frames"]:
                    index = frame_index(frame)
                    width, height = blobs[index]["width"], blobs[index]["height"]
                    if size is not None and size != (width, height):
                        _fail("RECIPE_DIMENSIONS", "variant PNG dimensions are not identical")
                    size = width, height
                    indices.append(index)
                variants.append(
                    {
                        "id": variant["id"],
                        "width": size[0],
                        "height": size[1],
                        "frame_blob_indices": indices,
                    }
                )
            clips.append({**clip, "variants": variants})
        os.fsync(pack)
    return {
        "format": "paneskin-assets",
        "version": {"major": 0, "minor": 1},
        "required_features": [],
        "png_profile": "rgba8",
        "build_key": build_key,
        "builder": {"name": "paneskin-prebuild", "version": VERSION},
        "pack": {"bytes": pack_bytes, "sha256": pack_hash.hexdigest()},
        "blobs": blobs,
        "clips": clips,
    }


@contextlib.contextmanager
def _pinned_object(root, artifact):
    with contextlib.ExitStack() as stack:
        objects = stack.enter_context(_fd(_directory(root, "objects")))
        try:
            object_fd = stack.enter_context(_fd(_directory(objects, artifact)))
        except FileNotFoundError as error:
            raise BuildError("ARTIFACT_MISSING", "referenced artifact is missing") from error
        try:
            lease = stack.enter_context(_fd(_leaf(object_fd, "lease.lock")))
        except (FileNotFoundError, BuildError) as error:
            raise BuildError("UNSAFE_LEASE", "artifact has no safe regular lease") from error
        metadata = os.fstat(lease)
        if metadata.st_size != 0 or metadata.st_nlink != 1:
            _fail("UNSAFE_LEASE", "artifact lease is not a dedicated empty lock file")
        try:
            fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise BuildError("ARTIFACT_BUSY", "artifact has an exclusive lease") from error
        yield object_fd, lease


@contextlib.contextmanager
def _object_data(object_fd):
    with contextlib.ExitStack() as stack:
        try:
            manifest = stack.enter_context(_fd(_leaf(object_fd, "manifest.json")))
            pack = stack.enter_context(_fd(_leaf(object_fd, "frames.bin")))
        except FileNotFoundError as error:
            raise BuildError("ARTIFACT_MISSING_DATA", "artifact data file is missing") from error
        yield manifest, pack


def _read_blob(pack_fd, blob):
    length = blob["length"]
    data = os.pread(pack_fd, length, blob["offset"])
    if not data:
        _fail("PACK_EOF", "frame ended before its indexed length")
    if len(data) == length:
        return data
    partial = bytearray(data)
    while len(partial) < length:
        chunk = os.pread(pack_fd, length - len(partial), blob["offset"] + len(partial))
        if not chunk:
            _fail("PACK_EOF", "frame ended before its indexed length")
        partial.extend(chunk)
    return bytes(partial)


def _check_frame(data, blob):
    if _png(data, normalized=True) != (blob["width"], blob["height"]):
        _fail("FRAME_DIMENSIONS", "decoded frame dimensions differ from manifest")


def _check_opened(artifact, manifest_fd, pack_fd, schema):
    raw = _read(manifest_fd, MAX_MANIFEST)
    if hashlib.sha256(raw).hexdigest() != artifact:
        _fail("MANIFEST_HASH", "artifact manifest does not match its content identity")
    manifest = validate_manifest(_decode_json(raw, cache=True), schema)
    before = os.fstat(pack_fd)
    if before.st_size != manifest["pack"]["bytes"]:
        _fail("PACK_LENGTH", "pack length differs from manifest")
    digest = hashlib.sha256()
    # Validation proved exact coverage. Hash in physical order even for
    # reordered and unreferenced blobs, reading each byte just once.
    blobs = sorted(manifest["blobs"], key=lambda blob: blob["offset"])
    bad_frame = False
    with frame_jobs(4 if before.st_size >= 1024**2 else 1) as submit:
        for blob in blobs:
            data = _read_blob(pack_fd, blob)
            digest.update(data)
            if hashlib.sha256(data).hexdigest() != blob["sha256"]:
                bad_frame = True
            if not bad_frame:
                submit(_check_frame, data, blob)
        if digest.hexdigest() != manifest["pack"]["sha256"]:
            _fail("PACK_HASH", "whole pack digest differs from manifest")
        if bad_frame:
            _fail("FRAME_HASH", "frame digest differs from manifest")
    if _identity(before) != _identity(os.fstat(pack_fd)):
        _fail("PACK_CHANGED", "pack changed while checking")
    return manifest


def _artifact_info(artifact, manifest):
    return {
        "artifact_id": artifact,
        "build_key": manifest["build_key"],
        "pack_bytes": manifest["pack"]["bytes"],
        "blobs": len(manifest["blobs"]),
    }


def _check_selected(root, catalog, artifact, build_key, schema):
    # Both check and warm reuse hold the catalog from lookup until the lease
    # pins the selected object. Only the lease spans hashing and pixel decode.
    with (
        _pinned_object(root, artifact) as (object_fd, _lease),
        _object_data(object_fd) as (manifest_fd, pack_fd),
    ):
        fcntl.flock(catalog, fcntl.LOCK_UN)
        manifest = _check_opened(artifact, manifest_fd, pack_fd, schema)
        if build_key is not None and manifest["build_key"] != build_key:
            _fail("REF_BUILD_KEY", "cache ref points to a different build input")
        return _artifact_info(artifact, manifest)


def check(cache, artifact=None, *, build_key=None):
    if (artifact is None) == (build_key is None):
        _fail("CHECK_SELECTION", "provide exactly one artifact or build key")
    selected = artifact if artifact is not None else build_key
    if not isinstance(selected, str) or HEX.fullmatch(selected) is None:
        _fail(
            "ARTIFACT_ID" if artifact is not None else "BUILD_KEY",
            "selection must be a lowercase SHA-256 identity",
        )
    schema = schema_bytes()
    _, root_fd = _root(cache)
    with _fd(root_fd) as root, _fd(_leaf(root, "catalog.lock")) as catalog:
        fcntl.flock(catalog, fcntl.LOCK_SH)
        if build_key is not None:
            with _fd(_directory(root, "refs")) as refs:
                artifact = _read_ref(refs, build_key)
        info = _check_selected(root, catalog, artifact, build_key, schema)
    return {**info, "checked": True}


def _confirm_snapshot(source_root, source_fd, snapshot):
    _, current_fd = _root(source_root)
    with _fd(current_fd):
        current = os.fstat(current_fd)
    pinned = os.fstat(source_fd)
    if (current.st_dev, current.st_ino) != (pinned.st_dev, pinned.st_ino) or _snapshot(
        source_fd
    ) != snapshot:
        _fail("SOURCE_CHANGED", "source tree changed before publication")


REPAIRABLE = frozenset(
    {
        "INVALID_JSON",
        "INVALID_FIELDS",
        "INVALID_NUMBER",
        "INVALID_ID",
        "FILE_BOUNDS",
        "REF_ARTIFACT",
        "REF_BUILD_KEY",
        "ARTIFACT_MISSING",
        "ARTIFACT_MISSING_DATA",
        "MANIFEST_HASH",
        "MANIFEST_SCHEMA",
        "MANIFEST_VERSION",
        "MANIFEST_BUILDER",
        "MANIFEST_DIGEST",
        "MANIFEST_BOUNDS",
        "MANIFEST_DUPLICATE",
        "MANIFEST_DURATION",
        "MANIFEST_SAMPLES",
        "MANIFEST_REFERENCE",
        "MANIFEST_DIMENSIONS",
        "MANIFEST_COUNT",
        "PACK_LENGTH",
        "PACK_HASH",
        "PACK_EOF",
        "PACK_CHANGED",
        "FRAME_HASH",
        "FRAME_DIMENSIONS",
        "PNG_FORMAT",
        "PNG_CRC",
        "PNG_BUDGET",
        "PNG_ANIMATED",
        "PNG_PROFILE",
        "PNG_DECODE",
        "SOURCE_CHANGED",
    }
)


def _repairable(error):
    return isinstance(error, BuildError) and error.code in REPAIRABLE


def _read_ref(refs, build_key):
    try:
        with _fd(_leaf(refs, f"{build_key}.json")) as ref:
            value = _decode_json(_read(ref, 256), cache=True)
    except FileNotFoundError as error:
        raise BuildError("REF_MISSING", "build reference is missing") from error
    _keys(value, {"artifact_id"}, "cache ref")
    artifact = value["artifact_id"]
    if not isinstance(artifact, str) or HEX.fullmatch(artifact) is None:
        _fail("REF_ARTIFACT", "cache ref has an invalid artifact identity")
    return artifact


def _reuse_ref(root, refs, catalog, build_key, schema):
    fcntl.flock(catalog, fcntl.LOCK_SH)
    try:
        artifact = _read_ref(refs, build_key)
        return _check_selected(root, catalog, artifact, build_key, schema), False
    except BuildError as error:
        if error.code == "REF_MISSING":
            return None, False
        if not _repairable(error):
            raise
        return None, True
    finally:
        fcntl.flock(catalog, fcntl.LOCK_UN)


def _uncertain(artifact):
    return BuildError(
        "REF_DURABILITY_UNCERTAIN",
        f"ref switched but durability confirmation failed; artifact_id={artifact}; read it back with check",
        artifact_id=artifact,
    )


def _replace_ref(refs, temporary, build_key, artifact):
    os.replace(temporary, f"{build_key}.json", src_dir_fd=refs, dst_dir_fd=refs)
    try:
        os.fsync(refs)
    except OSError as error:
        raise _uncertain(artifact) from error


def _ref_selected(refs, build_key, identity):
    try:
        selected = os.stat(f"{build_key}.json", dir_fd=refs, follow_symlinks=False)
    except FileNotFoundError:
        return False
    except OSError:
        return None
    return (selected.st_dev, selected.st_ino) == identity


def _commit_ref(refs, temporary, build_key, artifact):
    candidate = os.stat(temporary, dir_fd=refs, follow_symlinks=False)
    identity = candidate.st_dev, candidate.st_ino
    try:
        _replace_ref(refs, temporary, build_key, artifact)
    except BaseException as error:
        # A wrapper/fault may fail after replace but before reporting success.
        # The unique temporary inode is an unambiguous commit witness, even
        # when old and new ref contents contain the same artifact ID.
        if _ref_selected(refs, build_key, identity) is not False:
            if isinstance(error, BuildError) and error.code == "REF_DURABILITY_UNCERTAIN":
                raise
            uncertain = _uncertain(artifact)
            uncertain.exit_code = _interruption_exit(error)
            raise uncertain from error
        raise


def _same_pinned_object(objects, artifact, object_fd, lease):
    current = os.stat(artifact, dir_fd=objects, follow_symlinks=False)
    pinned = os.fstat(object_fd)
    current_lease = os.stat("lease.lock", dir_fd=object_fd, follow_symlinks=False)
    pinned_lease = os.fstat(lease)
    same_object = (current.st_dev, current.st_ino) == (pinned.st_dev, pinned.st_ino)
    same_lease = (current_lease.st_dev, current_lease.st_ino) == (
        pinned_lease.st_dev,
        pinned_lease.st_ino,
    )
    if not same_object or not same_lease or pinned_lease.st_size != 0 or pinned_lease.st_nlink != 1:
        _fail("UNSAFE_LEASE", "artifact or lease identity changed while checking")


def _repair_shape(object_fd, *, staging=False):
    allowed = {"lease.lock", "manifest.json", "frames.bin"}
    names = set()
    with os.scandir(object_fd) as entries:
        for entry in entries:
            if len(names) >= 3 or entry.name not in allowed:
                _fail(
                    "UNSAFE_ARTIFACT",
                    "artifact contains unrecognized entries; automatic replacement refused",
                )
            if not entry.is_file(follow_symlinks=False):
                _fail(
                    "UNSAFE_ARTIFACT",
                    "artifact contains nonregular entries; automatic replacement refused",
                )
            names.add(entry.name)
    if not staging and "lease.lock" not in names:
        _fail("UNSAFE_LEASE", "artifact has no recognized lease")
    return names


def _clear_quarantine(quarantine, name, object_fd, *, resumable=False):
    # Only these fixed known leaves are removed, without recursion or following
    # symlinks. Unpublished stages require the build lock. Objects require a lease and
    # either catalog EX (repair) or the build-key lock (retirement).
    for leaf in ("manifest.json", "frames.bin", "lease.lock"):
        if resumable and leaf != "manifest.json":
            # Persist the preceding removal before shortening the set of
            # leaves that identifies an interrupted retirement.
            os.fsync(object_fd)
        try:
            os.unlink(leaf, dir_fd=object_fd)
        except FileNotFoundError:
            pass
    os.rmdir(name, dir_fd=quarantine)
    os.fsync(quarantine)


def _inode_at(parent, name):
    try:
        value = os.stat(name, dir_fd=parent, follow_symlinks=False)
    except FileNotFoundError:
        return None
    return value.st_dev, value.st_ino


def _rollback_object(
    objects, staging, stage_name, quarantine, displaced, artifact, old_identity, new_identity
):
    try:
        canonical = _inode_at(objects, artifact)
        isolated = _inode_at(quarantine, displaced)
        if isolated is None and canonical == old_identity:
            return  # The isolation rename never happened.
        if isolated != old_identity:
            raise OSError("isolated object identity is uncertain")
        if canonical == new_identity:
            if _inode_at(staging, stage_name) is not None:
                raise OSError("replacement staging name is unexpectedly occupied")
            os.rename(artifact, stage_name, src_dir_fd=objects, dst_dir_fd=staging)
        elif canonical is not None:
            raise OSError("canonical object has an unexpected identity")
        os.rename(displaced, artifact, src_dir_fd=quarantine, dst_dir_fd=objects)
    except OSError as error:
        raise BuildError(
            "OBJECT_RECOVERY_UNCERTAIN_REF_UNCHANGED",
            f"object recovery is uncertain; ref unchanged; artifact_id={artifact}; inspect objects/{artifact} and .quarantine/{displaced}",
            artifact_id=artifact,
        ) from error
    try:
        os.fsync(objects)
        os.fsync(staging)
        os.fsync(quarantine)
    except OSError as error:
        raise BuildError(
            "OBJECT_ROLLBACK_DURABILITY_UNCERTAIN",
            f"old object name restored but directory durability is uncertain; ref unchanged; artifact_id={artifact}",
            artifact_id=artifact,
        ) from error


def _interruption_exit(error):
    if isinstance(error, KeyboardInterrupt):
        return 130
    if isinstance(error, SystemExit) and type(error.code) is int and 1 <= error.code <= 255:
        return error.code
    return getattr(error, "exit_code", 1)


def _publish(
    root, objects, refs, staging, catalog, stage_name, artifact, build_key, ref_name, schema
):
    fcntl.flock(catalog, fcntl.LOCK_EX)
    try:
        try:
            os.stat(artifact, dir_fd=objects, follow_symlinks=False)
        except FileNotFoundError:
            os.rename(stage_name, artifact, src_dir_fd=staging, dst_dir_fd=objects)
            os.fsync(staging)
            os.fsync(objects)
            _commit_ref(refs, ref_name, build_key, artifact)
            return False, False
        with _pinned_object(root, artifact) as (old, lease):
            fcntl.flock(catalog, fcntl.LOCK_UN)
            corrupt = False
            try:
                with _object_data(old) as (manifest, pack):
                    _check_opened(artifact, manifest, pack, schema)
            except BuildError as error:
                if not _repairable(error):
                    raise
                corrupt = True
            finally:
                fcntl.flock(catalog, fcntl.LOCK_EX)
            _same_pinned_object(objects, artifact, old, lease)
            if not corrupt:
                _commit_ref(refs, ref_name, build_key, artifact)
                return True, False
            _repair_shape(old)
            try:
                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise BuildError(
                    "ARTIFACT_BUSY",
                    "damaged artifact is in use; stop its readers before rebuilding",
                ) from error
            with _fd(_directory(root, ".quarantine", True)) as quarantine:
                # One bounded isolation slot, shared under catalog EX. A prior
                # failed cleanup is preserved for inspection, never accumulated.
                with os.scandir(quarantine) as entries:
                    if next(entries, None) is not None:
                        _fail(
                            "QUARANTINE_PENDING",
                            "prior recovery needs inspection in cache/.quarantine",
                        )
                displaced = uuid.uuid4().hex
                old_identity = (os.fstat(old).st_dev, os.fstat(old).st_ino)
                new_identity = _inode_at(staging, stage_name)
                ref_identity = _inode_at(refs, ref_name)
                if new_identity is None or ref_identity is None:
                    _fail(
                        "STAGING_CHANGED", "replacement stage or ref disappeared before publication"
                    )
                pending = None
                try:
                    os.rename(artifact, displaced, src_dir_fd=objects, dst_dir_fd=quarantine)
                    os.fsync(objects)
                    os.fsync(quarantine)
                    os.rename(stage_name, artifact, src_dir_fd=staging, dst_dir_fd=objects)
                    os.fsync(staging)
                    os.fsync(objects)
                    try:
                        _commit_ref(refs, ref_name, build_key, artifact)
                    except BuildError as error:
                        if error.code != "REF_DURABILITY_UNCERTAIN":
                            raise
                        pending = error  # New ref may already be selected: never roll back.
                except BaseException as error:
                    # Python may be interrupted immediately after a successful
                    # rename, before any following assignment. The ref inode,
                    # not a Python flag, decides whether rollback is allowed.
                    selected = _ref_selected(refs, build_key, ref_identity)
                    if selected is not False:
                        raise BuildError(
                            "REF_DURABILITY_UNCERTAIN",
                            f"ref selection or durability is uncertain; replacement retained; artifact_id={artifact}; inspect .quarantine/{displaced} and run check",
                            artifact_id=artifact,
                            exit_code=_interruption_exit(error),
                        ) from error
                    if not isinstance(error, Exception):
                        raise BuildError(
                            "OBJECT_PUBLICATION_INTERRUPTED_REF_UNCHANGED",
                            f"publication interrupted; ref unchanged; object availability requires inspection; artifact_id={artifact}; inspect objects/{artifact} and .quarantine/{displaced}",
                            artifact_id=artifact,
                            exit_code=_interruption_exit(error),
                        ) from error
                    _rollback_object(
                        objects,
                        staging,
                        stage_name,
                        quarantine,
                        displaced,
                        artifact,
                        old_identity,
                        new_identity,
                    )
                    raise
                try:
                    _clear_quarantine(quarantine, displaced, old)
                except (OSError, BuildError) as error:
                    if pending is None:
                        raise BuildError(
                            "PUBLISHED_QUARANTINE_CLEANUP_FAILED",
                            f"replacement published but quarantine cleanup failed; artifact_id={artifact}; inspect .quarantine/{displaced}",
                            artifact_id=artifact,
                        ) from error
                if pending is not None:
                    raise pending
                return False, True
    finally:
        fcntl.flock(catalog, fcntl.LOCK_UN)


def build(source, cache, *, _builtin=False):
    source = Path(source).absolute()
    if source.is_symlink():
        _fail("SOURCE_SYMLINK", "recipe must not be a symbolic link")
    source_root, source_fd = _root(source.parent)
    cache_path = Path(cache).absolute()
    if cache_path.is_relative_to(source_root):
        os.close(source_fd)
        _fail("CACHE_IN_SOURCE", "cache must be outside the source tree")
    with _fd(source_fd) as source_fd:
        snapshot = _snapshot(source_fd)
        raw_recipe = _source_bytes(source_fd, source.name, snapshot, MAX_MANIFEST)
        recipe = _recipe(_decode_json(raw_recipe))
        schema = schema_bytes()
        build_key = _build_key(snapshot, raw_recipe, schema, builtin=_builtin)
        cache_path, cache_fd = _root(cache_path, create=True)
        with contextlib.ExitStack() as stack:
            root = stack.enter_context(_fd(cache_fd))
            objects = stack.enter_context(_fd(_directory(root, "objects", True)))
            refs = stack.enter_context(_fd(_directory(root, "refs", True)))
            locks = stack.enter_context(_fd(_directory(root, "locks", True)))
            staging = stack.enter_context(_fd(_directory(root, ".staging", True)))
            catalog = stack.enter_context(_fd(_leaf(root, "catalog.lock", write=True, create=True)))
            build_lock = stack.enter_context(
                _fd(_leaf(locks, _build_lock_name(build_key), write=True, create=True))
            )
            fcntl.flock(build_lock, fcntl.LOCK_EX)
            if _builtin:
                # Retirement only opens existing stripes. Persist the lock
                # name before the first recoverable object can appear.
                os.fsync(locks)
            existing, damaged_ref = _reuse_ref(root, refs, catalog, build_key, schema)
            if existing is not None:
                _confirm_snapshot(source_root, source_fd, snapshot)
                try:
                    os.fsync(refs)
                    os.fsync(root)
                except OSError as error:
                    raise _uncertain(existing["artifact_id"]) from error
                return {**existing, "cache": str(cache_path), "reused": True, "repaired": False}
            stage_name = uuid.uuid4().hex
            if _builtin:
                stage_name = f"builtin-{build_key}-{stage_name}"
            os.mkdir(stage_name, 0o700, dir_fd=staging)
            try:
                with _fd(_directory(staging, stage_name)) as stage:
                    manifest = _make_pack(stage, source_fd, snapshot, recipe, build_key)
                    validate_manifest(manifest, schema)
                    raw_manifest = _json_bytes(manifest)
                    if len(raw_manifest) > MAX_MANIFEST:
                        _fail("MANIFEST_BUDGET", "generated manifest exceeds the metadata budget")
                    artifact = hashlib.sha256(raw_manifest).hexdigest()
                    _write_new(stage, "manifest.json", raw_manifest)
                    _write_new(stage, "lease.lock", b"")
                    os.fsync(stage)
                    with _object_data(stage) as (stage_manifest, stage_pack):
                        _check_opened(artifact, stage_manifest, stage_pack, schema)
                _confirm_snapshot(source_root, source_fd, snapshot)
                with _temporary_json(refs, _json_bytes({"artifact_id": artifact})) as ref_name:
                    reused, repaired_object = _publish(
                        root,
                        objects,
                        refs,
                        staging,
                        catalog,
                        stage_name,
                        artifact,
                        build_key,
                        ref_name,
                        schema,
                    )
                try:
                    os.fsync(root)
                except OSError as error:
                    raise _uncertain(artifact) from error
            finally:
                try:
                    shutil.rmtree(stage_name, dir_fd=staging)
                except FileNotFoundError:
                    pass
    return {
        **_artifact_info(artifact, manifest),
        "cache": str(cache_path),
        "reused": reused,
        "repaired": damaged_ref or repaired_object,
    }


def main(argv=None):
    from paneskin_builtin import BUILTINS, build_builtin

    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build_parser = commands.add_parser(
        "build", help="explicitly normalize and publish local PNG assets"
    )
    build_input = build_parser.add_mutually_exclusive_group(required=True)
    build_input.add_argument("--source", type=Path)
    build_input.add_argument("--theme", choices=BUILTINS)
    build_parser.add_argument("--expected-source-stamp", help=argparse.SUPPRESS)
    build_parser.add_argument("--cache", type=Path, required=True)
    check_parser = commands.add_parser("check", help="read-only full artifact verification")
    check_parser.add_argument("--cache", type=Path, required=True)
    selection = check_parser.add_mutually_exclusive_group(required=True)
    selection.add_argument("--artifact")
    selection.add_argument("--build-key")
    args = parser.parse_args(argv)
    try:
        if args.command == "check":
            result = check(args.cache, args.artifact, build_key=args.build_key)
        elif args.theme is not None:
            result = build_builtin(
                args.theme, args.cache, expected_stamp=args.expected_source_stamp
            )
        else:
            if args.expected_source_stamp is not None:
                build_parser.error("--expected-source-stamp requires --theme")
            result = build(args.source, args.cache)
    except (BuildError, OSError) as error:
        code = error.code if isinstance(error, BuildError) else "IO"
        print(f"[PaneSkin prebuild] {code}: {error}", file=sys.stderr)
        return error.exit_code if isinstance(error, BuildError) else 1
    except KeyboardInterrupt:
        print(
            "[PaneSkin prebuild] INTERRUPTED: build interrupted; inspect cache before retrying",
            file=sys.stderr,
        )
        return 130
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    # Share this module with the lazy built-in builder when run via -m.
    sys.modules.setdefault("paneskin_prebuild", sys.modules[__name__])
    raise SystemExit(main())
