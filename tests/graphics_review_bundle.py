#!/usr/bin/env python3
"""Prepare reproducible graphics probes, then run only in an explicitly owned TTY.

This developer tool never launches a GUI or uses an existing tmux server. Protocol
results do not establish rendered pixels, visual pacing, FPS or memory recovery.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import termios


ROOT = Path(__file__).resolve().parents[1]
TOOL = Path(__file__).resolve()
GHOSTTY = Path("/Applications/Ghostty.app")
FIXTURES = ("direct.json", "tmux.json")
RESULTS = ("direct-result.json", "tmux-result.json")
MAX_JSON = 256 * 1024
INTEGRATION_PROBE = "tests/graphics_integration_probe.py"
INTEGRATION_INPUTS = (
    INTEGRATION_PROBE,
    "tests/graphics_terminal_probe.py",
    "tests/fixtures/graphics/red.png",
)


class ReviewError(Exception):
    pass


def read_bounded(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise ReviewError(f"{path.name} must be a regular file")
        raw = source.read(MAX_JSON + 1)
    if len(raw) > MAX_JSON:
        raise ReviewError(f"{path.name} exceeds the bundle input limit")
    return raw


def digest(path):
    return hashlib.sha256(read_bounded(path)).hexdigest()


def read_json(path):
    return json.loads(read_bounded(path))


def write_json(path, value):
    with path.open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")


def command_info(argv, *, cwd=None):
    try:
        result = subprocess.run(
            argv, cwd=cwd, capture_output=True, text=True, timeout=3, check=False
        )
        return {
            "argv": [str(arg) for arg in argv],
            "returncode": result.returncode,
            "output": (result.stdout + result.stderr).strip()[:2048],
        }
    except (OSError, subprocess.SubprocessError) as error:
        return {"argv": [str(arg) for arg in argv], "error": str(error)[:512]}


def environment_info():
    return {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "python": platform.python_version(),
    }


def launch_command(bundle, *, tool=TOOL, python=sys.executable, ghostty=GHOSTTY):
    # A fresh Ghostty and a Homebrew tmux can use different terminfo
    # search paths. Scope the bundled entry to this private probe only.
    info = Path(ghostty) / "Contents/Resources/terminfo"
    terminfo = [f"TERMINFO={info}"] if (info / "78/xterm-ghostty").is_file() else []
    return shlex.join(
        [
            "open",
            "-na",
            str(ghostty),
            "--args",
            "--config-default-files=false",
            "--window-save-state=never",
            "--shell-integration=none",
            "--wait-after-command=true",
            "-e",
            "/usr/bin/env",
            "-u",
            "TMUX",
            "-u",
            "TMUX_PANE",
            "-u",
            "STY",
            *terminfo,
            str(python),
            str(tool),
            "run",
            "--bundle",
            str(bundle),
            "--owned-terminal",
        ]
    )


def prepare_bundle(passthrough, *, integration=False):
    tmux = shutil.which("tmux")
    if tmux is None:
        raise ReviewError(
            "tmux is unavailable; install it before preparing this review"
        )
    bundle = Path(tempfile.mkdtemp(prefix="ps-review-", dir="/tmp")).resolve()
    try:
        if not integration:
            for name in FIXTURES:
                argv = [
                    "cargo",
                    "run",
                    "-p",
                    "paneskin-runtime",
                    "--example",
                    "graphics_fixture",
                    "--features",
                    "graphics-lab",
                    "--locked",
                    "--",
                    "--output",
                    str(bundle / name),
                ]
                if name == "tmux.json":
                    argv.append("--tmux")
                subprocess.run(argv, cwd=ROOT, check=True, timeout=120)
        (bundle / "tmux.conf").write_text(
            f"set -g allow-passthrough {passthrough}\n"
            "set -g exit-empty on\nset -g status off\n"
        )
        manifest = {
            "schema_version": 1,
            "environment": environment_info(),
            "repository": str(ROOT),
            "git_head": command_info(["git", "rev-parse", "HEAD"], cwd=ROOT),
            "git_worktree": command_info(
                ["git", "status", "--porcelain", "--untracked-files=no"], cwd=ROOT
            ),
            "tool_sha256": digest(TOOL),
            "probe_sha256": digest(ROOT / "tests/graphics_terminal_probe.py"),
            "tmux_config_sha256": digest(bundle / "tmux.conf"),
            "passthrough": passthrough,
            "tmux": {"executable": tmux, "version": command_info([tmux, "-V"])},
            "ghostty": command_info(
                [str(GHOSTTY / "Contents/MacOS/ghostty"), "--version"]
            ),
        }
        if integration:
            manifest["suite"] = "integration"
            manifest["integration_inputs"] = {
                name: digest(ROOT / name) for name in INTEGRATION_INPUTS
            }
        else:
            manifest["fixtures"] = {name: digest(bundle / name) for name in FIXTURES}
        write_json(bundle / "manifest.json", manifest)
    except BaseException:
        # Keep incomplete build evidence; never offer it as a runnable bundle.
        print(f"Incomplete bundle retained: {bundle}", file=sys.stderr)
        raise
    print(f"Bundle: {bundle}")
    print("Run this command to create a fresh Ghostty instance:")
    print(launch_command(bundle))
    return bundle


def validate_bundle(bundle):
    manifest = read_json(bundle / "manifest.json")
    if not isinstance(manifest, dict):
        raise ReviewError("bundle manifest must be an object")
    if (
        manifest.get("schema_version") != 1
        or manifest.get("repository") != str(ROOT)
        or manifest.get("passthrough") not in ("on", "all")
    ):
        raise ReviewError("bundle does not match this repository or schema")
    if any(
        (bundle / name).exists() or (bundle / name).is_symlink()
        for name in (*RESULTS, "probe.sock", "run-started.json")
    ):
        raise ReviewError(
            "bundle already started; preserve its results and prepare a fresh bundle"
        )
    if manifest.get("tool_sha256") != digest(TOOL):
        raise ReviewError("review tool changed; prepare a fresh bundle")
    if manifest.get("probe_sha256") != digest(
        ROOT / "tests/graphics_terminal_probe.py"
    ):
        raise ReviewError("terminal probe changed; prepare a fresh bundle")
    suite = manifest.get("suite", "fixture")
    if suite == "integration":
        if manifest.get("integration_inputs") != {
            name: digest(ROOT / name) for name in INTEGRATION_INPUTS
        }:
            raise ReviewError(
                "integration probe inputs changed; prepare a fresh bundle"
            )
    elif suite == "fixture":
        if manifest.get("fixtures") != {
            name: digest(bundle / name) for name in FIXTURES
        }:
            raise ReviewError("fixture hashes do not match the prepared bundle")
    else:
        raise ReviewError("unsupported graphics review suite")
    if manifest.get("tmux_config_sha256") != digest(bundle / "tmux.conf"):
        raise ReviewError("tmux configuration changed; prepare a fresh bundle")
    tmux_record = manifest.get("tmux")
    tmux = tmux_record.get("executable") if isinstance(tmux_record, dict) else None
    if not isinstance(tmux, str) or not Path(tmux).is_absolute():
        raise ReviewError("bundle requires an absolute tmux executable path")
    return manifest


def summarize(bundle, *, integration=False):
    passed = True
    for name in RESULTS:
        path = bundle / name
        try:
            result = read_json(path)
            status = result.get("status")
            valid = (
                ("passed", "failed", "inconclusive")
                if integration
                else ("passed", "failed")
            )
            if status not in valid:
                status = "invalid report"
            if result.get("errors") or (
                integration and result.get("restoration_ok") is not True
            ):
                status = "failed"
        except FileNotFoundError:
            status = "missing (not completed)"
        except (OSError, ValueError, AttributeError, ReviewError):
            status = "invalid report"
        print(f"{name}: {status}")
        passed &= status == "passed"
    print(f"Results: {bundle}")
    print(
        "Protocol/cursor checks only; visible pixels, pacing and FPS are not verified."
    )
    return passed


def probe_command(bundle, index, integration):
    if integration:
        transport = ("direct", "tmux")[index]
        args = [str(ROOT / INTEGRATION_PROBE), "--transport", transport]
    else:
        args = [
            str(ROOT / "tests/graphics_terminal_probe.py"),
            "--fixture",
            str(bundle / FIXTURES[index]),
        ]
    return [sys.executable, *args, "--result", str(bundle / RESULTS[index])]


def integration_outcome(bundle, index, returncode):
    """Check whether the integration probe completed with a restored surface."""
    try:
        result = read_json(bundle / RESULTS[index])
    except (OSError, ValueError, ReviewError):
        return "failed"
    if (
        not isinstance(result, dict)
        or result.get("transport") != ("direct", "tmux")[index]
        or result.get("schema_version") != 1
        or result.get("restoration_ok") is not True
        or "allocation_pending" not in result
        or result["allocation_pending"] is not None
    ):
        return "failed"
    if (
        returncode == 0
        and result.get("status") == "passed"
        and result.get("errors") == []
    ):
        return "passed"
    if (
        returncode == 1
        and result.get("status") == "failed"
        and result.get("failure_kind") == "unsupported_protocol"
    ):
        return "unsupported"
    if (
        returncode == 1
        and result.get("status") == "inconclusive"
        and result.get("errors") == []
    ):
        return "inconclusive"
    return "failed"


def run_bundle(bundle, owned_terminal):
    if not owned_terminal or not os.isatty(0) or not os.isatty(1):
        raise ReviewError(
            "requires --owned-terminal and a fresh owned terminal on stdin/stdout"
        )
    if any(os.environ.get(name) for name in ("TMUX", "TMUX_PANE", "STY")):
        raise ReviewError("run outside existing tmux/screen in a fresh owned terminal")
    bundle = bundle.resolve()
    manifest = validate_bundle(bundle)
    write_json(
        bundle / "run-started.json",
        {
            "pid": os.getpid(),
            "environment": environment_info(),
            "tmux": command_info([manifest["tmux"]["executable"], "-V"]),
            "ghostty": command_info(
                [str(GHOSTTY / "Contents/MacOS/ghostty"), "--version"]
            ),
            "git_head": command_info(["git", "rev-parse", "HEAD"], cwd=ROOT),
        },
    )
    original = termios.tcgetattr(0)
    socket = bundle / "probe.sock"
    integration = manifest.get("suite") == "integration"
    environment = dict(os.environ, PANESKIN_OWNED_TERMINAL_PROBE="1")
    errors = []
    tmux_started = False
    try:
        direct = subprocess.run(
            probe_command(bundle, 0, integration),
            env=environment,
            timeout=45,
            check=False,
        )
        outcome = (
            integration_outcome(bundle, 0, direct.returncode)
            if integration
            else ("failed" if direct.returncode else "passed")
        )
        if outcome == "failed":
            errors.append("Direct probe failed; private tmux skipped")
        else:
            if outcome == "unsupported":
                errors.append(
                    "Direct graphics protocol unsupported; testing private tmux"
                )
            elif outcome == "inconclusive":
                errors.append(
                    "Direct graphics evidence inconclusive; testing private tmux"
                )
            tmux_started = True
            tmux_result = subprocess.run(
                [
                    manifest["tmux"]["executable"],
                    "-S",
                    str(socket),
                    "-f",
                    str(bundle / "tmux.conf"),
                    "new-session",
                    "-s",
                    "probe",
                    *probe_command(bundle, 1, integration),
                ],
                env=environment,
                timeout=50,
                check=False,
            )
            if (
                integration_outcome(bundle, 1, tmux_result.returncode) != "passed"
                if integration
                else tmux_result.returncode != 0
            ):
                errors.append("Private tmux probe failed")
    except (OSError, subprocess.SubprocessError) as error:
        errors.append(str(error)[:512])
    finally:
        try:
            if tmux_started and socket.exists():
                subprocess.run(
                    [manifest["tmux"]["executable"], "-S", str(socket), "kill-server"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                    timeout=5,
                    check=False,
                )
                # exit-empty may already have stopped the private server. A
                # nonzero kill-server result alone cannot establish a leak.
        except (OSError, subprocess.SubprocessError) as error:
            errors.append("Private tmux cleanup: " + str(error)[:512])
        finally:
            try:
                termios.tcsetattr(0, termios.TCSANOW, original)
            except (OSError, termios.error) as error:
                errors.append("Terminal restore: " + str(error)[:512])
            passed = summarize(bundle, integration=integration)
            for error in errors:
                print(error, file=sys.stderr)
    return 0 if passed and not errors else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    prepare = commands.add_parser(
        "prepare", help="generate fresh fixtures and launch instructions"
    )
    prepare.add_argument("--passthrough", choices=("on", "all"), default="all")
    prepare.add_argument(
        "--integration", action="store_true", help="prepare the live protocol probe"
    )
    run = commands.add_parser("run", help="run only inside the new owned terminal")
    run.add_argument("--bundle", type=Path, required=True)
    run.add_argument("--owned-terminal", action="store_true")
    args = parser.parse_args(argv)
    try:
        if args.command == "prepare":
            prepare_bundle(args.passthrough, integration=args.integration)
            return 0
        return run_bundle(args.bundle, args.owned_terminal)
    except (
        OSError,
        ValueError,
        ReviewError,
        subprocess.SubprocessError,
        termios.error,
    ) as error:
        print(f"Graphics review: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Graphics review interrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
