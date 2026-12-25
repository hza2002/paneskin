"""Explicit Python build -> Rust index/PNG-byte verification in a private cache."""

import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def run(command, *, success=True):
    result = subprocess.run(command, capture_output=True, text=True, timeout=30)
    if success:
        if result.returncode:
            raise AssertionError(f"command failed: {command}\n{result.stderr}")
        return json.loads(result.stdout)
    # A panic, traceback or signal is a test failure, even for invalid input.
    if result.returncode != 1 or not result.stderr.startswith(
        ("[PaneSkin prebuild] ", "Error: ")
    ):
        raise AssertionError(
            f"expected a validation error: {command}\n"
            f"exit {result.returncode}\n{result.stderr}"
        )
    return result


def check_cache_json(cache, builder, inspector):
    """Both readers must enforce JSON wire types even with correct hashes."""
    original = (ROOT / "tests/fixtures/assets/valid.json").read_bytes()
    key = json.loads(original)["build_key"]
    args = ["--cache", str(cache), "--build-key", key]
    ref = cache / "refs" / f"{key}.json"
    ref.parent.mkdir(parents=True)
    (cache / "catalog.lock").touch()

    def check(raw, *, success=False):
        digest = hashlib.sha256(raw).hexdigest()
        obj = cache / "objects" / digest
        obj.mkdir(parents=True)
        (obj / "lease.lock").touch()
        (obj / "manifest.json").write_bytes(raw)
        shutil.copyfile(ROOT / "tests/fixtures/cache/frames.bin", obj / "frames.bin")
        ref.write_text(json.dumps({"artifact_id": digest}))
        run(builder + ["check", *args], success=success)
        run([str(inspector), *args], success=success)

    check(original, success=True)
    reference = ref.read_text()
    for encoded in [
        reference.encode("utf-8-sig"),
        reference.encode("utf-16"),
        json.dumps([json.loads(reference)["artifact_id"]]).encode(),
    ]:
        ref.write_bytes(encoded)
        run(builder + ["check", *args], success=False)
        run([str(inspector), *args], success=False)
    check(original.decode().encode("utf-8-sig"))
    check(original.replace(b'"offset": 0', b'"offset": -0'))
    # Serde also supports positional structs and externally tagged enums.
    # Neither encoding belongs to the generated asset schema.
    for path in [
        ("version",),
        ("builder",),
        ("pack",),
        ("blobs", 0),
        ("clips", 0, "native_fps"),
        ("format",),
        ("png_profile",),
    ]:
        manifest = json.loads(original)
        parent = manifest
        for part in path[:-1]:
            parent = parent[part]
        value = parent[path[-1]]
        parent[path[-1]] = (
            list(value.values()) if isinstance(value, dict) else {value: None}
        )
        check(json.dumps(manifest).encode())

    # Full verification follows physical offsets, including blobs absent from
    # the timeline. Each mutation gets a matching manifest identity.
    manifest = json.loads(original)
    manifest["blobs"].reverse()
    manifest["clips"][0]["variants"][0]["frame_blob_indices"] = [0, 0]
    check(json.dumps(manifest).encode(), success=True)
    unused = manifest["blobs"][1]
    for record, field, wrong in (
        (manifest["pack"], "sha256", "0" * 64),
        (unused, "sha256", "0" * 64),
        (unused, "width", unused["width"] + 1),
    ):
        previous = record[field]
        record[field] = wrong
        check(json.dumps(manifest).encode())
        record[field] = previous


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inspector", type=Path, required=True)
    parser.add_argument("--collector", type=Path, required=True)
    args = parser.parse_args()
    inspector = args.inspector.resolve(strict=True)
    collector = args.collector.resolve(strict=True)
    builder = [sys.executable, str(ROOT / "tools/prebuild/paneskin_prebuild.py")]
    with tempfile.TemporaryDirectory(
        prefix="paneskin-prebuild-roundtrip-"
    ) as directory:
        root = Path(directory).resolve()
        check_cache_json(root / "json", builder, inspector)
        source, cache = root / "source", root / "cache"
        source.mkdir()
        for name, color in [("red", (240, 64, 64, 255)), ("green", (64, 220, 96, 255))]:
            shutil.copyfile(
                ROOT / f"tests/fixtures/graphics/{name}.png", source / f"{name}.png"
            )
            Image.new("RGBA", (32, 32), color).save(source / f"{name}-large.png")
        recipe = {
            "clips": [
                {
                    "id": "intro",
                    "native_fps": {"num": 60, "den": 1},
                    "durations_us": [16667, 16667],
                    "variants": [
                        {"id": "small", "frames": ["red.png", "green.png"]},
                        {"id": "large", "frames": ["red-large.png", "green-large.png"]},
                    ],
                },
                {
                    "id": "idle",
                    "native_fps": {"num": 30, "den": 1},
                    "durations_us": [2000000],
                    "variants": [
                        {"id": "small", "frames": ["red.png"]},
                        {"id": "large", "frames": ["red-large.png"]},
                    ],
                },
            ]
        }
        recipe_path = source / "recipe.json"
        recipe_path.write_text(json.dumps(recipe))
        build_command = builder + [
            "build",
            "--source",
            str(recipe_path),
            "--cache",
            str(cache),
        ]
        first = run(build_command)
        artifact = first["artifact_id"]
        checked = run(
            builder + ["check", "--cache", str(cache), "--artifact", artifact]
        )
        assert checked["checked"] is True
        checked_by_ref = run(
            builder
            + ["check", "--cache", str(cache), "--build-key", first["build_key"]]
        )
        assert checked_by_ref == checked
        rust = run([str(inspector), "--cache", str(cache), "--artifact", artifact])
        assert (
            rust["artifact_id"] == artifact
            and rust["blobs"] == 4
            and rust["clips"] == 2
        )
        assert rust["pixel_decode"] is False
        by_ref = run(
            [str(inspector), "--cache", str(cache), "--build-key", first["build_key"]]
        )
        assert by_ref == rust
        run(
            [str(inspector), "--cache", str(cache), "--build-key", "f" * 64],
            success=False,
        )
        run(
            [
                str(inspector),
                "--cache",
                str(cache),
                "--artifact",
                artifact,
                "--build-key",
                first["build_key"],
            ],
            success=False,
        )
        repeated = run(build_command)
        assert repeated["reused"] is True and repeated["artifact_id"] == artifact
        old_object = cache / "objects" / artifact
        with (old_object / "lease.lock").open("rb") as lease:
            fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
            recipe["clips"][0]["durations_us"] = [20000, 20000]
            recipe_path.write_text(json.dumps(recipe))
            newer = run(build_command)
            assert newer["artifact_id"] != artifact
            assert (
                run([str(inspector), "--cache", str(cache), "--artifact", artifact])[
                    "artifact_id"
                ]
                == artifact
            )
        current = cache / "objects" / newer["artifact_id"]
        reference = cache / "refs" / f"{newer['build_key']}.json"
        before_ref = reference.read_bytes()
        # A valid artifact from another build must not satisfy this reference.
        with (cache / "catalog.lock").open("rb") as catalog:
            fcntl.flock(catalog, fcntl.LOCK_EX)
            reference.write_text(json.dumps({"artifact_id": artifact}))
        run(
            [str(inspector), "--cache", str(cache), "--build-key", newer["build_key"]],
            success=False,
        )
        with (cache / "catalog.lock").open("rb") as catalog:
            fcntl.flock(catalog, fcntl.LOCK_EX)
            reference.write_bytes(before_ref)
        assert (
            run(
                [
                    str(inspector),
                    "--cache",
                    str(cache),
                    "--build-key",
                    newer["build_key"],
                ]
            )["artifact_id"]
            == newer["artifact_id"]
        )
        lease_inode = (current / "lease.lock").stat().st_ino
        with (current / "frames.bin").open("r+b") as pack:
            pack.write(b"!")
        run(
            [str(inspector), "--cache", str(cache), "--artifact", newer["artifact_id"]],
            success=False,
        )
        run(
            builder
            + ["check", "--cache", str(cache), "--artifact", newer["artifact_id"]],
            success=False,
        )
        run(
            [str(inspector), "--cache", str(cache), "--build-key", newer["build_key"]],
            success=False,
        )
        with (current / "lease.lock").open("rb") as lease:
            fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
            run(build_command, success=False)
            assert reference.read_bytes() == before_ref
            assert (current / "lease.lock").stat().st_ino == lease_inode
        repaired = run(build_command)
        assert repaired["artifact_id"] == newer["artifact_id"]
        assert run(
            builder
            + ["check", "--cache", str(cache), "--artifact", repaired["artifact_id"]]
        )["checked"]
        assert (
            run(
                [
                    str(inspector),
                    "--cache",
                    str(cache),
                    "--build-key",
                    newer["build_key"],
                ]
            )["artifact_id"]
            == repaired["artifact_id"]
        )
        collect = [str(collector), "--cache", str(cache)]
        assert run(collect)["retained_referenced"] == 2
        with (cache / "catalog.lock").open("rb") as catalog:
            fcntl.flock(catalog, fcntl.LOCK_EX)
            (cache / "refs" / f"{first['build_key']}.json").unlink()
        with (old_object / "lease.lock").open("rb") as lease:
            fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
            collected = run(collect)
            assert (
                collected["retained_leased"] == 1 and collected["deleted_objects"] == 0
            )
        collected = run(collect)
        assert (
            collected["deleted_objects"] == 1 and collected["retained_referenced"] == 1
        )
        assert collected["durability_confirmed"] and collected["first_failure"] is None
        assert not old_object.exists()
        assert run(collect)["deleted_objects"] == 0
        assert (
            run(
                [
                    str(inspector),
                    "--cache",
                    str(cache),
                    "--build-key",
                    newer["build_key"],
                ]
            )["artifact_id"]
            == repaired["artifact_id"]
        )
    print(
        "PASS: two variants, deduplication, Rust/Python checks, pinned references, repair under leases and orphan collection"
    )


if __name__ == "__main__":
    main()
