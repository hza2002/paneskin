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
        "CARGO_BUILD_TARGET": "other-platform",
        "UV_PROJECT_ENVIRONMENT": str(other / "venv"),
    }
    rustc = tools / "rustc"
    rustc.write_text('#!/bin/sh\n[ "$*" = "--print host-tuple" ] && echo local-platform\n')
    rustc.chmod(0o700)
    # Exercise an upgrade where the link still points to an older default build.
    current = root / "target/release/paneskin"
    current.parent.mkdir(parents=True)
    current.write_text("#!/bin/sh\necho stale\n")
    current.chmod(0o700)
    for tool, setup in [
        ("uv", 'out="$UV_PROJECT_ENVIRONMENT/bin/paneskin-prebuild"'),
        (
            "cargo",
            """\
target=$CARGO_BUILD_TARGET
while [ "$#" -gt 0 ]; do
    if [ "$1" = --target ]; then shift; target=$1; fi
    shift
done
out="$CARGO_TARGET_DIR/$target/release/paneskin"
""",
        ),
    ]:
        stub = tools / tool
        stub.write_text(
            f"#!/bin/sh\nset -eu\n{setup}\n"
            'mkdir -p "$(dirname "$out")"\n'
            'printf \'#!/bin/sh\\necho %s\\n[ "%s" != broken ]\\n\' "$REVISION" "$REVISION" > "$out"\n'
            'chmod +x "$out"\n'
        )
        stub.chmod(0o700)

    for revision in ["old", "new", "old"]:
        subprocess.run(["sh", installer], env={**env, "REVISION": revision}, check=True)
        assert (root / "target/local-platform/release/paneskin").is_file()
        assert not (root / "target/other-platform").exists()
        for command in ["paneskin", "paneskin-prebuild"]:
            link = home / ".local/bin" / command
            assert link.is_symlink() and link.resolve().is_relative_to(root.resolve())
            assert subprocess.check_output([link], env=env, text=True).strip() == revision
        assert not other.exists()
        assert (home / ".local/bin/paneskin").resolve() == current.resolve()

    failed = subprocess.run(["sh", installer], env={**env, "REVISION": "broken"})
    assert failed.returncode != 0
    assert (
        subprocess.check_output([home / ".local/bin/paneskin"], env=env, text=True).strip() == "old"
    )
    assert not list(current.parent.glob(".paneskin.*"))
