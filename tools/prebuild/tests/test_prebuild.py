from __future__ import annotations

import contextlib
import copy
import fcntl
import hashlib
import io
from itertools import product
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import threading

import pytest
from PIL import Image, PngImagePlugin

import paneskin_prebuild as prebuild

ROOT = Path(__file__).resolve().parents[3]


@pytest.fixture
def package(tmp_path):
    root = tmp_path.resolve()
    source = root / "source"
    source.mkdir()
    metadata = PngImagePlugin.PngInfo()
    metadata.add_text("private_note", "strip me")
    for name, color in [("red.png", (255, 0, 0, 255)), ("green.png", (0, 255, 0, 128))]:
        Image.new("RGBA", (16, 16), color).save(source / name, pnginfo=metadata)
    recipe = source / "recipe.json"
    recipe.write_text(
        json.dumps(
            {
                "clips": [
                    {
                        "id": "main",
                        "native_fps": {"num": 60, "den": 1},
                        "durations_us": [16667, 16667, 16667],
                        "variants": [
                            {"id": "small", "frames": ["red.png", "green.png", "red.png"]}
                        ],
                    }
                ]
            }
        )
    )
    return recipe, root / "cache"


def edit_recipe(path, transform):
    recipe = json.loads(path.read_bytes())
    transform(recipe)
    path.write_text(json.dumps(recipe))


def refs(cache):
    return {path.name: path.read_bytes() for path in (cache / "refs").glob("*.json")}


def manifest(cache, result):
    return json.loads((cache / "objects" / result["artifact_id"] / "manifest.json").read_bytes())


def cache_snapshot(cache):
    return {
        str(p.relative_to(cache)): (p.stat().st_ino, p.read_bytes())
        for p in cache.rglob("*")
        if p.is_file()
    }


def test_shared_rust_schema_semantic_cases():
    cases = json.loads((ROOT / "tests/fixtures/assets/cases.json").read_bytes())
    assert len(cases) >= 18
    for case in cases:
        if case["valid"]:
            assert prebuild.validate_manifest(case["manifest"]) == case["manifest"], case["name"]
        else:
            with pytest.raises(prebuild.BuildError):
                prebuild.validate_manifest(case["manifest"])


def test_duplicate_json_keys_and_nonfinite_values_are_rejected():
    for raw in [b'{"a":1,"a":2}', b'{"a":NaN}', b'{"a":Infinity}']:
        with pytest.raises(prebuild.BuildError):
            prebuild._decode_json(raw)


