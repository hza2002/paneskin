"""Explicit Python build -> Rust index/PNG-byte verification in a private cache."""

import argparse
import fcntl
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
    if result.returncode == 0:
        raise AssertionError(f"corrupt artifact was accepted: {command}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inspector", type=Path, required=True)
    args = parser.parse_args()
    inspector = args.inspector.resolve(strict=True)
    builder = [sys.executable, str(ROOT / "tools/prebuild/paneskin_prebuild.py")]
    with tempfile.TemporaryDirectory(
        prefix="paneskin-prebuild-roundtrip-"
    ) as directory:
        root = Path(directory).resolve()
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
        run(build_command, success=False)
        assert reference.read_bytes() == before_ref
        assert (current / "lease.lock").stat().st_ino == lease_inode
    print(
        "PASS: two variants, deduplication, Rust/Python checks, pinned build references, reuse, old lease and corrupt-object preservation"
    )


if __name__ == "__main__":
    main()
