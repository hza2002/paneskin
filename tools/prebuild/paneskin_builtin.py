"""Explicit population of the installed Huawei theme cache."""

from __future__ import annotations

import contextlib
import errno
import fcntl
import hashlib
from pathlib import Path
import os
import re
import tempfile
import uuid

import paneskin_prebuild as cache_io

PROFILE_NAMES = ("dark_full", "dark_mark", "light_full", "light_mark")
SELECTION = "huawei.json"
SELECTION_LIMIT = 4096


def _source_bytes(root, relative, limit):
    parts = cache_io._parts(relative)
    with contextlib.ExitStack() as stack:
        for part in parts[:-1]:
            root = stack.enter_context(cache_io._fd(cache_io._directory(root, part)))
        descriptor = stack.enter_context(cache_io._fd(cache_io._leaf(root, parts[-1])))
        return cache_io._read(descriptor, limit)


def source_stamp():
    _, package = cache_io._root(Path(__file__).resolve().parent)
    with cache_io._fd(package) as root:
        listing = _source_bytes(root, "paneskin_prebuild_data/huawei-inputs.txt", 4096)
        try:
            paths = listing.decode("utf-8").removesuffix("\n").split("\n")
        except UnicodeDecodeError as error:
            raise cache_io.BuildError("THEME_SOURCE_LIST", "invalid UTF-8 source list") from error
        if (
            not listing.endswith(b"\n")
            or b"\r" in listing
            or len(paths) > 64
            or len(paths) != len(set(paths))
        ):
            cache_io._fail("THEME_SOURCE_LIST", "invalid Huawei source list")

        digest = hashlib.sha256()
        cache_io._field(digest, "format", b"paneskin-builtin-source-v1")
        cache_io._field(digest, "source-list", listing)
        for path in paths:
            if not all(re.fullmatch(r"[A-Za-z0-9_.-]+", part) for part in cache_io._parts(path)):
                cache_io._fail("THEME_SOURCE_LIST", "invalid Huawei source path")
            cache_io._field(digest, "path", path.encode("utf-8"))
            cache_io._field(digest, "content", _source_bytes(root, path, cache_io.MAX_MANIFEST))
        return digest.hexdigest()


def _toolchain_fingerprint():
    digest = hashlib.sha256()
    cache_io._field(digest, "format", b"paneskin-builtin-toolchain-v1")
    cache_io._field(digest, "schema", cache_io.schema_bytes())
    cache_io._field(digest, "builtin-builder", Path(__file__).read_bytes())
    cache_io._toolchain_fields(digest)
    return digest.hexdigest()


def _digest(value):
    return isinstance(value, str) and cache_io.HEX.fullmatch(value) is not None


def _read_selection(directory):
    try:
        with cache_io._fd(cache_io._leaf(directory, SELECTION)) as descriptor:
            selection = cache_io._decode_json(cache_io._read(descriptor, SELECTION_LIMIT))
        cache_io._keys(
            selection, {"version", "source_stamp", "toolchain_fingerprint", "profiles"}, "selection"
        )
        cache_io._integer(selection["version"], "selection version", 1, 1)
        cache_io._keys(selection["profiles"], PROFILE_NAMES, "selection profiles")
        if not all(
            _digest(value)
            for value in (
                selection["source_stamp"],
                selection["toolchain_fingerprint"],
                *selection["profiles"].values(),
            )
        ):
            return None
        if len(set(selection["profiles"].values())) != len(PROFILE_NAMES):
            return None
        return selection
    except FileNotFoundError:
        return None
    except cache_io.BuildError as error:
        if error.code not in {"FILE_BOUNDS", "INVALID_JSON", "INVALID_FIELDS", "INVALID_NUMBER"}:
            raise
        return None


def _directory_identity(descriptor):
    info = os.fstat(descriptor)
    return info.st_dev, info.st_ino


def _confirm_cache(cache, root, themes):
    # Detect ordinary directory moves between path-based cache operations and
    # publication on pinned descriptors. These snapshots cannot defeat a
    # process with write access that changes paths between observations.
    try:
        _, descriptor = cache_io._root(cache)
        with cache_io._fd(descriptor) as current_root:
            if _directory_identity(current_root) == _directory_identity(root):
                with cache_io._fd(cache_io._directory(current_root, "themes")) as current_themes:
                    if _directory_identity(current_themes) == _directory_identity(themes):
                        return
    except OSError as error:
        if error.errno not in {errno.ENOENT, errno.ENOTDIR, errno.ELOOP}:
            raise
    cache_io._fail("THEME_CACHE_CHANGED", "Huawei cache directory changed during build")


@contextlib.contextmanager
def _cache_path_guard(cache, root, themes):
    _confirm_cache(cache, root, themes)
    try:
        yield
    finally:
        _confirm_cache(cache, root, themes)


