"""Build a wheel from an sdist, then install and exercise it outside the checkout."""

import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
PROJECT = ROOT / "tools/prebuild"


def command(args, *, cwd=None, json_output=False):
    result = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=120)
    if result.returncode:
        raise AssertionError(f"command failed: {args}\n{result.stderr}")
    return json.loads(result.stdout) if json_output else result.stdout


def main():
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
        huawei_source = root / "huawei-source"
        generated = command(
            [
                str(python),
                "-I",
                "-m",
                "paneskin_prebuild_data.huawei.build",
                "--output",
                str(huawei_source),
            ],
            cwd=root,
            json_output=True,
        )
        recipe = Path(generated["recipe"])
        assert recipe == huawei_source / "recipe.json"
        clips = json.loads(recipe.read_text())["clips"]
        assert [clip["id"] for clip in clips] == ["intro", "idle", "static"]
        assert {variant["id"] for variant in clips[0]["variants"]} == {"small", "large"}
        cache = root / "huawei-cache"
        installed_entry = [str(environment / "bin/paneskin-prebuild")]
        huawei = command(
            installed_entry + ["build", "--source", str(recipe), "--cache", str(cache)],
            cwd=root,
            json_output=True,
        )
        verified = command(
            installed_entry
            + ["check", "--cache", str(cache), "--build-key", huawei["build_key"]],
            cwd=root,
            json_output=True,
        )
        assert verified["checked"] is True
        assert verified["artifact_id"] == huawei["artifact_id"]
        assert verified["blobs"] > 100
    print(
        "PASS: isolated wheel contains the generated schema and builds both PNG and bundled Huawei caches"
    )


if __name__ == "__main__":
    main()
