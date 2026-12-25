"""Rediscover and retire obsolete built-ins after a durable theme selection."""

from bisect import bisect_right
from collections import Counter
from contextlib import ExitStack, suppress
import fcntl
import hashlib
import os
import re
from secrets import randbelow
from typing import NamedTuple

import paneskin_prebuild as io
from paneskin_builtin import _confirm_cache, _directory_identity, _read_selection
from .catalog import BUILTINS

MAX_BATCH = 8
MAX_ENTRIES = 100_000  # Same inventory ceiling as standalone GC.
MAX_THEMES = 32
TEMP = re.compile(r"\.[0-9a-f]{32}\.json")
STAGE = re.compile(r"builtin-([0-9a-f]{64})-[0-9a-f]{32}")
TRASH = re.compile(r"\.gc-([0-9a-f]{64})-([0-9a-f]{64})-([0-9a-f]{96})")
CURSOR = ".builtin-gc-cursor"
TRY_EX = fcntl.LOCK_EX | fcntl.LOCK_NB
TRY_SH = fcntl.LOCK_SH | fcntl.LOCK_NB
SKIP = (io.BuildError, OSError, ValueError)


def _require(condition):
    if not condition:
        raise ValueError("unsafe or changed cache metadata")


def _names(directory, limit):
    with os.scandir(directory) as entries:
        for index, entry in enumerate(entries):
            _require(index < limit)
            yield entry.name


def _writers(locks):
    result = {}
    for filename in _names(locks, MAX_ENTRIES):
        if filename.startswith("theme-"):
            _require(len(result) < MAX_THEMES)
            result[filename] = io._inode_at(locks, filename)
    return result


def _dedicated(fd):
    info = os.fstat(fd)
    _require(info.st_nlink == 1 and not info.st_size)


def _lock(stack, locks, filename):
    fd = stack.enter_context(io._fd(io._leaf(locks, filename)))
    _dedicated(fd)
    fcntl.flock(fd, TRY_EX)
    return fd


def _selections(themes, name, selected):
    live = set()
    seen = False
    for filename in _names(themes, MAX_THEMES):
        if TEMP.fullmatch(filename):
            continue
        theme = filename.removesuffix(".json")
        _require(filename.endswith(".json") and theme in BUILTINS)
        selection = _read_selection(themes, filename, BUILTINS[theme].profiles)
        _require(selection is not None)
        if theme == name:
            _require(selection == selected)
            seen = True
        live.update(selection["profiles"].values())
    _require(seen)
    return live


def _roots(themes, refs, name, selected, verified):
    live = _selections(themes, name, selected)
    references = {}
    for filename in _names(refs, MAX_ENTRIES):
        if TEMP.fullmatch(filename):
            continue
        key = filename.removesuffix(".json")
        _require(filename.endswith(".json") and io.HEX.fullmatch(key))
        references[key] = io._read_ref(refs, key)
    _require(live <= references.keys() and verified.items() <= references.items())
    return live, references, Counter(references.values())


def _batch(root, names):
    # Only actual inventory names enter the batch. A cursor controls order,
    # never ownership. Lost state starts a new round at a random position.
    if len(names) <= MAX_BATCH:
        return names
    names.sort()
    start = randbelow(len(names))
    try:
        previous = io._inode_at(root, CURSOR)
        if previous is not None:
            with io._fd(io._leaf(root, CURSOR)) as fd:
                _require(os.fstat(fd).st_nlink == 1 and _directory_identity(fd) == previous)
                with suppress(io.BuildError, UnicodeError):
                    last = io._read(fd, 255).decode("ascii")
                    if io.HEX.fullmatch(last) or TRASH.fullmatch(last) or STAGE.fullmatch(last):
                        start = bisect_right(names, last) % len(names)
        last = names[(start + MAX_BATCH - 1) % len(names)]
        with io._temporary_json(root, last.encode("ascii")) as temp:
            _require(io._inode_at(root, CURSOR) == previous)
            os.replace(temp, CURSOR, src_dir_fd=root, dst_dir_fd=root)
            os.fsync(root)
    except SKIP:
        # A read-only cursor must not keep retrying the same busy prefix.
        start = randbelow(len(names))
    return [names[(start + i) % len(names)] for i in range(MAX_BATCH)]


class Candidate(NamedTuple):
    key: str
    artifact: str
    ref_id: tuple | None
    directory: tuple
    lease: tuple
    files: tuple