def _warm_profiles(cache, root, themes, profiles):
    valid = True
    for key in profiles.values():
        try:
            with _cache_path_guard(cache, root, themes):
                cache_io.check(cache, build_key=key)
        except FileNotFoundError:
            valid = False
        except cache_io.BuildError as error:
            if error.code == "SOURCE_CHANGED":
                raise
            if error.code != "REF_MISSING" and not cache_io._repairable(error):
                raise
            valid = False
    return valid


def _publish_selection(directory, selection):
    temporary = f".{uuid.uuid4().hex}.json"
    raw = cache_io._json_bytes(selection)
    if len(raw) > SELECTION_LIMIT:
        cache_io._fail("THEME_SELECTION_BOUNDS", "theme selection exceeds its size limit")
    try:
        cache_io._write_new(directory, temporary, raw)
        candidate = cache_io._inode_at(directory, temporary)
        try:
            os.replace(temporary, SELECTION, src_dir_fd=directory, dst_dir_fd=directory)
            os.fsync(directory)
        except BaseException as error:
            # Check the inode rather than an assignment after replace. An
            # interruption can arrive immediately after the rename commits.
            try:
                committed = cache_io._inode_at(directory, SELECTION) == candidate
            except OSError:
                committed = True
            if committed:
                raise cache_io.BuildError(
                    "THEME_SELECTION_DURABILITY_UNCERTAIN",
                    "Huawei selection may already have changed; re-run build to validate it",
                    exit_code=cache_io._interruption_exit(error),
                ) from error
            raise
    finally:
        try:
            os.unlink(temporary, dir_fd=directory)
        except FileNotFoundError:
            pass


def _generate(output, *, scheme, layout):
    from paneskin_prebuild_data.huawei.build import generate

    try:
        return generate(output, scheme=scheme, layout=layout)
    except (ValueError, RuntimeError) as error:
        raise cache_io.BuildError("THEME_GENERATION_FAILED", str(error)) from error


def build_huawei(cache, *, expected_stamp=None):
    """Prepare all four Huawei profiles and commit them as one selection."""
    stamp = source_stamp()
    if expected_stamp is not None and stamp != expected_stamp:
        cache_io._fail("THEME_SOURCE_MISMATCH", "installed Huawei source does not match PaneSkin")
    cache, cache_fd = cache_io._root(cache, create=True)
    with (
        cache_io._fd(cache_fd) as root,
        cache_io._fd(cache_io._directory(root, "locks", True)) as locks,
        cache_io._fd(cache_io._leaf(locks, "theme-huawei.lock", write=True, create=True)) as lock,
    ):
        # Theme → per-build → catalog. Bulk work only takes the theme lock.
        fcntl.flock(lock, fcntl.LOCK_EX)
        toolchain = _toolchain_fingerprint()
        metadata = {"theme": "huawei", "cache": str(cache), "selection": f"themes/{SELECTION}"}
        selection = {
            "version": 1,
            "source_stamp": stamp,
            "toolchain_fingerprint": toolchain,
            "profiles": {},
        }
        with cache_io._fd(cache_io._directory(root, "themes", True)) as directory:
            current = _read_selection(directory)
            if (
                current is not None
                and current["source_stamp"] == stamp
                and current["toolchain_fingerprint"] == toolchain
                and _warm_profiles(cache, root, directory, current["profiles"])
            ):
                _confirm_inputs(stamp, toolchain)
                try:
                    os.fsync(directory)
                except OSError as error:
                    raise cache_io.BuildError(
                        "THEME_SELECTION_DURABILITY_UNCERTAIN",
                        "Huawei selection is readable but directory sync failed",
                    ) from error
                _confirm_cache(cache, root, directory)
                return {**current, **metadata, "reused": True}

            with tempfile.TemporaryDirectory(prefix="paneskin-huawei-") as temporary:
                staging = Path(temporary).resolve()
                for profile in PROFILE_NAMES:
                    scheme, layout = profile.split("_")
                    recipe = _generate(staging / profile, scheme=scheme, layout=layout)
                    with _cache_path_guard(cache, root, directory):
                        key = cache_io.build(recipe, cache)["build_key"]
                    with _cache_path_guard(cache, root, directory):
                        cache_io.check(cache, build_key=key)
                    selection["profiles"][profile] = key
            if len(set(selection["profiles"].values())) != len(PROFILE_NAMES):
                cache_io._fail(
                    "THEME_PROFILE_ALIAS", "Huawei profiles must use distinct build keys"
                )
            _confirm_inputs(stamp, toolchain)
            with cache_io._fd(cache_io._leaf(root, "catalog.lock", write=True)) as catalog:
                fcntl.flock(catalog, fcntl.LOCK_EX)
                _confirm_cache(cache, root, directory)
                _publish_selection(directory, selection)
            return {**selection, **metadata, "reused": False}


def _confirm_inputs(stamp, toolchain):
    if stamp != source_stamp() or toolchain != _toolchain_fingerprint():
        cache_io._fail("SOURCE_CHANGED", "Huawei inputs changed during build")
