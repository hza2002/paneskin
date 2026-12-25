"""Explicit population of the installed built-in theme caches."""

from __future__ import annotations

import contextlib
import errno
import fcntl
import hashlib
from pathlib import Path
import os
import re
import tempfile

import paneskin_prebuild as cache_io
from paneskin_prebuild_data.catalog import BUILTINS

SELECTION_LIMIT = 4096
MAX_BUNDLED_SOURCE = 128 * 1024**2


def _registered(name):
    theme = BUILTINS.get(name)
    valid_name = re.compile(r"[a-z][a-z0-9_-]{0,63}").fullmatch
    if theme is None or not valid_name(name):
        cache_io._fail("THEME_REGISTRATION", "invalid built-in theme name")
    profiles = theme.profiles
    if (
        not 1 <= len(profiles) <= 32
        or not all(valid_name(p) for p in profiles)
        or len(set(profiles)) != len(profiles)
    ):
        cache_io._fail("THEME_REGISTRATION", "invalid built-in profile list")
    return theme


def _hash_content(digest, descriptor):
    before = os.fstat(descriptor)
    if not 0 < before.st_size <= MAX_BUNDLED_SOURCE:
        cache_io._fail("FILE_BOUNDS", "bundled source is empty or oversized")
    field = b"content"
    digest.update(len(field).to_bytes(8, "big"))
    digest.update(field)
    digest.update(before.st_size.to_bytes(8, "big"))
    count = 0
    while count <= before.st_size:
        chunk = os.read(descriptor, min(cache_io.READ_SIZE, before.st_size + 1 - count))
        if not chunk:
            break
        digest.update(chunk)
        count += len(chunk)
    if count != before.st_size or cache_io._identity(before) != cache_io._identity(
        os.fstat(descriptor)
    ):
        cache_io._fail("SOURCE_CHANGED", "bundled source changed while hashing")


def source_stamp(name):
    _registered(name)
    _, package = cache_io._root(Path(__file__).resolve().parent)
    with cache_io._fd(package) as root:
        with cache_io._open_source(root, f"paneskin_prebuild_data/{name}-inputs.txt") as descriptor:
            listing = cache_io._read(descriptor, 4096)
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
            cache_io._fail("THEME_SOURCE_LIST", "invalid built-in source list")

        digest = hashlib.sha256()
        cache_io._field(digest, "format", b"paneskin-builtin-source-v1")
        cache_io._field(digest, "source-list", listing)
        for path in paths:
            if not all(re.fullmatch(r"[A-Za-z0-9_.-]+", part) for part in cache_io._parts(path)):
                cache_io._fail("THEME_SOURCE_LIST", "invalid built-in source path")
            cache_io._field(digest, "path", path.encode("utf-8"))
            with cache_io._open_source(root, path) as descriptor:
                _hash_content(digest, descriptor)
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


def _profile_checksums(name, selection):
    # The Rust reader verifies one requested profile at a time. All fields
    # have validated ASCII alphabets that exclude the separator.
    prefix = (
        "paneskin-profile-v2",
        name,
        selection["source_stamp"],
        selection["toolchain_fingerprint"],
    )
    return {
        profile: hashlib.sha256("\0".join((*prefix, profile, key)).encode("ascii")).hexdigest()
        for profile, key in selection["profiles"].items()
    }


def _read_selection(directory, filename, profiles):
    try:
        with cache_io._fd(cache_io._leaf(directory, filename)) as descriptor:
            selection = cache_io._decode_json(
                cache_io._read(descriptor, SELECTION_LIMIT), cache=True
            )
        fields = {
            "version",
            "source_stamp",
            "toolchain_fingerprint",
            "profiles",
            "profile_checksums",
        }
        cache_io._keys(selection, fields, "selection")
        cache_io._integer(selection["version"], "selection version", 2, 2)
        cache_io._keys(selection["profiles"], profiles, "selection profiles")
        if not all(
            _digest(value)
            for value in (
                selection["source_stamp"],
                selection["toolchain_fingerprint"],
                *selection["profiles"].values(),
            )
        ):
            return None
        if len(set(selection["profiles"].values())) != len(profiles):
            return None
        if selection["profile_checksums"] != _profile_checksums(
            filename.removesuffix(".json"), selection
        ):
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
    cache_io._fail("THEME_CACHE_CHANGED", "theme cache directory changed during build")


@contextlib.contextmanager
def _cache_path_guard(cache, root, themes):
    _confirm_cache(cache, root, themes)
    try:
        yield
    finally:
        _confirm_cache(cache, root, themes)


def _warm_profiles(cache, root, themes, profiles):
    verified = {}
    for key in profiles.values():
        try:
            with _cache_path_guard(cache, root, themes):
                verified[key] = cache_io.check(cache, build_key=key)["artifact_id"]
        except FileNotFoundError:
            pass
        except cache_io.BuildError as error:
            if error.code == "SOURCE_CHANGED":
                raise
            if error.code != "REF_MISSING" and not cache_io._repairable(error):
                raise
    return verified if len(verified) == len(profiles) else None