def _inspect(root, catalog, refs, artifact, expected):
    # Orphans have no key until we verify the manifest. Drop the discovery
    # pin before taking build locks, then re-pin and compare at mutation time.
    fcntl.flock(catalog, TRY_SH)
    try:
        with io._pinned_object(root, artifact) as (obj, lease):
            fcntl.flock(catalog, fcntl.LOCK_UN)
            with io._object_data(obj) as (manifest, pack):
                files = tuple(io._identity(os.fstat(fd)) for fd in (manifest, pack))
                raw = io._read(manifest, io.MAX_MANIFEST)
                _require(hashlib.sha256(raw).hexdigest() == artifact)
                data = io.validate_manifest(io._decode_json(raw, cache=True))
                key = data["build_key"]
                _require(io._is_builtin_key(key) and data["builder"]["name"] == "paneskin-prebuild")
                _require(data["pack"]["bytes"] == os.fstat(pack).st_size)
                ref_id = None
                if expected is not None:
                    _require(key == expected)
                    ref_id = io._inode_at(refs, f"{key}.json")
                    _require(ref_id is not None)
                return Candidate(
                    key,
                    artifact,
                    ref_id,
                    _directory_identity(obj),
                    _directory_identity(lease),
                    files,
                )
    finally:
        fcntl.flock(catalog, fcntl.LOCK_UN)


def _trash(key, artifact, obj, remaining):
    # The rename records a check for each inode in reverse unlink order.
    # After interruption the surviving files must still match the prefix.
    leaves = ("lease.lock", "frames.bin", "manifest.json")
    _require(remaining == set(leaves[: len(remaining)]))
    digest = hashlib.sha256(
        b"paneskin-gc-v1\0" + io._json_bytes([key, artifact, *_directory_identity(obj)])
    )
    tags = digest.hexdigest()[:24]
    for name in leaves[: len(remaining)]:
        info = os.stat(name, dir_fd=obj, follow_symlinks=False)
        _require(info.st_nlink == 1)
        digest.update(io._json_bytes([name, *io._identity(info)]))
        tags += digest.hexdigest()[:24]
    return f".gc-{key}-{artifact}-{tags}"


def _detach(pins, root, refs, objects, candidate):
    key, artifact, ref_id, directory, lease_id, files = candidate
    obj, lease = pins.enter_context(io._pinned_object(root, artifact))
    _require(_directory_identity(obj) == directory and _directory_identity(lease) == lease_id)
    fcntl.flock(lease, TRY_EX)
    io._same_pinned_object(objects, artifact, obj, lease)
    leaves = io._repair_shape(obj)
    _require(len(leaves) == 3)
    with io._object_data(obj) as opened:
        _require(files == tuple(io._identity(os.fstat(fd)) for fd in opened))
    trash = _trash(key, artifact, obj, leaves)
    _require(io._inode_at(objects, trash) is None)
    if ref_id is not None:
        filename = f"{key}.json"
        with io._fd(io._leaf(refs, filename)) as ref:
            _require(_directory_identity(ref) == ref_id and os.fstat(ref).st_nlink == 1)
            _require(io._read_ref(refs, key) == artifact)
            _require(io._inode_at(refs, filename) == ref_id)
            os.unlink(filename, dir_fd=refs)
    return obj, lease, trash


def _finish(objects, trash):
    # Only touch this private name. A later build may have republished the
    # very same artifact in a different directory under its canonical name.
    key, artifact, _ = TRASH.fullmatch(trash).groups()
    with io._fd(io._directory(objects, trash)) as obj:
        if not list(_names(obj, 3)):
            _require(trash.startswith(_trash(key, artifact, obj, set())))
            _require(io._inode_at(objects, trash) == _directory_identity(obj))
            os.rmdir(trash, dir_fd=objects)
            os.fsync(objects)
            return
        with io._fd(io._leaf(obj, "lease.lock")) as lease:
            fcntl.flock(lease, TRY_EX)
            io._same_pinned_object(objects, trash, obj, lease)
            _require(trash.startswith(_trash(key, artifact, obj, io._repair_shape(obj))))
            io._clear_quarantine(objects, trash, obj, resumable=True)


def _discover(root, objects, staging, live, references, counts):
    obsolete = {
        artifact: key
        for key, artifact in references.items()
        if key not in live and counts[artifact] == 1 and io._is_builtin_key(key)
    }
    names = [
        entry
        for entry in _names(objects, MAX_ENTRIES)
        if entry in obsolete
        or (io.HEX.fullmatch(entry) and not counts[entry])
        or TRASH.fullmatch(entry)
    ]
    if staging is not None:
        with suppress(*SKIP):
            names += [entry for entry in _names(staging, MAX_ENTRIES) if STAGE.fullmatch(entry)]
    return _batch(root, names), obsolete


def _discard_stage(root, staging, entry):
    # The build lock spans mkdir through publication. A crash during packing
    # can leave a partial frame file before the lease exists.
    with ExitStack() as stack:
        obj = stack.enter_context(io._fd(io._directory(staging, entry)))
        leaves = io._repair_shape(obj, staging=True)
        for leaf in leaves:
            _require(os.stat(leaf, dir_fd=obj, follow_symlinks=False).st_nlink == 1)
        if "lease.lock" in leaves:
            _lock(stack, obj, "lease.lock")
        _require(io._inode_at(root, ".staging") == _directory_identity(staging))
        _require(io._inode_at(staging, entry) == _directory_identity(obj))
        io._clear_quarantine(staging, entry, obj)


