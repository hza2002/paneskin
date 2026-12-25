"""Real prebuild publications with small, versioned inputs and private stores."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from threading import Event
from types import SimpleNamespace

import pytest
from PIL import Image

import paneskin_builtin as builtin
import paneskin_prebuild as io
from paneskin_prebuild_data import maintenance as gc

H, D = "huawei", "deepseek"


@pytest.fixture
def store(tmp_path, monkeypatch):
    cache = tmp_path.resolve() / "cache"
    versions = {H: 1, D: 1}
    shared = {}

    def generate(path, profile):
        theme = H if profile in builtin.BUILTINS[H].profiles else D
        label, version = shared.get(profile, (profile, versions[theme]))
        path.mkdir()
        Image.new("RGBA", (16, 16), (version, 42, 11, 255)).save(path / "frame.png")
        (path / "profile").write_text(label)
        recipe = path / "recipe.json"
        recipe.write_bytes(
            io._json_bytes(
                {
                    "clips": [
                        {
                            "id": "static",
                            "native_fps": {"num": 1, "den": 1},
                            "durations_us": [1000000],
                            "variants": [{"id": "small", "frames": ["frame.png"]}],
                        }
                    ]
                }
            )
        )
        return recipe

    for theme in (H, D):
        monkeypatch.setattr(builtin.BUILTINS[theme], "generate", generate)
    monkeypatch.setattr(builtin, "source_stamp", lambda name: f"{versions[name]:064x}")
    monkeypatch.setattr(builtin, "_toolchain_fingerprint", lambda: "b" * 64)

    def build(theme=H, version=None, *, warm=False):
        if version is not None:
            versions[theme] = version
        result = builtin.build_builtin(theme, cache)
        assert result["reused"] is warm
        return result["profiles"]

    return SimpleNamespace(cache=cache, build=build, generate=generate, shared=shared)


def paths(cache, key):
    ref = cache / "refs" / f"{key}.json"
    return ref, cache / "objects" / json.loads(ref.read_bytes())["artifact_id"]


def inventory(cache):
    objects = list((cache / "objects").iterdir())
    return (
        len(list((cache / "refs").iterdir())),
        len(objects),
        sum(f.stat().st_size for obj in objects for f in obj.iterdir()),
    )


def verify(cache, *selections):
    for selection in selections:
        for key in selection.values():
            assert io.check(cache, build_key=key)["checked"]


@contextmanager
def held(path, mode=fcntl.LOCK_EX):
    with path.open("rb") as fd:
        fcntl.flock(fd, mode | fcntl.LOCK_NB)
        yield


def test_interleaved_upgrades_and_warm_retry_converge(store):
    cache, build = store.cache, store.build
    h, d = build(H), build(D)
    baseline = inventory(cache)
    # Keep both themes' writer locks available to their own builds. A third
    # publisher has not selected its completed refs yet, so GC must defer.
    writer = cache / "locks/theme-fixture.lock"
    writer.touch()
    with held(writer):
        for version in (2, 3):
            h, d = build(H, version), build(D, version)
        d = build(D, 4)
        blocked = inventory(cache)
        assert blocked[:2] == (20, 20)
    assert build(H, warm=True) == h
    assert build(D, warm=True) == d
    verify(cache, h, d)
    after = inventory(cache)
    print(f"refs/objects/logical bytes: {baseline} -> {blocked} -> {after}")
    assert after[:2] == (6, 6) and after[2] < blocked[2]
    sizes = []
    for version in range(5, 10):
        d = build(D, version)
        verify(cache, h, d)
        h = build(H, version)
        assert inventory(cache)[:2] == (6, 6)
        sizes.append(inventory(cache)[2])
    print(f"five more versions: {sizes}")
    assert max(sizes) <= after[2] * 1.05
    verify(cache, h, d)


def test_shared_profile_and_identical_manual_source_have_independent_lifetimes(store, tmp_path):
    cache, build = store.cache, store.build
    manual = io.build(store.generate(tmp_path / "manual", "dark_full"), cache)
    store.shared["transparent"] = ("dark_full", 1)
    h, d = build(H), build(D)
    key = h["dark_full"]
    assert d["transparent"] == key != manual["build_key"]
    ref, obj = paths(cache, key)
    h = build(H, 2)
    assert ref.exists() and obj.exists()
    verify(cache, h, d)
    store.shared.clear()
    d = build(D, 2)
    assert not ref.exists() and not obj.exists()
    verify(cache, h, d, {"manual": manual["build_key"]})
    assert inventory(cache)[:2] == (7, 7)


@pytest.mark.parametrize("lock", ["lease", "build", "catalog"])
def test_nonblocking_skip_then_warm_retry(store, monkeypatch, lock):
    cache, build = store.cache, store.build
    key = build()["dark_full"]
    ref, obj = paths(cache, key)
    original = gc.collect
    calls = []
    flock = fcntl.flock

    def nonblocking(fd, flags):
        if flags != fcntl.LOCK_UN and not flags & fcntl.LOCK_NB:
            pytest.fail("maintenance attempted a blocking lock")
        flock(fd, flags)

    def busy(*args):
        path = {
            "lease": obj / "lease.lock",
            "build": cache / "locks" / io._build_lock_name(key),
            "catalog": cache / "catalog.lock",
        }[lock]
        with held(path, fcntl.LOCK_SH), monkeypatch.context() as patch:
            patch.setattr(fcntl, "flock", nonblocking)
            calls.append(True)
            original(*args)

    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", busy)
        new = build(H, 2)
    assert calls == [True]
    assert paths(cache, key) == (ref, obj)
    verify(cache, new, {"old": key})
    assert build(warm=True) == new
    assert not ref.exists() and not obj.exists()
    assert inventory(cache)[:2] == (4, 4)


def test_other_theme_between_profile_build_and_publication_is_protected(store, monkeypatch):
    cache, build = store.cache, store.build
    h = build()
    store.shared["transparent"] = ("dark_full", 1)
    ready, resume = Event(), Event()

    def generate(path, profile):
        if profile == "idle_actions":
            ready.set()
            assert resume.wait(10)
        return store.generate(path, profile)

    monkeypatch.setattr(builtin.BUILTINS[D], "generate", generate)
    with ThreadPoolExecutor(1) as workers:
        future = workers.submit(build, D)
        try:
            assert ready.wait(10)
            new = build(H, 2)
            verify(cache, h, new)
        finally:
            resume.set()
        d = future.result(timeout=10)
    assert h["dark_full"] == d["transparent"]
    assert build(warm=True) == new
    verify(cache, d, new)
    assert inventory(cache)[:2] == (6, 6)


@pytest.mark.parametrize("version", ["v2", "v1", "damaged"])
def test_legacy_selection_never_grants_ownership(store, version, monkeypatch):
    cache, build = store.cache, store.build
    # Older builds had no separate domain for generated inputs.
    generic = io.build
    with monkeypatch.context() as patch:
        patch.setattr(io, "build", lambda recipe, cache, **kw: generic(recipe, cache))
        first = build()
    assert not (cache / ".retired-huawei.json").exists()
    path = cache / "themes/huawei.json"
    selection = json.loads(path.read_bytes())
    if version == "v1":
        selection["version"] = 1
        del selection["profile_checksums"]
    if version == "damaged":
        selection["profile_checksums"]["dark_full"] = "a" * 64
    path.write_bytes(io._json_bytes(selection))
    new = build(H, 2)
    verify(cache, new)
    verify(cache, first)
    assert inventory(cache)[:2] == (8, 8)


def test_failed_build_leaves_completed_profiles_collectible(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()

    def fail(path, profile):
        if profile == "dark_mark":
            raise OSError("generation interrupted")
        return store.generate(path, profile)

    with monkeypatch.context() as patch:
        patch.setattr(builtin.BUILTINS[H], "generate", fail)
        with pytest.raises(OSError, match="generation interrupted"):
            build(H, 2)
    verify(cache, old)
    (extra,) = {p.stem for p in (cache / "refs").iterdir()} - set(old.values())
    ref, obj = paths(cache, extra)
    verify(cache, {"incomplete": extra})
    new = build(H, 3)
    verify(cache, new)
    assert not ref.exists() and not obj.exists()
    assert inventory(cache)[:2] == (4, 4)


@pytest.mark.parametrize("phase", ["before", "after", "fsync"])
def test_selection_failure_cannot_retire_and_successful_retry_can(store, monkeypatch, phase):
    cache, build = store.cache, store.build
    old = build()
    replace, fsync = os.replace, os.fsync
    directory = (cache / "themes").stat()

    def fail_replace(src, dst, **kwargs):
        if dst != "huawei.json" or phase == "fsync":
            return replace(src, dst, **kwargs)
        if phase == "after":
            replace(src, dst, **kwargs)
        raise OSError("interrupted replace")

    def fail_sync(fd):
        if phase == "fsync" and os.path.samestat(directory, os.fstat(fd)):
            raise OSError("sync failure")
        fsync(fd)

    with monkeypatch.context() as patch:
        patch.setattr(os, "replace", fail_replace)
        patch.setattr(os, "fsync", fail_sync)
        patch.setattr(gc, "collect", lambda *a: pytest.fail("ran GC on failed selection"))
        if phase == "before":
            with pytest.raises(OSError):
                build(H, 2)
        else:
            with pytest.raises(io.BuildError) as error:
                build(H, 2)
            assert error.value.code == "THEME_SELECTION_DURABILITY_UNCERTAIN"
    assert inventory(cache)[:2] == (8, 8)
    verify(cache, old)
    new = build(warm=phase != "before")
    verify(cache, new)
    assert inventory(cache)[:2] == (4, 4)


@pytest.mark.parametrize("phase", ["ref_sync", "rename", "object_sync", "partial", "empty"])
def test_interrupted_cleanup_is_resumable(store, monkeypatch, phase):
    cache, build = store.cache, store.build
    old = build()
    key = old["dark_full"]
    ref, obj = paths(cache, key)
    with io._fd(io._root(obj)[1]) as fd:
        trash = obj.with_name(gc._trash(key, obj.name, fd, io._repair_shape(fd)))
    fsync, rename, unlink, rmdir = os.fsync, os.rename, os.unlink, os.rmdir
    failed = []

    def fail():
        failed.append(phase)
        raise OSError("injected retirement failure")

    def sync(fd):
        if not failed and not ref.exists():
            directory = cache / ("refs" if phase == "ref_sync" else "objects")
            if os.path.samestat(directory.stat(), os.fstat(fd)) and (
                phase == "ref_sync" or (phase == "object_sync" and trash.exists())
            ):
                fail()
        fsync(fd)

    def move(src, dst, **kwargs):
        if phase == "rename" and dst == trash.name:
            fail()
        rename(src, dst, **kwargs)

    def remove(name, *, dir_fd=None):
        if (
            phase == "partial"
            and name == "frames.bin"
            and trash.exists()
            and os.path.samestat(trash.stat(), os.fstat(dir_fd))
        ):
            fail()
        unlink(name, dir_fd=dir_fd)

    def remove_dir(name, *, dir_fd=None):
        if phase == "empty" and name == trash.name:
            fail()
        rmdir(name, dir_fd=dir_fd)

    with monkeypatch.context() as patch:
        patch.setattr(os, "fsync", sync)
        patch.setattr(os, "rename", move)
        patch.setattr(os, "unlink", remove)
        patch.setattr(os, "rmdir", remove_dir)
        new = build(H, 2)
    assert failed == [phase]
    assert not ref.exists()
    if phase in {"ref_sync", "rename"}:
        assert (obj / "frames.bin").exists()
    else:
        assert trash.is_dir() and not obj.exists()
    verify(cache, new)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


@pytest.mark.parametrize("kind", ["bad_ref", "other_theme", "fifo", "symlink", "over_limit"])
def test_bad_inventory_defers_without_failing_publication(store, monkeypatch, kind):
    cache, build = store.cache, store.build
    previous = build()
    limit = gc.MAX_ENTRIES
    path = cache / "refs" / ("c" * 64 + ".json")
    target = cache / "unrelated"
    target.write_bytes(b"keep")
    if kind == "bad_ref":
        path.write_bytes(b'{"artifact_id":"invalid"}')
    elif kind == "other_theme":
        path = cache / "themes/deepseek.json"
        path.write_bytes(b"{}")
    elif kind == "fifo":
        os.mkfifo(path)
    elif kind == "symlink":
        path.symlink_to(target)
    else:
        monkeypatch.setattr(gc, "MAX_ENTRIES", 7)
    new = build(H, 2)
    assert inventory(cache)[1] == 8
    verify(cache, previous, new)
    assert target.read_bytes() == b"keep"
    if kind == "symlink":
        assert path.is_symlink()
    if kind == "over_limit":
        monkeypatch.setattr(gc, "MAX_ENTRIES", limit)
    else:
        path.unlink()
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


@pytest.mark.parametrize(
    "damage",
    [
        "lease",
        "hardlink",
        "extra",
        "symlink",
        "object",
        "manifest",
        "lock",
        "alias",
        "replaced_ref",
    ],
)
def test_unrecognized_or_changed_candidate_is_never_unlinked(store, monkeypatch, damage):
    cache, build = store.cache, store.build
    first = build()
    key = first["dark_full"]
    ref, obj = paths(cache, key)
    before = ref.read_bytes()
    target = cache / "unrelated"
    target.write_bytes(b"keep")
    if damage == "lease":
        (obj / "lease.lock").write_bytes(b"busy")
    elif damage == "hardlink":
        target.unlink()
        os.link(obj / "lease.lock", target)
    elif damage == "extra":
        (obj / "unknown").write_bytes(b"keep")
    elif damage == "symlink":
        (obj / "frames.bin").unlink()
        (obj / "frames.bin").symlink_to(target)
    elif damage == "object":
        other = obj.rename(cache / "real-directory")
        obj.symlink_to(other, target_is_directory=True)
    elif damage == "manifest":
        (obj / "manifest.json").write_bytes(b"{}")
    elif damage == "lock":
        collect = gc.collect

        def lose_lock(*args):
            (cache / "locks" / io._build_lock_name(key)).unlink()
            collect(*args)

        monkeypatch.setattr(gc, "collect", lose_lock)
    elif damage == "alias":
        alias = cache / "refs" / ("e" * 64 + ".json")
        alias.write_bytes(before)
    elif damage == "replaced_ref":
        original = gc._detach

        def swap(*args):
            if args[-1].key == key:
                replacement = cache / "replacement"
                replacement.write_bytes(before)
                replacement.replace(ref)
            return original(*args)

        monkeypatch.setattr(gc, "_detach", swap)
    new = build(H, 2)
    verify(cache, new)
    assert ref.read_bytes() == before and obj.is_dir()
    if damage == "alias":
        assert alias.read_bytes() == before
    elif damage != "hardlink":
        assert target.read_bytes() == b"keep"
    if damage == "lock":
        # Every key sharing the lost lock must be preserved.
        skipped = {k for k in first.values() if io._build_lock_name(k) == io._build_lock_name(key)}
        verify(cache, {k: k for k in skipped})
        assert inventory(cache)[:2] == (4 + len(skipped), 4 + len(skipped))
    else:
        assert inventory(cache)[:2] == (6 if damage == "alias" else 5, 5)


def test_catalog_snapshot_rechecks_current_selection(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    path = cache / "themes/huawei.json"
    before = path.read_bytes()
    original = gc.collect

    def switch(*args):
        path.write_bytes(before)
        original(*args)

    monkeypatch.setattr(gc, "collect", switch)
    new = build(H, 2)
    verify(cache, old, new)
    assert inventory(cache)[:2] == (8, 8)


def test_gc_budget_and_unpublished_names(store, monkeypatch):
    cache, build = store.cache, store.build
    build()
    monkeypatch.setattr(gc, "MAX_BATCH", 2)
    temp = cache / "refs" / ("." + "a" * 32 + ".json")
    temp.write_bytes(b"{")
    new = build(H, 2)
    assert inventory(cache)[:2] == (7, 6)
    assert build(warm=True) == new
    verify(cache, new)
    assert temp.read_bytes() == b"{"
    assert inventory(cache)[:2] == (5, 4)


def test_abrupt_process_exit_after_isolation_resumes_on_next_warm_build(store, monkeypatch):
    cache, build = store.cache, store.build
    build()
    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", lambda *args: None)
        new = build(H, 2)
    crash_warm(cache, 2, "isolated")
    assert len(list((cache / "objects").glob(".gc-*"))) == 4
    verify(cache, new)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


def test_stale_queue_cannot_retire_manual_key_or_hide_real_candidates(store, tmp_path):
    cache, build = store.cache, store.build
    manual = io.build(store.generate(tmp_path / "manual", "dark_full"), cache)
    key = manual["build_key"]
    ref, obj = paths(cache, key)
    entries = [[key, obj.name, ref.stat().st_ino, obj.stat().st_ino]]
    digest = hashlib.sha256(b"paneskin-retired-v1\0huawei\0" + io._json_bytes(entries))
    journal = cache / ".retired-huawei.json"
    journal.write_bytes(io._json_bytes({"entries": entries, "checksum": digest.hexdigest()}))
    build()
    journal.write_bytes(b"broken")
    new = build(H, 2)
    verify(cache, new, {"manual": key})
    assert inventory(cache)[:2] == (5, 5)
    assert journal.read_bytes() == b"broken"


def test_unsupported_other_selection_defers_collection_until_rebuilt(store):
    cache, build = store.cache, store.build
    store.shared["transparent"] = ("dark_full", 1)
    old, d = build(), build(D)
    path = cache / "themes/deepseek.json"
    selection = json.loads(path.read_bytes())
    selection["version"] = 1
    del selection["profile_checksums"]
    path.write_bytes(io._json_bytes(selection))
    new = build(H, 2)
    assert d["transparent"] == old["dark_full"]
    verify(cache, old, d, new)
    assert inventory(cache)[:2] == (9, 9)
    assert build(D) == d
    assert json.loads(path.read_bytes())["version"] == 2
    verify(cache, d, new)
    assert inventory(cache)[:2] == (6, 6)


def test_changed_current_ref_aborts_entire_batch(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    original = gc.collect

    def switch(*args):
        key = args[-2]["profiles"]["dark_full"]
        ref, _ = paths(cache, key)
        before = ref.read_bytes()
        ref.write_bytes(paths(cache, old["dark_mark"])[0].read_bytes())
        try:
            original(*args)
        finally:
            ref.write_bytes(before)

    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", switch)
        new = build(H, 2)
    verify(cache, old, new)
    assert inventory(cache)[:2] == (8, 8)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


def test_warm_sync_failure_must_not_drain_deferred_retirement(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", lambda *args: None)
        new = build(H, 2)

    with monkeypatch.context() as patch:

        def fail(fd):
            raise OSError("warm sync")

        patch.setattr(os, "fsync", fail)
        with pytest.raises(io.BuildError) as error:
            build(warm=True)
        assert error.value.code == "THEME_SELECTION_DURABILITY_UNCERTAIN"
    verify(cache, old, new)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


def test_sync_gap_allows_readers_holds_leases_and_rechecks_new_alias(store, monkeypatch):
    cache, build = store.cache, store.build
    key = build()["dark_full"]
    ref, obj = paths(cache, key)
    before = ref.read_bytes()
    alias = ref.with_name("e" * 64 + ".json")
    fsync, collect = os.fsync, gc.collect
    observed = []

    def sync(fd):
        # Reader catalog access remains available during every maintenance
        # fsync. Simulate an additional ref appearing before object isolation.
        with held(cache / "catalog.lock", fcntl.LOCK_SH):
            fsync(fd)
        if not ref.exists() and os.path.samestat(ref.parent.stat(), os.fstat(fd)):
            with pytest.raises(BlockingIOError), held(obj / "lease.lock"):
                pytest.fail("standalone orphan collector could acquire this lease")
            with held(cache / "catalog.lock"):
                alias.write_bytes(before)
            observed.append(True)

    def interleave(*args):
        with monkeypatch.context() as patch:
            patch.setattr(os, "fsync", sync)
            collect(*args)

    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", interleave)
        new = build(H, 2)
    assert observed == [True] and alias.read_bytes() == before
    assert io.check(cache, obj.name)["checked"]
    assert inventory(cache)[:2] == (5, 5)
    alias.unlink()
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


@pytest.mark.parametrize("component", ["themes", "locks", "objects", "refs"])
def test_swapped_directory_aborts_collection(store, monkeypatch, component):
    cache, build = store.cache, store.build
    old = build()
    original = gc.collect
    path = cache / component
    moved = cache / "outside"

    def swap(*args):
        path.rename(moved)
        path.symlink_to(moved, target_is_directory=True)
        try:
            original(*args)
        finally:
            path.unlink()
            moved.rename(path)

    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", swap)
        new = build(H, 2)
    verify(cache, old, new)
    assert inventory(cache)[:2] == (8, 8)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


def test_unrelated_unreferenced_object_is_outside_automatic_retirement(store, tmp_path):
    cache, build = store.cache, store.build
    manual = io.build(store.generate(tmp_path / "manual", "dark_mark"), cache)
    ref, obj = paths(cache, manual["build_key"])
    ref.unlink()
    build()
    new = build(H, 2)
    verify(cache, new)
    assert io.check(cache, obj.name)["checked"]
    assert inventory(cache)[:2] == (4, 5)


def crash_warm(cache, version, phase):
    script = """