def _publish_selection(directory, filename, selection):
    raw = cache_io._json_bytes(selection)
    if len(raw) > SELECTION_LIMIT:
        cache_io._fail("THEME_SELECTION_BOUNDS", "theme selection exceeds its size limit")
    with cache_io._temporary_json(directory, raw) as temporary:
        candidate = cache_io._inode_at(directory, temporary)
        try:
            os.replace(temporary, filename, src_dir_fd=directory, dst_dir_fd=directory)
            os.fsync(directory)
        except BaseException as error:
            # Check the inode rather than an assignment after replace. An
            # interruption can arrive immediately after the rename commits.
            try:
                committed = cache_io._inode_at(directory, filename) == candidate
            except OSError:
                committed = True
            if committed:
                raise cache_io.BuildError(
                    "THEME_SELECTION_DURABILITY_UNCERTAIN",
                    "theme selection may already have changed; re-run build to validate it",
                    exit_code=cache_io._interruption_exit(error),
                ) from error
            raise


def build_builtin(name, cache, *, expected_stamp=None):
    """Prepare a registered theme and atomically select its verified profiles."""
    from paneskin_prebuild_data import maintenance

    theme = _registered(name)
    filename = f"{name}.json"
    stamp = source_stamp(name)
    if expected_stamp is not None and stamp != expected_stamp:
        cache_io._fail("THEME_SOURCE_MISMATCH", "installed theme source does not match PaneSkin")
    cache, cache_fd = cache_io._root(cache, create=True)
    with (
        cache_io._fd(cache_fd) as root,
        cache_io._fd(cache_io._directory(root, "locks", True)) as locks,
        cache_io._fd(cache_io._leaf(locks, f"theme-{name}.lock", write=True, create=True)) as lock,
    ):
        # Theme → per-build → catalog. Bulk work only takes the theme lock.
        fcntl.flock(lock, fcntl.LOCK_EX)
        toolchain = _toolchain_fingerprint()
        # The companion receipt remains version 1, independently of the
        # private on-disk record used for cache inspection and playback.
        metadata = {
            "version": 1,
            "theme": name,
            "cache": str(cache),
            "selection": f"themes/{filename}",
            "source_stamp": stamp,
            "toolchain_fingerprint": toolchain,
        }
        with cache_io._fd(cache_io._directory(root, "themes", True)) as directory:
            current = _read_selection(directory, filename, theme.profiles)
            verified = None
            if (
                current is not None
                and current["source_stamp"] == stamp
                and current["toolchain_fingerprint"] == toolchain
            ):
                verified = _warm_profiles(cache, root, directory, current["profiles"])

            reused = verified is not None
            if reused:
                selection = current
                _confirm_inputs(name, stamp, toolchain)
                try:
                    os.fsync(directory)
                except OSError as error:
                    raise cache_io.BuildError(
                        "THEME_SELECTION_DURABILITY_UNCERTAIN",
                        "theme selection is readable but directory sync failed",
                    ) from error
                _confirm_cache(cache, root, directory)
            else:
                profiles, verified = _build_profiles(name, theme, cache, root, directory)
                selection = {
                    "version": 2,
                    "source_stamp": stamp,
                    "toolchain_fingerprint": toolchain,
                    "profiles": profiles,
                }
                selection["profile_checksums"] = _profile_checksums(name, selection)
                _confirm_inputs(name, stamp, toolchain)
                with cache_io._fd(cache_io._leaf(root, "catalog.lock", write=True)) as catalog:
                    fcntl.flock(catalog, fcntl.LOCK_EX)
                    _confirm_cache(cache, root, directory)
                    _publish_selection(directory, filename, selection)

            # Both paths have verified every profile and synced the selection.
            # Optional maintenance cannot change the outcome of the build.
            with contextlib.suppress(Exception):
                maintenance.collect(cache, root, directory, locks, lock, name, selection, verified)
            return {**metadata, "profiles": selection["profiles"], "reused": reused}


def _build_profiles(name, theme, cache, root, directory):
    profiles = {}
    verified = {}
    with tempfile.TemporaryDirectory(prefix=f"paneskin-{name}-") as temporary:
        staging = Path(temporary).resolve()
        for profile in theme.profiles:
            try:
                recipe = theme.generate(staging / profile, profile)
            except (ValueError, RuntimeError) as error:
                raise cache_io.BuildError("THEME_GENERATION_FAILED", str(error)) from error
            with _cache_path_guard(cache, root, directory):
                key = cache_io.build(recipe, cache, _builtin=True)["build_key"]
            with _cache_path_guard(cache, root, directory):
                verified[key] = cache_io.check(cache, build_key=key)["artifact_id"]
            profiles[profile] = key
    if len(set(profiles.values())) != len(theme.profiles):
        cache_io._fail("THEME_PROFILE_ALIAS", "theme profiles must use distinct build keys")
    return profiles, verified


def _confirm_inputs(name, stamp, toolchain):
    if stamp != source_stamp(name) or toolchain != _toolchain_fingerprint():
        cache_io._fail("SOURCE_CHANGED", "theme inputs changed during build")