def collect(cache, root, themes, locks, owner, name, selected, verified):
    """Run under the publishing theme lock. Every additional lock is nonblocking."""
    with ExitStack() as stack:
        objects = stack.enter_context(io._fd(io._directory(root, "objects")))
        refs = stack.enter_context(io._fd(io._directory(root, "refs")))
        catalog = stack.enter_context(io._fd(io._leaf(root, "catalog.lock")))
        _dedicated(owner)
        _dedicated(catalog)
        # Another writer may have released a profile lock while preparing
        # its remaining profiles. Its completed refs are still unpublished.
        writers = _writers(locks)
        own_lock = f"theme-{name}.lock"
        _require(writers[own_lock] == _directory_identity(owner))
        for filename, identity in writers.items():
            if filename != own_lock:
                _require(_directory_identity(_lock(stack, locks, filename)) == identity)

        def confirm_paths():
            _confirm_cache(cache, root, themes)
            for path, fd in (
                ("locks", locks),
                ("catalog.lock", catalog),
                ("objects", objects),
                ("refs", refs),
            ):
                _require(io._inode_at(root, path) == _directory_identity(fd))

        def snapshot(*, exclusive=False):
            # Readers can still pin objects throughout the full inventory.
            fcntl.flock(catalog, TRY_SH)
            confirm_paths()
            before = [io._identity(os.fstat(fd)) for fd in (refs, locks)]
            _require(_writers(locks) == writers)
            live, references, counts = _roots(themes, refs, name, selected, verified)
            if exclusive:
                # flock conversion can drop SH. Key locks exclude publication
                # of the candidate artifacts (each manifest binds one key).
                # Other publishers atomically replace their own refs. Reject
                # directory churn as well and recheck the small live set.
                fcntl.flock(catalog, TRY_EX)
                confirm_paths()
                _require([io._identity(os.fstat(fd)) for fd in (refs, locks)] == before)
                _require(_selections(themes, name, selected) == live)
                for key in live:
                    _require(io._read_ref(refs, key) == references[key])
            return live, references, counts

        os.fsync(themes)
        live, references, counts = snapshot()
        fcntl.flock(catalog, fcntl.LOCK_UN)
        staging = None
        with suppress(*SKIP):
            staging = stack.enter_context(io._fd(io._directory(root, ".staging")))
        batch, obsolete = _discover(root, objects, staging, live, references, counts)
        candidates = []
        isolated = []
        locks_by_name = {}
        for entry in batch:
            with suppress(*SKIP):
                stage = STAGE.fullmatch(entry)
                match = stage or TRASH.fullmatch(entry)
                if match:
                    key = match[1]
                    _require(io._is_builtin_key(key))
                else:
                    candidate = _inspect(root, catalog, refs, entry, obsolete.get(entry))
                    key = candidate.key
                filename = io._build_lock_name(key)
                if filename not in locks_by_name:
                    locks_by_name[filename] = _lock(stack, locks, filename)
                if stage:
                    confirm_paths()
                    _require(
                        io._inode_at(locks, filename)
                        == _directory_identity(locks_by_name[filename])
                    )
                    _discard_stage(root, staging, entry)
                elif match:
                    isolated.append(entry)
                else:
                    candidates.append(candidate)

        def locked(key):
            filename = io._build_lock_name(key)
            return io._inode_at(locks, filename) == _directory_identity(locks_by_name[filename])

        pins = stack.enter_context(ExitStack())
        detached = {}
        if candidates:
            live, references, counts = snapshot(exclusive=True)
            for candidate in candidates:
                key, artifact = candidate.key, candidate.artifact
                if key in live or not locked(key):
                    continue
                present = candidate.ref_id is not None
                if counts[artifact] != int(present):
                    continue
                if references.get(key) != (artifact if present else None):
                    continue
                with suppress(*SKIP):
                    detached[candidate] = _detach(pins, root, refs, objects, candidate)
            fcntl.flock(catalog, fcntl.LOCK_UN)

        # Keep key locks and exclusive leases across the sync gap. This also
        # excludes standalone GC. Recheck aliases and roots before isolation.
        if detached:
            os.fsync(refs)
            live, references, counts = snapshot(exclusive=True)
            for candidate, (obj, lease, trash) in detached.items():
                key, artifact = candidate.key, candidate.artifact
                if key in live or key in references or counts[artifact] or not locked(key):
                    continue
                with suppress(*SKIP):
                    _require(io._inode_at(refs, f"{key}.json") is None)
                    io._same_pinned_object(objects, artifact, obj, lease)
                    _require(_trash(key, artifact, obj, io._repair_shape(obj)) == trash)
                    _require(io._inode_at(objects, trash) is None)
                    os.rename(artifact, trash, src_dir_fd=objects, dst_dir_fd=objects)
                    isolated.append(trash)
            fcntl.flock(catalog, fcntl.LOCK_UN)
        if isolated:
            os.fsync(objects)
            confirm_paths()
        pins.close()
        for trash in isolated:
            with suppress(*SKIP):
                _require(locked(TRASH.fullmatch(trash)[1]))
                _finish(objects, trash)