def test_build_deduplicates_normalizes_and_check_is_read_only(package):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    assert result["reused"] is False
    assert result["blobs"] == 2
    value = manifest(cache, result)
    indices = value["clips"][0]["variants"][0]["frame_blob_indices"]
    assert indices == [0, 1, 0]
    obj = cache / "objects" / result["artifact_id"]
    raw = (obj / "manifest.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == result["artifact_id"]
    pack = (obj / "frames.bin").read_bytes()
    assert hashlib.sha256(pack).hexdigest() == value["pack"]["sha256"]
    for blob in value["blobs"]:
        data = pack[blob["offset"] : blob["offset"] + blob["length"]]
        with Image.open(io.BytesIO(data)) as image:
            image.load()
            assert image.mode == "RGBA"
            assert image.info == {}
    before = cache_snapshot(cache)
    assert prebuild.check(cache, result["artifact_id"])["checked"]
    assert prebuild.check(cache, build_key=result["build_key"])["checked"]
    after = cache_snapshot(cache)
    assert after == before


def test_three_sample_timelines_encode_unique_sources_once(package, monkeypatch):
    recipe, cache = package
    source = recipe.parent
    (source / "copy.png").write_bytes((source / "red.png").read_bytes())
    Image.new("RGB", (16, 16), "red").save(source / "rgb.png")
    paths = ("red.png", "green.png", "copy.png", "rgb.png")
    timelines = list(product(paths, repeat=3))
    clip = json.loads(recipe.read_bytes())["clips"][0]
    clips = [
        {**clip, "id": f"clip{i}", "variants": [{"id": "small", "frames": frames}]}
        for i, frames in enumerate(timelines)
    ]
    recipe.write_text(json.dumps({"clips": clips}))
    calls = []
    png = prebuild._png

    def counted(data, *, normalized=False):
        if not normalized:
            calls.append(data)
        return png(data, normalized=normalized)

    monkeypatch.setattr(prebuild, "_png", counted)
    result = prebuild.build(recipe, cache)
    assert set(calls) == {(source / path).read_bytes() for path in paths}
    assert len(calls) == 3 and result["blobs"] == 2
    clips = manifest(cache, result)["clips"]
    for clip, frames in zip(clips, timelines, strict=True):
        assert clip["variants"][0]["frame_blob_indices"] == [int(f == "green.png") for f in frames]


def test_identical_inputs_reuse_without_encoding_and_preserve_lease_inode(package, monkeypatch):
    recipe, cache = package
    original = prebuild.build(recipe, cache)
    lease = cache / "objects" / original["artifact_id"] / "lease.lock"
    inode = lease.stat().st_ino
    monkeypatch.setattr(
        prebuild, "_make_pack", lambda *a: pytest.fail("valid cached build encoded again")
    )
    reused = prebuild.build(recipe, cache)
    assert reused["reused"]
    assert reused["artifact_id"] == original["artifact_id"]
    assert lease.stat().st_ino == inode


def test_build_and_check_report_the_same_pinned_artifact(package):
    recipe, cache = package
    built = prebuild.build(recipe, cache)
    info = {key: built[key] for key in ("artifact_id", "build_key", "pack_bytes", "blobs")}
    assert built == {**info, "cache": str(cache), "reused": False, "repaired": False}
    assert prebuild.build(recipe, cache) == {**built, "reused": True}
    assert prebuild.check(cache, built["artifact_id"]) == {**info, "checked": True}
    assert prebuild.check(cache, build_key=built["build_key"]) == {**info, "checked": True}


def test_content_identity_is_portable_and_includes_unused_tree_entries(package):
    import shutil

    recipe, cache = package
    first = prebuild.build(recipe, cache)
    other = recipe.parent.parent / "copy"
    shutil.copytree(recipe.parent, other)
    second = prebuild.build(other / recipe.name, cache)
    assert first["build_key"] == second["build_key"]
    assert first["artifact_id"] == second["artifact_id"]
    (recipe.parent / "empty-directory").mkdir()
    third = prebuild.build(recipe, cache)
    assert third["build_key"] != first["build_key"]
    assert manifest(cache, third)["pack"] == manifest(cache, first)["pack"]


@pytest.mark.parametrize(
    "path", ["../red.png", "/red.png", "a/../red.png", "./red.png", "red\\x", ""]
)
def test_recipe_paths_cannot_escape_package(package, path):
    recipe, cache = package
    edit_recipe(
        recipe, lambda value: value["clips"][0]["variants"][0]["frames"].__setitem__(0, path)
    )
    with pytest.raises(prebuild.BuildError):
        prebuild.build(recipe, cache)
    assert not cache.exists()


def test_source_symlinks_and_nonregular_files_are_rejected(package):
    recipe, cache = package
    alias = recipe.parent / "unused-link"
    alias.symlink_to(recipe.parent / "red.png")
    with pytest.raises(prebuild.BuildError, match="symlink"):
        prebuild.build(recipe, cache)
    alias.unlink()
    os.mkfifo(alias)
    with pytest.raises(prebuild.BuildError, match="nonregular"):
        prebuild.build(recipe, cache)
    assert not cache.exists()


def test_root_intermediate_symlink_never_creates_descendants(package):
    recipe, cache = package
    alias = recipe.parent.parent / "alias"
    alias.symlink_to(recipe.parent.parent, target_is_directory=True)
    with pytest.raises(OSError):
        prebuild.build(recipe, alias / "must-not-exist" / "cache")
    assert not (recipe.parent.parent / "must-not-exist").exists()
    with pytest.raises(OSError):
        prebuild.build(alias / "source" / "recipe.json", cache)


def test_cache_cannot_live_under_source_root(package):
    recipe, _ = package
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, recipe.parent / "nested-cache")
    assert error.value.code == "CACHE_IN_SOURCE"
    assert not (recipe.parent / "nested-cache").exists()


def test_apng_and_corrupted_iend_crc_are_rejected(package):
    recipe, cache = package
    frame = recipe.parent / "red.png"
    original = frame.read_bytes()
    Image.new("RGBA", (16, 16), "red").save(
        frame, save_all=True, append_images=[Image.new("RGBA", (16, 16), "green")], duration=100
    )
    with pytest.raises(prebuild.BuildError):
        prebuild.build(recipe, cache)
    broken = bytearray(original)
    broken[-1] ^= 1
    frame.write_bytes(broken)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "PNG_CRC"


def test_every_crc_bit_is_checked_for_source_and_cached_png(package):
    data = (package[0].parent / "red.png").read_bytes()
    for normalized, raw in [(False, data), (True, prebuild._png(data)[0])]:
        offset = 8
        while offset < len(raw):
            offset += 12 + int.from_bytes(raw[offset : offset + 4], "big")
            for bit in range(32):
                damaged = bytearray(raw)
                damaged[offset - 4 + bit // 8] ^= 1 << (bit % 8)
                with pytest.raises(prebuild.BuildError) as error:
                    prebuild._png(bytes(damaged), normalized=normalized)
                assert error.value.code == "PNG_CRC"


def test_recipe_and_manifest_require_positive_integer_durations_with_bounded_sum(package):
    recipe, cache = package
    source = json.loads(recipe.read_bytes())
    packed = manifest(cache, prebuild.build(recipe, cache))
    values = (True, 1.0, -1, 0, 1, prebuild.U64 // 2, prebuild.U64 - 1, prebuild.U64)
    for pair in product(values, repeat=2):
        valid = all(type(n) is int and n > 0 for n in pair) and sum(pair) + 1 <= prebuild.U64
        for value, validate in [(source, prebuild._recipe), (packed, prebuild.validate_manifest)]:
            value["clips"][0]["durations_us"] = [*pair, 1]
            if valid:
                validate(value)
            else:
                with pytest.raises(prebuild.BuildError):
                    validate(value)


def test_invalid_numeric_types_fail_before_publication(package):
    recipe, cache = package
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 1.0))
    with pytest.raises(prebuild.BuildError):
        prebuild.build(recipe, cache)
    assert not cache.exists()


