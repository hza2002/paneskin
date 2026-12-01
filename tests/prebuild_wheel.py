"""Build a wheel from an sdist, then install and exercise it outside the checkout."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
PROJECT = ROOT / "tools/prebuild"


def command(args, *, cwd=None, env=None, json_output=False, timeout=180):
    result = subprocess.run(
        args, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout
    )
    if result.returncode:
        raise AssertionError(f"command failed: {args}\n{result.stderr}")
    return json.loads(result.stdout) if json_output else result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--paneskin", type=Path, default=ROOT / "target/debug/paneskin")
    binary = parser.parse_args().paneskin.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="paneskin-wheel-") as directory:
        root = Path(directory).resolve()
        requirements = root / "requirements.txt"
        command(
            [
                "uv",
                "export",
                "--project",
                str(PROJECT),
                "--locked",
                "--no-dev",
                "--no-emit-project",
                "--format",
                "requirements-txt",
                "--output-file",
                str(requirements),
            ]
        )
        dist = root / "dist"
        command(
            [
                "uv",
                "build",
                "--project",
                str(PROJECT),
                "--sdist",
                "--out-dir",
                str(dist),
            ]
        )
        sdists = list(dist.glob("*.tar.gz"))
        assert len(sdists) == 1
        command(
            ["uv", "build", "--wheel", str(sdists[0]), "--out-dir", str(dist)], cwd=root
        )
        wheels = list((root / "dist").glob("*.whl"))
        assert len(wheels) == 1
        package = Path("paneskin_prebuild_data/huawei")
        bundled = {
            "__init__.py",
            "build.py",
            "render.py",
            "SOURCE-LICENSE",
            "source/badge-master.png",
            "source/logo-master.png",
            "source/wordmark-master.png",
            "source/motion.json",
            "source/presentation.json",
            "source/provenance.json",
        }
        with ZipFile(wheels[0]) as archive:
            for item in bundled:
                entry_path = package / item
                assert (
                    archive.read(entry_path.as_posix())
                    == (PROJECT / entry_path).read_bytes()
                )
            # A registered video theme must build from an installed wheel on a
            # machine that has never had the ignored authoring directory.
            inputs = "paneskin_prebuild_data/deepseek-inputs.txt"
            listing = (PROJECT / inputs).read_bytes()
            assert archive.read(inputs) == listing
            for item in listing.decode("utf-8").splitlines():
                with (
                    archive.open(item) as packaged,
                    (PROJECT / item).open("rb") as source,
                ):
                    assert (
                        hashlib.file_digest(packaged, "sha256").digest()
                        == hashlib.file_digest(source, "sha256").digest()
                    ), item
        environment = root / "environment"
        command(["uv", "venv", "--python", sys.executable, str(environment)])
        python = environment / "bin/python"
        command(
            [
                "uv",
                "pip",
                "install",
                "--python",
                str(python),
                "--require-hashes",
                "-r",
                str(requirements),
            ]
        )
        command(
            [
                "uv",
                "pip",
                "install",
                "--python",
                str(python),
                "--no-deps",
                str(wheels[0]),
            ]
        )
        schema_hash = hashlib.sha256(
            (PROJECT / "paneskin_prebuild_data/asset-manifest-v0.1.json").read_bytes()
        ).hexdigest()
        installed_hash = command(
            [
                str(python),
                "-I",
                "-c",
                "import hashlib,paneskin_prebuild as p; print(hashlib.sha256(p.schema_bytes()).hexdigest())",
            ],
            cwd=root,
        ).strip()
        assert installed_hash == schema_hash
        source = root / "source"
        source.mkdir()
        shutil.copyfile(ROOT / "tests/fixtures/graphics/red.png", source / "red.png")
        recipe = {
            "clips": [
                {
                    "id": "static",
                    "native_fps": {"num": 1, "den": 1},
                    "durations_us": [1000000],
                    "variants": [{"id": "source", "frames": ["red.png"]}],
                }
            ]
        }
        (source / "recipe.json").write_text(json.dumps(recipe))
        entry = [str(python), "-I", "-m", "paneskin_prebuild"]
        built = command(
            entry
            + [
                "build",
                "--source",
                str(source / "recipe.json"),
                "--cache",
                str(root / "cache"),
            ],
            cwd=root,
            json_output=True,
        )
        checked = command(
            entry
            + [
                "check",
                "--cache",
                str(root / "cache"),
                "--artifact",
                built["artifact_id"],
            ],
            cwd=root,
            json_output=True,
        )
        assert checked["checked"] is True
        checked_by_ref = command(
            entry
            + [
                "check",
                "--cache",
                str(root / "cache"),
                "--build-key",
                built["build_key"],
            ],
            cwd=root,
            json_output=True,
        )
        assert checked_by_ref == checked
        installed_stamp = command(
            [
                str(python),
                "-I",
                "-c",
                "import paneskin_builtin as b; print(b.source_stamp('huawei'))",
            ],
            cwd=root,
        ).strip()
        # Only child processes receive the temporary home; never use user logs.
        child_env = {
            **os.environ,
            "HOME": str(root / "home"),
            "XDG_DATA_HOME": str(root / "data"),
            "PATH": str(environment / "bin") + os.pathsep + os.defpath,
        }
        cache = root / "huawei-cache"
        invocation = [str(binary), "build", "huawei", "--cache", str(cache), "--json"]
        started = time.monotonic()
        cold = command(
            invocation, cwd=root, env=child_env, json_output=True, timeout=900
        )
        cold_seconds = time.monotonic() - started
        assert cold["ok"] is True and cold["reused"] is False
        assert cold["source_stamp"] == installed_stamp
        profiles = {"dark_full", "dark_mark", "light_full", "light_mark"}
        assert set(cold["profiles"]) == profiles
        selection = json.loads((cache / "themes/huawei.json").read_bytes())
        badge_hashes = {}
        for name, profile in cold["profiles"].items():
            assert selection["profiles"][name] == profile["build_key"]
            checked = command(
                entry
                + ["check", "--cache", str(cache), "--build-key", profile["build_key"]],
                cwd=root,
                json_output=True,
            )
            assert checked["checked"] is True and checked["blobs"] > 100
            assert checked["artifact_id"] == profile["artifact_id"]
            artifact = cache / "objects" / checked["artifact_id"]
            manifest = json.loads((artifact / "manifest.json").read_bytes())
            clips = {clip["id"]: clip for clip in manifest["clips"]}
            for clip_id, dimensions in (
                ("badge", {"small": (16, 16), "large": (72, 48)}),
                ("badge-tmux", {"small": (28, 28), "large": (144, 96)}),
            ):
                badge = clips[clip_id]
                assert badge["durations_us"] == [1_000_000]
                assert badge["native_fps"] == {"num": 1, "den": 1}
                assert {v["id"] for v in badge["variants"]} == dimensions.keys()
                hashes = {}
                for variant in badge["variants"]:
                    assert (variant["width"], variant["height"]) == dimensions[
                        variant["id"]
                    ]
                    (index,) = variant["frame_blob_indices"]
                    hashes[variant["id"]] = manifest["blobs"][index]["sha256"]
                # Direct assets include the palette backdrop. The pane renderer
                # supplies the backdrop separately and shares its badge artwork.
                palette = name.split("_", 1)[0] if clip_id == "badge" else "all"
                assert badge_hashes.setdefault((clip_id, palette), hashes) == hashes
        assert badge_hashes["badge", "dark"] != badge_hashes["badge", "light"]

        before = {
            str(p.relative_to(cache)): (p.stat().st_size, p.stat().st_mtime_ns)
            for p in cache.rglob("*")
        }
        doctor = command(
            [str(binary), "doctor", "huawei", "--cache", str(cache), "--json"],
            cwd=root,
            env={**child_env, "PATH": ""},
            json_output=True,
        )
        assert doctor["ok"] is True and doctor["profiles"] == cold["profiles"]
        assert doctor["build_tool"] == "not_found"
        assert doctor["pixel_decode"] is False and doctor["terminal"] == "not_checked"
        after = {
            str(p.relative_to(cache)): (p.stat().st_size, p.stat().st_mtime_ns)
            for p in cache.rglob("*")
        }
        assert before == after, "doctor modified cache entries"

        started = time.monotonic()
        warm = command(invocation, cwd=root, env=child_env, json_output=True)
        warm_seconds = time.monotonic() - started
        assert warm["ok"] is True and warm["reused"] is True
        assert warm["profiles"] == cold["profiles"]
        # Real installed assets plus a generation trap, rather than timing alone,
        # prove that a warm build never calls the renderer.
        trapped = command(
            [
                str(python),
                "-I",
                "-c",
                "import json,sys; import paneskin_builtin as b; "
                "b.BUILTINS['huawei'].generate=lambda *a,**k: sys.exit('unexpected frame generation'); "
                "print(json.dumps(b.build_builtin('huawei', sys.argv[1], expected_stamp=sys.argv[2])))",
                str(cache),
                installed_stamp,
            ],
            cwd=root,
            json_output=True,
        )
        assert trapped["reused"] is True
        assert trapped["profiles"] == selection["profiles"]
        print(
            json.dumps(
                {
                    "cold_seconds": round(cold_seconds, 3),
                    "warm_seconds": round(warm_seconds, 3),
                    "profiles": cold["profiles"],
                },
                sort_keys=True,
            )
        )

    print(
        "PASS: installed wheel builds four Huawei profiles through Rust; doctor needs no Python; warm build skips rendering"
    )


if __name__ == "__main__":
    main()
