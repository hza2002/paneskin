#!/usr/bin/env python3
"""Run private runtime properties without exposing test APIs or editing the checkout."""

from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
MODULES = {
    "errors": "session",
    "rendition": "session/owned/tmux_output",
    "monitor": "monitor",
    "trust": "session/owned_trust",
    "observation": "observation",
    "history": "session/owned",
    "writer": "session/output",
    "retry": "session/owned/tmux",
    "overlay": "session/owned/tmux/overlay",
}


def main():
    with tempfile.TemporaryDirectory(prefix="paneskin-properties-") as directory:
        scratch = Path(directory)
        runtime = Path("crates/paneskin-runtime")
        (scratch / "crates").mkdir()
        for path in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]:
            shutil.copy(ROOT / path, scratch / path)
        for path in ["crates/paneskin", "docs", "tests"]:
            (scratch / path).symlink_to(ROOT / path, target_is_directory=True)
        shutil.copytree(ROOT / runtime, scratch / runtime)
        for name, module in MODULES.items():
            source = scratch / runtime / "src" / f"{module}.rs"
            test = ROOT / "tests/runtime_properties" / f"{name}.rs"
            with source.open("a") as out:
                out.write("\n#[cfg(test)]\nmod properties {\n")
                out.write(test.read_text())
                out.write("\n}\n")
        subprocess.run(
            [
                "cargo",
                "test",
                "--locked",
                "--all-features",
                "-p",
                "paneskin-runtime",
                "--lib",
                "properties::",
            ],
            cwd=scratch,
            check=True,
        )


if __name__ == "__main__":
    main()