def test_source_change_during_build_leaves_existing_refs_untouched(package, monkeypatch):
    recipe, cache = package
    prebuild.build(recipe, cache)
    before = refs(cache)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    original = prebuild._make_pack

    def changed(*args):
        result = original(*args)
        (recipe.parent / "late.txt").write_text("changed during build")
        return result

    monkeypatch.setattr(prebuild, "_make_pack", changed)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "SOURCE_CHANGED"
    assert refs(cache) == before
    assert list((cache / ".staging").iterdir()) == []


def test_precommit_failure_keeps_old_ref_and_only_complete_objects(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    before = refs(cache)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    monkeypatch.setattr(
        prebuild,
        "_replace_ref",
        lambda *args: (_ for _ in ()).throw(OSError("injected before replace")),
    )
    with pytest.raises(OSError):
        prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert prebuild.check(cache, first["artifact_id"])["checked"]
    for obj in (cache / "objects").iterdir():
        assert prebuild.check(cache, obj.name)["checked"]
    assert list((cache / ".staging").iterdir()) == []


def test_reference_fsync_failure_leaves_no_unpublished_reference(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    before = refs(cache)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    fsync = os.fsync

    def fail_reference(fd):
        if stat.S_ISREG(os.fstat(fd).st_mode) and os.pread(fd, 16, 0).startswith(
            b'{"artifact_id":'
        ):
            raise OSError("reference fsync")
        fsync(fd)

    with monkeypatch.context() as patch:
        patch.setattr(os, "fsync", fail_reference)
        with pytest.raises(OSError, match="reference fsync"):
            prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert prebuild.check(cache, build_key=first["build_key"])["checked"]


@pytest.mark.parametrize("repair", [False, True])
@pytest.mark.parametrize("phase", ["refs", "root", "after_replace"])
def test_postcommit_failure_never_rolls_back_or_claims_durability(
    package, monkeypatch, phase, repair
):
    recipe, cache = package
    if repair:
        first = prebuild.build(recipe, cache)
        obj = damage_pack(cache, first)
        old_inode = (obj / "lease.lock").stat().st_ino
    replace = prebuild._replace_ref
    fsync = os.fsync
    in_commit = False

    def committing(*args):
        nonlocal in_commit
        in_commit = True
        replace(*args)
        if phase == "after_replace":
            raise OSError("injected after successful ref replacement")

    def failed_fsync(fd):
        if in_commit and phase != "after_replace":
            directory = cache / "refs" if phase == "refs" else cache
            if os.path.samestat(os.fstat(fd), directory.stat()):
                raise OSError("injected directory sync failure")
        return fsync(fd)

    monkeypatch.setattr(prebuild, "_replace_ref", committing)
    monkeypatch.setattr(os, "fsync", failed_fsync)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "REF_DURABILITY_UNCERTAIN"
    artifact = error.value.artifact_id
    assert artifact is not None and artifact in str(error.value)
    assert prebuild.check(cache, artifact)["checked"]
    assert any(json.loads(raw)["artifact_id"] == artifact for raw in refs(cache).values())
    if repair:
        assert artifact == first["artifact_id"]
        assert (obj / "lease.lock").stat().st_ino != old_inode


def test_corrupt_existing_artifact_with_active_lease_is_not_replaced(package):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    obj = cache / "objects" / result["artifact_id"]
    lease_inode = (obj / "lease.lock").stat().st_ino
    pack = obj / "frames.bin"
    damaged = bytearray(pack.read_bytes())
    damaged[-1] ^= 1
    pack.write_bytes(damaged)
    before = refs(cache)
    with (obj / "lease.lock").open("rb") as active:
        fcntl.flock(active, fcntl.LOCK_SH)
        with pytest.raises(prebuild.BuildError) as error:
            prebuild.build(recipe, cache)
        assert error.value.code == "ARTIFACT_BUSY"
    assert pack.read_bytes() == damaged
    assert (obj / "lease.lock").stat().st_ino == lease_inode
    assert refs(cache) == before


def test_old_active_lease_does_not_block_new_input_publication(package):
    recipe, cache = package
    old = prebuild.build(recipe, cache)
    lease = (cache / "objects" / old["artifact_id"] / "lease.lock").open("rb")
    fcntl.flock(lease, fcntl.LOCK_SH)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    done = threading.Event()
    outcomes = []

    def publish():
        try:
            outcomes.append(prebuild.build(recipe, cache))
        except BaseException as error:
            outcomes.append(error)
        finally:
            done.set()

    builder = threading.Thread(target=publish)
    builder.start()
    completed_while_held = done.wait(3)
    lease.close()
    builder.join(timeout=3)
    assert completed_while_held, "new publication waited for an old reader lease"
    assert len(outcomes) == 1 and isinstance(outcomes[0], dict)
    assert outcomes[0]["artifact_id"] != old["artifact_id"]
    assert prebuild.check(cache, old["artifact_id"])["checked"]


@pytest.mark.parametrize("repair", [False, True])
def test_concurrent_same_key_builds_encode_once_and_publish_complete_objects(package, repair):
    recipe, cache = package
    if repair:
        first = prebuild.build(recipe, cache)
        damage_pack(cache, first)
    marker = recipe.parent.parent / "encodes.txt"
    script = """import pathlib,sys; import paneskin_prebuild as p
old=p._make_pack
def counted(*args):
 with pathlib.Path(sys.argv[3]).open("a") as f: f.write("encode\\n")
 return old(*args)
p._make_pack=counted
print(p.build(sys.argv[1],sys.argv[2]))
"""
    children = [
        subprocess.Popen(
            [sys.executable, "-c", script, str(recipe), str(cache), str(marker)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        for _ in range(2)
    ]
    try:
        outputs = [child.communicate(timeout=15) for child in children]
        assert [child.returncode for child in children] == [0, 0], outputs
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
                child.wait()
    assert marker.read_text().splitlines() == ["encode"]
    objects = list((cache / "objects").iterdir())
    assert len(objects) == 1
    if repair:
        assert objects[0].name == first["artifact_id"]
    assert prebuild.check(cache, objects[0].name)["checked"]
    assert list((cache / ".staging").iterdir()) == []


def test_cli_json_errors_and_missing_check_never_create_cache(package):
    recipe, cache = package
    invalid = subprocess.run(
        [
            sys.executable,
            "-m",
            "paneskin_prebuild",
            "check",
            "--cache",
            str(cache),
            "--artifact",
            "0" * 64,
        ],
        capture_output=True,
        text=True,
        timeout=5,
    )
    assert invalid.returncode == 1 and not invalid.stdout
    assert not cache.exists()
    built = subprocess.run(
        [
            sys.executable,
            "-m",
            "paneskin_prebuild",
            "build",
            "--source",
            str(recipe),
            "--cache",
            str(cache),
        ],
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert built.returncode == 0, built.stderr
    assert not built.stderr
    artifact = json.loads(built.stdout)["artifact_id"]
    checked = subprocess.run(
        [
            sys.executable,
            "-m",
            "paneskin_prebuild",
            "check",
            "--cache",
            str(cache),
            "--artifact",
            artifact,
        ],
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert checked.returncode == 0, checked.stderr
    assert json.loads(checked.stdout)["checked"]


def test_manifest_strict_integer_digest_and_unordered_blob_parity():
    base = json.loads((ROOT / "tests/fixtures/assets/valid.json").read_bytes())
    unsorted = copy.deepcopy(base)
    unsorted["blobs"].reverse()
    for variant in unsorted["clips"][0]["variants"]:
        variant["frame_blob_indices"] = [1 - index for index in variant["frame_blob_indices"]]
    prebuild.validate_manifest(unsorted)
    for field in ["build_key", "builder", "pack", "blob"]:
        invalid = copy.deepcopy(base)
        if field == "build_key":
            invalid["build_key"] += "\n"
        elif field == "builder":
            invalid["builder"]["name"] += "\n"
        elif field == "pack":
            invalid["pack"]["sha256"] += "\n"
        else:
            invalid["blobs"][0]["sha256"] += "\n"
        with pytest.raises(prebuild.BuildError):
            prebuild.validate_manifest(invalid)


@pytest.mark.parametrize("method,name", [("version_codec", "zlib"), ("version_feature", "zlib_ng")])
def test_build_identity_includes_actual_pillow_encoder_versions(package, monkeypatch, method, name):
    from PIL import features

    recipe, _ = package
    _, root = prebuild._root(recipe.parent)
    with prebuild._fd(root):
        snapshot = prebuild._snapshot(root)
    raw, schema = recipe.read_bytes(), prebuild.schema_bytes()
    before = prebuild._build_key(snapshot, raw, schema)
    original = getattr(features, method)
    monkeypatch.setattr(
        features, method, lambda value: "different-encoder" if value == name else original(value)
    )
    assert prebuild._build_key(snapshot, raw, schema) != before


def test_explicit_build_repairs_damaged_ref_after_validating_replacement(package):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    ref = cache / "refs" / f"{first['build_key']}.json"
    ref.write_bytes(b"damaged reference")
    repaired = prebuild.build(recipe, cache)
    assert repaired["artifact_id"] == first["artifact_id"]
    assert json.loads(ref.read_bytes())["artifact_id"] == repaired["artifact_id"]
    assert prebuild.check(cache, repaired["artifact_id"])["checked"]


def test_explicit_build_repairs_unleased_same_identity_corruption(package):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = cache / "objects" / first["artifact_id"]
    old_lease_inode = (obj / "lease.lock").stat().st_ino
    damaged = bytearray((obj / "frames.bin").read_bytes())
    damaged[-1] ^= 1
    (obj / "frames.bin").write_bytes(damaged)
    repaired = prebuild.build(recipe, cache)
    assert repaired["artifact_id"] == first["artifact_id"]
    assert (obj / "lease.lock").stat().st_ino != old_lease_inode
    assert prebuild.check(cache, repaired["artifact_id"])["checked"]


def damage_pack(cache, result):
    obj = cache / "objects" / result["artifact_id"]
    pack = obj / "frames.bin"
    broken = bytearray(pack.read_bytes())
    broken[-1] ^= 1
    pack.write_bytes(broken)
    return obj


@pytest.mark.parametrize("missing", ["manifest.json", "frames.bin"])
def test_build_repairs_missing_data_only_with_valid_lease(package, missing):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = cache / "objects" / first["artifact_id"]
    (obj / missing).unlink()
    repaired = prebuild.build(recipe, cache)
    assert repaired["repaired"]
    assert repaired["artifact_id"] == first["artifact_id"]
    assert prebuild.check(cache, repaired["artifact_id"])["checked"]


@pytest.mark.parametrize("kind", ["missing", "symlink", "directory", "nonempty", "hardlink"])
def test_build_refuses_unsafe_lease_without_replacing_any_object(package, kind):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    lease = obj / "lease.lock"
    lease.unlink()
    if kind == "symlink":
        lease.symlink_to(obj / "frames.bin")
    elif kind == "directory":
        lease.mkdir()
    elif kind == "nonempty":
        lease.write_bytes(b"unexpected lease data")
    elif kind == "hardlink":
        other = cache / "other-lock"
        other.write_bytes(b"")
        os.link(other, lease)
    before = refs(cache)
    broken = (obj / "frames.bin").read_bytes()
    with pytest.raises((prebuild.BuildError, OSError)):
        prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert (obj / "frames.bin").read_bytes() == broken
    assert not (cache / ".quarantine").exists()


@pytest.mark.parametrize("kind", ["symlink", "directory"])
def test_build_does_not_replace_unsafe_ref_entries(package, kind):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    ref = cache / "refs" / f"{first['build_key']}.json"
    ref.unlink()
    sentinel = cache / "sentinel"
    sentinel.write_bytes(b"not a ref")
    if kind == "symlink":
        ref.symlink_to(sentinel)
    else:
        ref.mkdir()
    with pytest.raises((prebuild.BuildError, OSError)):
        prebuild.build(recipe, cache)
    assert sentinel.read_bytes() == b"not a ref"
    assert ref.is_symlink() if kind == "symlink" else ref.is_dir()


def test_repair_stage_is_fully_checked_before_old_object_is_isolated(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    before = (obj / "frames.bin").read_bytes()
    old_inode = (obj / "lease.lock").stat().st_ino
    original = prebuild._make_pack

    def bad_stage(stage, *args):
        value = original(stage, *args)
        fd = os.open("frames.bin", os.O_RDWR, dir_fd=stage)
        try:
            os.pwrite(fd, b"!", value["pack"]["bytes"] - 1)
        finally:
            os.close(fd)
        return value

    monkeypatch.setattr(prebuild, "_make_pack", bad_stage)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "PACK_HASH"
    assert (obj / "frames.bin").read_bytes() == before
    assert (obj / "lease.lock").stat().st_ino == old_inode
    assert not (cache / ".quarantine").exists()


def test_repair_publication_failure_rolls_back_without_changing_ref(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    broken = (obj / "frames.bin").read_bytes()
    old_inode = (obj / "lease.lock").stat().st_ino
    before = refs(cache)
    original = os.rename

    def fail_new_stage(source, destination, **kwargs):
        if destination == first["artifact_id"] and source != first["artifact_id"]:
            # Stage directories contain both manifest and frames; the quarantine
            # source is under another fd and remains recognizable by its old lease.
            source_dir = kwargs.get("src_dir_fd")
            inode = os.stat(f"{source}/lease.lock", dir_fd=source_dir).st_ino
            if inode != old_inode:
                raise OSError("injected stage publication failure")
        return original(source, destination, **kwargs)

    monkeypatch.setattr(os, "rename", fail_new_stage)
    with pytest.raises(OSError, match="injected"):
        prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert (obj / "lease.lock").stat().st_ino == old_inode
    assert (obj / "frames.bin").read_bytes() == broken
    assert list((cache / ".quarantine").iterdir()) == []


def test_failed_rollback_reports_uncertain_object_location_with_ref_unchanged(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    damage_pack(cache, first)
    before = refs(cache)
    original = os.rename

    def fail_restoration(source, destination, **kwargs):
        if destination == first["artifact_id"]:
            raise OSError("injected publication and rollback failure")
        return original(source, destination, **kwargs)

    monkeypatch.setattr(os, "rename", fail_restoration)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "OBJECT_RECOVERY_UNCERTAIN_REF_UNCHANGED"
    assert error.value.artifact_id == first["artifact_id"]
    assert ".quarantine/" in str(error.value)
    assert refs(cache) == before
    assert not (cache / "objects" / first["artifact_id"]).exists()
    assert len(list((cache / ".quarantine").iterdir())) == 1


def test_failed_cleanup_retains_one_quarantine_without_unbounded_accumulation(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    damage_pack(cache, first)
    original = prebuild._clear_quarantine
    monkeypatch.setattr(
        prebuild,
        "_clear_quarantine",
        lambda *args: (_ for _ in ()).throw(OSError("cleanup failed")),
    )
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "PUBLISHED_QUARANTINE_CLEANUP_FAILED"
    assert prebuild.check(cache, first["artifact_id"])["checked"]
    assert len(list((cache / ".quarantine").iterdir())) == 1
    damage_pack(cache, first)
    monkeypatch.setattr(prebuild, "_clear_quarantine", original)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "QUARANTINE_PENDING"
    assert len(list((cache / ".quarantine").iterdir())) == 1


@pytest.mark.parametrize(
    "failure",
    [PermissionError("denied"), OSError(5, "I/O failure"), NotADirectoryError("bad path")],
)
def test_build_does_not_treat_system_read_errors_as_repairable(package, monkeypatch, failure):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = cache / "objects" / first["artifact_id"]
    inode = (obj / "lease.lock").stat().st_ino
    before = refs(cache)
    monkeypatch.setattr(prebuild, "_check_opened", lambda *args: (_ for _ in ()).throw(failure))
    monkeypatch.setattr(
        prebuild, "_make_pack", lambda *args: pytest.fail("system error triggered rebuild")
    )
    with pytest.raises(type(failure)):
        prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert (obj / "lease.lock").stat().st_ino == inode
    assert not (cache / ".quarantine").exists()


@pytest.mark.parametrize("leaf", ["manifest.json", "frames.bin"])
def test_build_does_not_replace_symlinked_artifact_data(package, leaf):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = cache / "objects" / first["artifact_id"]
    sentinel = cache / "external-data"
    sentinel.write_bytes(b"must remain untouched")
    (obj / leaf).unlink()
    (obj / leaf).symlink_to(sentinel)
    before = refs(cache)
    with pytest.raises(OSError):
        prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert sentinel.read_bytes() == b"must remain untouched"
    assert (obj / leaf).is_symlink()


def test_build_refuses_to_delete_unrecognized_artifact_entries(package):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    unknown = obj / "user-data"
    unknown.write_bytes(b"keep this")
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "UNSAFE_ARTIFACT"
    assert unknown.read_bytes() == b"keep this"
    assert not (cache / ".quarantine").exists()


def test_damaged_ref_to_other_active_artifact_does_not_replace_that_object(package):
    recipe, cache = package
    original_recipe = recipe.read_bytes()
    first = prebuild.build(recipe, cache)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    other = prebuild.build(recipe, cache)
    recipe.write_bytes(original_recipe)
    ref = cache / "refs" / f"{first['build_key']}.json"
    ref.write_text(json.dumps({"artifact_id": other["artifact_id"]}))
    other_lease = cache / "objects" / other["artifact_id"] / "lease.lock"
    inode = other_lease.stat().st_ino
    with other_lease.open("rb") as active:
        fcntl.flock(active, fcntl.LOCK_SH)
        repaired = prebuild.build(recipe, cache)
    assert repaired["artifact_id"] == first["artifact_id"]
    assert repaired["repaired"]
    assert other_lease.stat().st_ino == inode
    assert prebuild.check(cache, other["artifact_id"])["checked"]


@pytest.mark.parametrize("unknown_ref_state", [False, True])
def test_interrupt_after_ref_commit_never_restores_corrupt_object(
    package, monkeypatch, unknown_ref_state
):
    import inspect

    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    old_inode = (obj / "lease.lock").stat().st_ino
    original = prebuild._replace_ref

    def committed_then_failed(*args):
        original(*args)
        raise OSError("injected after ref commit")

    monkeypatch.setattr(prebuild, "_replace_ref", committed_then_failed)
    if unknown_ref_state:
        monkeypatch.setattr(prebuild, "_ref_selected", lambda *args: None)
    lines, beginning = inspect.getsourcelines(prebuild._publish)
    line = next(beginning + index for index, text in enumerate(lines) if "pending = error" in text)
    previous = sys.gettrace()
    triggered = False

    def interrupt(frame, event, _argument):
        nonlocal triggered
        if (
            frame.f_code is prebuild._publish.__code__
            and event == "line"
            and frame.f_lineno == line
        ):
            triggered = True
            sys.settrace(None)
            raise KeyboardInterrupt("injected before pending assignment")
        return interrupt

    try:
        sys.settrace(interrupt)
        with pytest.raises(prebuild.BuildError) as error:
            prebuild.build(recipe, cache)
    finally:
        sys.settrace(previous)
    assert triggered
    assert error.value.code == "REF_DURABILITY_UNCERTAIN"
    assert (obj / "lease.lock").stat().st_ino != old_inode
    assert prebuild.check(cache, first["artifact_id"])["checked"]


@pytest.mark.parametrize("step", ["isolate", "install"])
def test_post_rename_exception_uses_actual_namespace_for_rollback(package, monkeypatch, step):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    old_inode = (obj / "lease.lock").stat().st_ino
    before = refs(cache)
    original = os.rename
    triggered = False

    def renamed_then_failed(source, destination, **kwargs):
        nonlocal triggered
        result = original(source, destination, **kwargs)
        target = (
            source == first["artifact_id"]
            if step == "isolate"
            else destination == first["artifact_id"]
        )
        if target and not triggered:
            triggered = True
            raise OSError("injected after rename, before state assignment")
        return result

    monkeypatch.setattr(os, "rename", renamed_then_failed)
    with pytest.raises(OSError, match="injected"):
        prebuild.build(recipe, cache)
    assert triggered
    assert refs(cache) == before
    assert (obj / "lease.lock").stat().st_ino == old_inode
    assert list((cache / ".quarantine").iterdir()) == []


@pytest.mark.parametrize("step", ["isolate", "install", "before_ref"])
@pytest.mark.parametrize("interruption", [KeyboardInterrupt, SystemExit])
def test_asynchronous_interruption_preserves_actual_names_and_reports_inspection(
    package, monkeypatch, step, interruption
):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    obj = damage_pack(cache, first)
    old_inode = (obj / "lease.lock").stat().st_ino
    before = refs(cache)
    original = os.rename
    triggered = False

    def renamed_then_interrupted(source, destination, **kwargs):
        nonlocal triggered
        result = original(source, destination, **kwargs)
        target = (
            source == first["artifact_id"]
            if step == "isolate"
            else destination == first["artifact_id"]
        )
        if target and not triggered:
            triggered = True
            raise interruption(9)
        return result

    if step == "before_ref":
        monkeypatch.setattr(
            prebuild, "_replace_ref", lambda *args: (_ for _ in ()).throw(interruption(9))
        )
    else:
        monkeypatch.setattr(os, "rename", renamed_then_interrupted)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "OBJECT_PUBLICATION_INTERRUPTED_REF_UNCHANGED"
    assert error.value.exit_code == (130 if interruption is KeyboardInterrupt else 9)
    assert "availability requires inspection" in str(error.value)
    assert refs(cache) == before
    isolated = list((cache / ".quarantine").iterdir())
    assert len(isolated) == 1
    assert (isolated[0] / "lease.lock").stat().st_ino == old_inode
    if step == "isolate":
        assert not obj.exists()
    else:
        assert (obj / "lease.lock").stat().st_ino != old_inode
        assert prebuild.check(cache, first["artifact_id"])["checked"]


@pytest.mark.parametrize("siblings,children", list(product(range(4), repeat=2)))
def test_source_entry_limit_counts_siblings_before_descending(
    package, monkeypatch, siblings, children
):
    recipe, cache = package
    child = recipe.parent / "a"
    child.mkdir()
    for directory, count in [(recipe.parent, siblings), (child, children)]:
        for index in range(count):
            (directory / f"extra-{index}").touch()
    limit = 3 + siblings + min(children, 1)
    monkeypatch.setattr(prebuild, "MAX_ITEMS", limit)
    original = os.scandir
    observed = 0

    def counted(entries):
        nonlocal observed
        for entry in entries:
            observed += 1
            assert observed <= limit + 1, "scan exceeded global entries plus sentinel"
            yield entry

    @contextlib.contextmanager
    def scan(fd):
        with original(fd) as entries:
            yield counted(entries)

    monkeypatch.setattr(os, "scandir", scan)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "SOURCE_BUDGET"
    assert observed == limit + 1
    assert not cache.exists()


def test_publication_interruption_never_reports_success_exit():
    assert prebuild._interruption_exit(SystemExit(0)) == 1
    assert prebuild._interruption_exit(SystemExit(9)) == 9
    assert prebuild._interruption_exit(KeyboardInterrupt()) == 130


@pytest.mark.parametrize(
    "selection", [{}, {"artifact": "0" * 64, "build_key": "0" * 64}, {"build_key": "bad"}]
)
def test_check_rejects_invalid_selection_before_open(tmp_path, selection):
    with pytest.raises(prebuild.BuildError):
        prebuild.check(tmp_path / "absent", **selection)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize(
    "contents,code",
    [
        (None, "REF_MISSING"),
        (b"{}", "INVALID_FIELDS"),
        (b'{"artifact_id":"bad"}', "REF_ARTIFACT"),
        (b"not json", "INVALID_JSON"),
    ],
)
def test_check_build_ref_failure_is_read_only(package, contents, code):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    ref = cache / "refs" / f"{result['build_key']}.json"
    if contents is None:
        ref.unlink()
    else:
        ref.write_bytes(contents)
    before = cache_snapshot(cache)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.check(cache, build_key=result["build_key"])
    assert error.value.code == code
    assert before == cache_snapshot(cache)


def test_check_and_repair_reject_ref_encodings_unsupported_by_rust(package):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    key = result["build_key"]
    ref = cache / "refs" / f"{key}.json"
    original = ref.read_text()
    for encoding in ("utf-8-sig", "utf-16", "utf-16le", "utf-16be"):
        damaged = original.encode(encoding)
        ref.write_bytes(damaged)
        with pytest.raises(prebuild.BuildError) as error:
            prebuild.check(cache, build_key=key)
        assert error.value.code == "INVALID_JSON"
        assert ref.read_bytes() == damaged
        assert prebuild.build(recipe, cache)["repaired"]
        assert ref.read_bytes() == original.encode()


def test_check_build_ref_rejects_wrong_manifest_key(package):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    Image.new("RGBA", (16, 16), "blue").save(recipe.parent / "red.png")
    second = prebuild.build(recipe, cache)
    (cache / "refs" / f"{first['build_key']}.json").write_text(
        json.dumps({"artifact_id": second["artifact_id"]})
    )
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.check(cache, build_key=first["build_key"])
    assert error.value.code == "REF_BUILD_KEY"


def test_check_build_ref_pins_before_catalog_release(package, monkeypatch):
    recipe, cache = package
    first = prebuild.build(recipe, cache)
    Image.new("RGBA", (16, 16), "blue").save(recipe.parent / "red.png")
    second = prebuild.build(recipe, cache)
    original = prebuild._check_opened

    def replace_after_pin(*args):
        # This is reached only after check releases catalog while retaining lease.
        with (cache / "catalog.lock").open("rb") as catalog:
            fcntl.flock(catalog, fcntl.LOCK_EX | fcntl.LOCK_NB)
            ref = cache / "refs" / f"{first['build_key']}.json"
            temporary = ref.with_suffix(".replacement")
            temporary.write_text(json.dumps({"artifact_id": second["artifact_id"]}))
            os.replace(temporary, ref)
        with (cache / "objects" / first["artifact_id"] / "lease.lock").open("rb") as lease:
            with pytest.raises(BlockingIOError):
                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return original(*args)

    monkeypatch.setattr(prebuild, "_check_opened", replace_after_pin)
    assert (
        prebuild.check(cache, build_key=first["build_key"])["artifact_id"] == first["artifact_id"]
    )
    monkeypatch.setattr(prebuild, "_check_opened", original)
    with pytest.raises(prebuild.BuildError, match="different build input"):
        prebuild.check(cache, build_key=first["build_key"])


def test_check_build_key_cli(package, capsys):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    assert prebuild.main(["check", "--cache", str(cache), "--build-key", result["build_key"]]) == 0
    assert json.loads(capsys.readouterr().out)["artifact_id"] == result["artifact_id"]
    for flags in [[], ["--artifact", result["artifact_id"], "--build-key", result["build_key"]]]:
        with pytest.raises(SystemExit) as error:
            prebuild.main(["check", "--cache", str(cache), *flags])
        assert error.value.code == 2


@pytest.mark.parametrize("missing", ["catalog.lock", "lease.lock"])
def test_check_build_key_does_not_create_missing_locks(package, missing):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    path = (
        cache / "catalog.lock"
        if missing == "catalog.lock"
        else cache / "objects" / result["artifact_id"] / "lease.lock"
    )
    path.unlink()
    with pytest.raises((prebuild.BuildError, OSError)):
        prebuild.check(cache, build_key=result["build_key"])
    assert not path.exists()


@pytest.mark.parametrize("component", ["ref", "refs"])
def test_check_build_key_ref_path_rejects_symlinks(package, component):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    path = cache / "refs"
    if component == "ref":
        path /= f"{result['build_key']}.json"
    moved = path.with_name(path.name + "-real")
    path.rename(moved)
    path.symlink_to(moved, target_is_directory=component == "refs")
    with pytest.raises((prebuild.BuildError, OSError)):
        prebuild.check(cache, build_key=result["build_key"])
    with (cache / "catalog.lock").open("rb") as catalog:
        fcntl.flock(catalog, fcntl.LOCK_EX | fcntl.LOCK_NB)


def test_check_build_key_verification_failure_releases_both_locks(package):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    obj = cache / "objects" / result["artifact_id"]
    (obj / "frames.bin").write_bytes(b"damaged")
    with pytest.raises(prebuild.BuildError):
        prebuild.check(cache, build_key=result["build_key"])
    for path in [cache / "catalog.lock", obj / "lease.lock"]:
        with path.open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)


@pytest.mark.parametrize("prefix_length", [0, 1, 16, 64])
def test_interrupted_reference_writes_are_invisible_and_retryable(
    package, monkeypatch, prefix_length
):
    recipe, cache = package
    original = prebuild.build(recipe, cache)
    before = refs(cache)
    edit_recipe(recipe, lambda value: value["clips"][0]["durations_us"].__setitem__(0, 20000))
    write_all = prebuild._write_all

    def interrupt(fd, data):
        if data.startswith(b'{"artifact_id":'):
            write_all(fd, data[:prefix_length])
            raise OSError("injected reference write failure")
        write_all(fd, data)

    with monkeypatch.context() as patch:
        patch.setattr(prebuild, "_write_all", interrupt)
        with pytest.raises(OSError, match="injected reference write failure"):
            prebuild.build(recipe, cache)
    assert refs(cache) == before
    assert prebuild.check(cache, build_key=original["build_key"])["checked"]
    retry = prebuild.build(recipe, cache)
    assert retry["build_key"] != original["build_key"]
    assert prebuild.check(cache, build_key=retry["build_key"])["checked"]
