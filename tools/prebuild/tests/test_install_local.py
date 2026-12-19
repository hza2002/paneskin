"""The local installer must refresh the exact files its links point at."""

from pathlib import Path
import shutil
import subprocess


def test_upgrade_ignores_unrelated_build_directories(tmp_path):
    root = tmp_path / "source tree"
    installer = root / "scripts/install-local.sh"
    installer.parent.mkdir(parents=True)
    shutil.copyfile(Path(__file__).resolve().parents[3] / "scripts/install-local.sh", installer)
    tools = tmp_path / "tools"
    tools.mkdir()
    home = tmp_path / "home"
    other = tmp_path / "unrelated"
    env = {
        "HOME": str(home),
        "PATH": f"{tools}:/usr/bin:/bin",
        "CARGO_TARGET_DIR": str(other / "target"),
        "UV_PROJECT_ENVIRONMENT": str(other / "venv"),
    }
    for tool, destination in [
        ("uv", "$UV_PROJECT_ENVIRONMENT/bin/paneskin-prebuild"),
        ("cargo", "$CARGO_TARGET_DIR/release/paneskin"),
    ]:
        stub = tools / tool
        stub.write_text(
            f'#!/bin/sh\nset -eu\nout="{destination}"\n'
            'mkdir -p "$(dirname "$out")"\n'
            'printf \'#!/bin/sh\\necho %s\\n\' "$REVISION" > "$out"\n'
            'chmod +x "$out"\n'
        )
        stub.chmod(0o700)

    for revision in ["old", "new", "old"]:
        subprocess.run(["sh", installer], env={**env, "REVISION": revision}, check=True)
        for command in ["paneskin", "paneskin-prebuild"]:
            link = home / ".local/bin" / command
            assert link.is_symlink() and link.resolve().is_relative_to(root.resolve())
            assert subprocess.check_output([link], env=env, text=True).strip() == revision
        assert not other.exists()
