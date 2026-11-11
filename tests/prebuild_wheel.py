"""Build/install the wheel in a private environment and use it outside the checkout."""

import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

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
        command(
            [
                "uv",
                "build",
                "--project",
                str(PROJECT),
                "--wheel",
                "--out-dir",
                str(root / "dist"),
            ]
        )
        wheels = list((root / "dist").glob("*.whl"))
        assert len(wheels) == 1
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
    print(
        "PASS: isolated installed wheel contains the generated schema and builds/checks outside the checkout"
    )


if __name__ == "__main__":
    main()