import os, sys
import paneskin_builtin as b
import paneskin_prebuild as io
cache, version, phase = sys.argv[1:]
b.source_stamp = lambda name: f"{int(version):064x}"
b._toolchain_fingerprint = lambda: "b" * 64
if phase == "detached":
    sync = os.fsync
    def after_remove(fd):
        if os.path.samestat(os.fstat(fd), os.stat(os.path.join(cache, "refs"))):
            os._exit(73)
        sync(fd)
    os.fsync = after_remove
else:
    io._clear_quarantine = lambda *args, **kwargs: os._exit(73)
b.build_builtin("huawei", cache)
"""
    result = subprocess.run(
        [sys.executable, "-c", script, str(cache), str(version), phase],
        cwd=Path(builtin.__file__).parent,
        timeout=15,
    )
    assert result.returncode == 73


def test_hundred_two_theme_upgrades_recover_after_contention_and_crashes(store):
    cache, build = store.cache, store.build
    h, d = build(H), build(D)
    baseline = inventory(cache)
    writer = cache / "locks/theme-fixture.lock"
    writer.touch()
    pinned_ids = set()
    with ExitStack() as readers:
        with held(writer):
            for version in range(2, 102):
                if version <= 3:
                    for key in (*h.values(), *d.values()):
                        _, obj = paths(cache, key)
                        readers.enter_context(held(obj / "lease.lock", fcntl.LOCK_SH))
                        pinned_ids.add(obj.name)
                h, d = build(H, version), build(D, version)
        blocked = inventory(cache)
        assert blocked[:2] == (606, 606)
        assert not list(cache.glob(".retired-*"))
        assert len(list((cache / "locks").glob("builtin-*.lock"))) <= 256

        # Force both crash injections into a run of unleased candidates.
        blocked_ids = {paths(cache, k)[1].name for k in (*h.values(), *d.values())} | pinned_ids
        start = min(p.name for p in (cache / "objects").iterdir() if p.name not in blocked_ids)
        marker = f"{int(start, 16) - 1:064x}"
        (cache / gc.CURSOR).write_text(marker)
        crash_warm(cache, 101, "detached")
        assert inventory(cache)[0] < blocked[0] and inventory(cache)[1] == blocked[1]
        (cache / gc.CURSOR).write_text(marker)
        crash_warm(cache, 101, "isolated")
        assert list((cache / "objects").glob(".gc-*"))
        (cache / gc.CURSOR).write_bytes(b"broken")
        assert build(warm=True) == h
        (cache / gc.CURSOR).unlink()
        # Keep more than one full batch leased. Even a single theme's warm
        # builds must reach the rest of both themes' abandoned publications.
        for passes in range(1, 100):
            assert build(warm=True) == h
            if len(list((cache / "objects").iterdir())) == 18:
                break
        pinned = inventory(cache)
        assert pinned[:2] == (18, 18)
        verify(cache, h, d)
    assert build(D, warm=True) == d
    assert build(H, warm=True) == h
    after = inventory(cache)
    print(f"100 upgrades: {baseline} -> {blocked} -> {pinned} -> {after}, {passes + 3} warm hits")
    assert after[:2] == (6, 6) and after[2] < blocked[2] / 95
    verify(cache, h, d)


def test_only_checked_builtin_keys_with_matching_manifests_can_retire(store, tmp_path):
    cache, build = store.cache, store.build
    old = build()
    key = old["dark_full"]
    body = key[:40]
    tag = hashlib.sha256(b"paneskin-builtin-key-v1\0" + bytes.fromhex(body)).hexdigest()
    assert key == body + tag[:24] and io.HEX.fullmatch(key)
    assert all(io._is_builtin_key(k) for k in old.values())

    # Make a complete, self-consistent legacy object that matches all but
    # one hex digit of the domain check, including the lock stripe.
    manual = io.build(store.generate(tmp_path / "source", "dark_full"), cache)
    assert not io._is_builtin_key(manual["build_key"])
    ref, obj = paths(cache, manual["build_key"])
    almost = key[:-1] + ("0" if key[-1] != "0" else "1")
    manifest = json.loads((obj / "manifest.json").read_bytes())
    manifest["build_key"] = almost
    raw = io._json_bytes(manifest)
    (obj / "manifest.json").write_bytes(raw)
    artifact = hashlib.sha256(raw).hexdigest()
    obj.rename(obj.with_name(artifact))
    ref.write_bytes(io._json_bytes({"artifact_id": artifact}))
    ref.rename(ref.with_name(f"{almost}.json"))

    # Even a correctly tagged key naming another key's artifact is insufficient.
    other = old["dark_mark"]
    wrong_ref, wrong_obj = paths(cache, other)
    wrong_ref.write_bytes(io._json_bytes({"artifact_id": artifact}))
    new = build(H, 2)
    assert wrong_ref.is_file() and wrong_obj.is_dir()
    verify(cache, new, {"legacy": almost})
    wrong_ref.unlink()
    assert build(warm=True) == new
    assert not wrong_obj.exists()
    verify(cache, new, {"legacy": almost})
    assert inventory(cache)[:2] == (5, 5)


@pytest.mark.parametrize("kind", ["missing", "damaged", "symlink", "fifo", "hardlink", "full"])
def test_cursor_cannot_authorize_or_prevent_collection(store, monkeypatch, kind):
    cache, build = store.cache, store.build
    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", lambda *args: None)
        for version in range(1, 5):
            latest = build(H, version)
    assert inventory(cache)[:2] == (16, 16)
    cursor = cache / gc.CURSOR
    target = cache / "unrelated"
    target.write_bytes(b"keep")
    if kind == "damaged":
        cursor.write_bytes(b"../unrelated")
    elif kind == "symlink":
        cursor.symlink_to(target)
    elif kind == "fifo":
        os.mkfifo(cursor)
    elif kind == "hardlink":
        os.link(target, cursor)
    elif kind == "full":
        replace = os.replace
        calls = []

        def no_space(src, dst, **kwargs):
            if dst == gc.CURSOR:
                calls.append(dst)
                raise OSError(errno.ENOSPC, "disk full")
            replace(src, dst, **kwargs)

        monkeypatch.setattr(os, "replace", no_space)
    assert build(warm=True) == latest
    assert inventory(cache)[:2] == (8, 8)
    if kind == "full":
        assert calls == [gc.CURSOR] and not cursor.exists()
    elif kind == "symlink":
        assert cursor.is_symlink()
    elif kind == "fifo":
        assert cursor.is_fifo()
    elif kind == "hardlink":
        assert cursor.samefile(target)
    else:
        assert io.HEX.fullmatch(cursor.read_text())
    assert build(warm=True) == latest
    assert inventory(cache)[:2] == (4, 4)
    assert target.read_bytes() == b"keep"
    verify(cache, latest)


def test_no_space_during_build_preserves_selection_then_retries_orphans(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    selection = cache / "themes/huawei.json"
    before = selection.read_bytes()
    commit = io._commit_ref
    artifacts = []

    def no_space(refs, temporary, key, artifact):
        artifacts.append(artifact)
        if len(artifacts) == 2:
            raise OSError(errno.ENOSPC, "disk full")
        commit(refs, temporary, key, artifact)

    with monkeypatch.context() as patch:
        patch.setattr(io, "_commit_ref", no_space)
        with pytest.raises(OSError) as error:
            build(H, 2)
        assert error.value.errno == errno.ENOSPC
    assert selection.read_bytes() == before
    assert inventory(cache)[:2] == (5, 6)
    verify(cache, old)
    new = build(H, 3)
    verify(cache, new)
    assert all(not (cache / "objects" / artifact).exists() for artifact in artifacts)
    assert inventory(cache)[:2] == (4, 4)


def test_republication_does_not_retarget_interrupted_isolation(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    with monkeypatch.context() as patch:
        patch.setattr(gc, "_finish", lambda *a: None)
        build(H, 2)
    isolated = list((cache / "objects").glob(".gc-*"))
    assert len(isolated) == 4
    # A stale private name cannot authorize touching changed regular files.
    changed = isolated[0] / "frames.bin"
    changed.write_bytes(b"keep")
    assert build(H, 1) == old
    verify(cache, old)
    assert changed.read_bytes() == b"keep"
    assert inventory(cache)[:2] == (4, 5)
    assert build(warm=True) == old
    assert changed.read_bytes() == b"keep"


def test_wrong_isolation_identity_rejected_even_when_only_empty_directory_remains(store):
    cache, build = store.cache, store.build
    old = build()
    key = old["dark_full"]
    _, obj = paths(cache, key)
    with io._fd(io._root(obj)[1]) as fd:
        stale = obj.with_name(gc._trash(key, obj.name, fd, io._repair_shape(fd)))
    stale.mkdir()
    assert build(warm=True) == old
    assert stale.is_dir() and obj.is_dir()
    verify(cache, old)


def test_busy_prefix_cannot_starve_newer_work(store, monkeypatch):
    cache, build = store.cache, store.build
    first = build()
    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", lambda *args: None)
        new = build(H, 2)
    monkeypatch.setattr(gc, "MAX_BATCH", 2)
    directories = sorted(paths(cache, key)[1] for key in first.values())
    (cache / gc.CURSOR).write_bytes(b"0" * 64)
    with held(directories[0] / "lease.lock"), held(directories[1] / "lease.lock"):
        assert build(warm=True) == new
        assert inventory(cache)[:2] == (8, 8)
        assert build(warm=True) == new
        assert inventory(cache)[:2] == (6, 6)
        assert all(obj.exists() for obj in directories[:2])
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)
    verify(cache, new)


def test_maintenance_never_reads_pack_or_validates_manifest_under_catalog_ex(store, monkeypatch):
    cache, build = store.cache, store.build
    build()
    collect, validate = gc.collect, io.validate_manifest
    checked = []

    def inspect(*args, **kwargs):
        with held(cache / "catalog.lock"):
            checked.append(True)
            return validate(*args, **kwargs)

    def guard(*args):
        with monkeypatch.context() as patch:
            patch.setattr(os, "pread", lambda *a: pytest.fail("maintenance read pack payload"))
            patch.setattr(io, "validate_manifest", inspect)
            collect(*args)

    monkeypatch.setattr(gc, "collect", guard)
    new = build(H, 2)
    assert len(checked) == 4
    assert inventory(cache)[:2] == (4, 4)
    verify(cache, new)


def test_other_process_cannot_retire_shared_profile_during_generation(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    with monkeypatch.context() as patch:
        patch.setattr(gc, "collect", lambda *args: None)
        new = build(H, 2)
    store.shared["transparent"] = ("dark_full", 1)
    ready = []

    def generate(path, profile):
        if profile == "idle_actions":
            # The first profile has released its key lock. A different
            # process has enough information to retire it unless it also
            # observes the still-active DeepSeek writer.
            script = """
