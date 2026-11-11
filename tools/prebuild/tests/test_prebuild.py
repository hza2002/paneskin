from __future__ import annotations

import copy
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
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
    before = {
        str(p.relative_to(cache)): (p.stat().st_ino, p.read_bytes())
        for p in cache.rglob("*")
        if p.is_file()
    }
    assert prebuild.check(cache, result["artifact_id"])["checked"]
    after = {
        str(p.relative_to(cache)): (p.stat().st_ino, p.read_bytes())
        for p in cache.rglob("*")
        if p.is_file()
    }
    assert after == before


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


def test_invalid_variant_counts_and_numeric_types_fail_before_publication(package):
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


@pytest.mark.parametrize("phase", ["refs", "root"])
def test_postcommit_fsync_failure_reports_uncertain_identity(package, monkeypatch, phase):
    recipe, cache = package
    original_replace = prebuild._replace_ref
    original_fsync = os.fsync
    in_phase = False

    def replaced(*args):
        nonlocal in_phase
        if phase == "refs":
            in_phase = True
        result = original_replace(*args)
        in_phase = True
        return result

    def failed(fd):
        if in_phase:
            raise OSError("injected after replacement")
        return original_fsync(fd)

    monkeypatch.setattr(prebuild, "_replace_ref", replaced)
    monkeypatch.setattr(os, "fsync", failed)
    with pytest.raises(prebuild.BuildError) as error:
        prebuild.build(recipe, cache)
    assert error.value.code == "REF_DURABILITY_UNCERTAIN"
    artifact = error.value.artifact_id
    assert artifact is not None
    assert artifact in str(error.value)
    assert prebuild.check(cache, artifact)["checked"]
    assert any(json.loads(raw)["artifact_id"] == artifact for raw in refs(cache).values())


def test_corrupt_existing_artifact_is_not_replaced(package):
    recipe, cache = package
    result = prebuild.build(recipe, cache)
    obj = cache / "objects" / result["artifact_id"]
    lease_inode = (obj / "lease.lock").stat().st_ino
    pack = obj / "frames.bin"
    damaged = bytearray(pack.read_bytes())
    damaged[-1] ^= 1
    pack.write_bytes(damaged)
    before = refs(cache)
    with pytest.raises(prebuild.BuildError):
        prebuild.build(recipe, cache)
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


def test_concurrent_same_key_builds_encode_once_and_publish_complete_objects(package):
    recipe, cache = package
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