import sys
import paneskin_builtin as b
b.source_stamp = lambda name: f"{2:064x}"
b._toolchain_fingerprint = lambda: "b" * 64
assert b.build_builtin("huawei", sys.argv[1])["reused"]
"""
            subprocess.run(
                [sys.executable, "-c", script, str(cache)],
                cwd=Path(builtin.__file__).parent,
                timeout=15,
                check=True,
            )
            verify(cache, old, new)
            ready.append(True)
        return store.generate(path, profile)

    monkeypatch.setattr(builtin.BUILTINS[D], "generate", generate)
    d = build(D)
    assert ready == [True] and d["transparent"] == old["dark_full"]
    verify(cache, d, new)
    assert inventory(cache)[:2] == (6, 6)


def test_catalog_lock_conversion_rejects_new_alias(store, monkeypatch):
    cache, build = store.cache, store.build
    old = build()
    ref, obj = paths(cache, old["dark_full"])
    alias = ref.with_name("e" * 64 + ".json")
    catalog = (cache / "catalog.lock").stat()
    flock = fcntl.flock

    def change_between_locks(fd, mode):
        if mode == gc.TRY_EX and os.path.samestat(catalog, os.fstat(fd)) and not alias.exists():
            flock(fd, fcntl.LOCK_UN)
            alias.write_bytes(ref.read_bytes())
        flock(fd, mode)

    with monkeypatch.context() as patch:
        patch.setattr(fcntl, "flock", change_between_locks)
        new = build(H, 2)
    verify(cache, old, new)
    assert obj.exists() and alias.read_bytes() == ref.read_bytes()
    assert inventory(cache)[:2] == (9, 8)
    alias.unlink()
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)


def test_historical_lock_files_remain_untouched_and_do_not_exhaust_budget(store):
    cache, build = store.cache, store.build
    build()
    locks = cache / "locks"
    for index in range(8200):
        (locks / f"{index:064x}.lock").touch()
    new = build(H, 2)
    assert inventory(cache)[:2] == (4, 4)
    assert len(list(locks.glob("0*.lock"))) == 8200
    verify(cache, new)


def test_swapping_two_obsolete_refs_cannot_transfer_ownership(store):
    cache, build = store.cache, store.build
    old = build()
    left, a = paths(cache, old["dark_full"])
    right, b = paths(cache, old["dark_mark"])
    before_left, before_right = left.read_bytes(), right.read_bytes()
    left.write_bytes(before_right)
    right.write_bytes(before_left)
    new = build(H, 2)
    assert left.read_bytes() == before_right and right.read_bytes() == before_left
    assert a.is_dir() and b.is_dir()
    assert inventory(cache)[:2] == (6, 6)
    left.write_bytes(before_left)
    right.write_bytes(before_right)
    assert build(warm=True) == new
    assert inventory(cache)[:2] == (4, 4)
    verify(cache, new)


def test_interrupted_stage_requires_build_lock_and_known_files(store):
    store.build()
    recipe = store.generate(store.cache.parent / "unfinished", "new_profile")
    child = """
import os, sys
import paneskin_prebuild as io
def die(stage, *args):
    io._write_new(stage, "frames.bin", b"partial")
    os._exit(74)
io._make_pack = die
io.build(sys.argv[1], sys.argv[2], _builtin=True)
"""
    result = subprocess.run(
        [sys.executable, "-c", child, str(recipe), str(store.cache)],
        cwd=Path(builtin.__file__).parent,
    )
    assert result.returncode == 74
    staging = store.cache / ".staging"
    (stage,) = staging.iterdir()
    key = gc.STAGE.fullmatch(stage.name)[1]
    manual = staging / ("a" * 32)
    manual.mkdir()
    (manual / "frames.bin").write_bytes(b"manual")
    with held(store.cache / "locks" / io._build_lock_name(key)):
        store.build(warm=True)
        assert (stage / "frames.bin").read_bytes() == b"partial"
    link = stage / "manifest.json"
    link.symlink_to(manual / "frames.bin")
    store.build(warm=True)
    assert link.is_symlink() and (stage / "frames.bin").exists()
    link.unlink()
    store.build(warm=True)
    assert not stage.exists()
    assert (manual / "frames.bin").read_bytes() == b"manual"
