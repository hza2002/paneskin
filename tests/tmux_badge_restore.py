"""Verify live tmux cell restoration using captured Codex startup output."""

import argparse
import base64
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
RECORDING = (
    ROOT / "docs/evidence/owned-preview-2026-11-25/codex-0.172.0-startup.events.json"
)
PLACEHOLDER = chr(0x10EEEE)


def fixture(directory):
    events = json.loads(RECORDING.read_text())
    startup = b"".join(
        base64.b64decode(event["base64"], validate=True)
        for event in events[:13]
        if event["kind"] == "output"
    )
    (directory / "startup").write_bytes(startup)
    # Mutate only the first cell of the recognized mark. The unmodified
    # underscore can survive only if PaneSkin restores it before app output.
    update_start = b"\x1b[?2026h\x1b[2;3H\x1b[38;2;123;45;67m"
    update_end = b"\x1b[0m\x1b[56;3H\x1b[?2026l"
    restyle = update_start + b">" + update_end
    update = update_start + b"X" + update_end
    code = directory / "codex"
    code.write_text(
        f"#!{sys.executable}\n"
        "import os, time, tty\n"
        "from pathlib import Path\n"
        "directory = Path(__file__).parent\n"
        "tty.setraw(0)\n"
        "os.write(1, (directory / 'startup').read_bytes())\n"
        "while not (directory / 'restyle').exists(): time.sleep(0.02)\n"
        f"for _ in range(10): os.write(1, {restyle!r}); time.sleep(0.065)\n"
        "while not (directory / 'change').exists(): time.sleep(0.02)\n"
        f"os.write(1, {update!r})\n"
        "while not (directory / 'exit').exists(): time.sleep(0.02)\n"
        r"os.write(1, b'\x1b[?1049l')" + "\n"
    )
    code.chmod(0o700)


def review(directory, binary, tmux, cache):
    fixture(directory)
    config = directory / "tmux.conf"
    config.write_text(
        "set -g allow-passthrough all\n"
        "set -g status off\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    command = [str(tmux), "-S", str(directory / "socket"), "-f", str(config)]
    env = {k: v for k, v in os.environ.items() if k not in ("TMUX", "TMUX_PANE")}
    env["TERM"] = "xterm-ghostty"
    env["PATH"] = os.pathsep.join((str(directory), str(tmux.parent), env["PATH"]))

    def run(*arguments):
        return subprocess.check_output(command + list(arguments), env=env, text=True, timeout=5)

    primary = "PaneSkin badge restore marker"
    start = directory / "start.sh"
    launch = [str(binary), "codex"]
    if cache is not None:
        launch.extend(["--cache", str(cache.resolve())])
    start.write_text(
        f"while [ ! -e {shlex.quote(str(directory / 'attach'))} ]; do sleep 0.05; done\n"
        f"printf '%s\\n' {shlex.quote(primary)}\n"
        + shlex.join(launch)
        + "\nsleep 15\n"
    )
    pane = run("new-session", "-d", "-s", "trial", "-P", "-F", "#{pane_id}",
               shlex.join(["/bin/sh", str(start)])).strip()
    pid, descriptor = pty.fork()
    if pid == 0:
        # 14×32 client cells match the square two-cell mark's raster aspect.
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 58, 160, 2240, 1856))
        os.execve(command[0], command + ["attach", "-t", "trial"], env)

    def wait_for(description, condition):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if select.select([descriptor], [], [], 0.05)[0]:
                os.read(descriptor, 65536)
            screen = run("capture-pane", "-ep", "-t", pane)
            rows = screen.splitlines()
            mark = rows[1] if len(rows) > 1 else ""
            if condition(screen, mark):
                return
        raise AssertionError(description)

    try:
        wait_for("tmux client did not attach", lambda *_: run("list-clients").strip())
        (directory / "attach").touch()
        wait_for("two app mark cells were not themed",
                 lambda _, mark: mark.count(PLACEHOLDER) == 2)
        (directory / "restyle").touch()
        wait_for("logo-only app redraw did not keep hero visible",
                 lambda screen, mark: "123;45;67m>" in mark and "_" in mark
                 and PLACEHOLDER in screen and PLACEHOLDER not in mark)
        (directory / "change").touch()
        wait_for("single-cell app update did not retain the original underscore",
                 lambda screen, mark: "123;45;67mX" in mark and "_" in mark
                 and PLACEHOLDER not in screen)
        (directory / "exit").touch()
        wait_for("alternate exit did not restore the primary screen",
                 lambda screen, _: primary in screen and PLACEHOLDER not in screen)
    finally:
        subprocess.run(command + ["kill-server"], env=env, check=True, timeout=5)
        os.close(descriptor)
        os.waitpid(pid, 0)

    print("Badge withdrawal preserved the hero during a logo-only repaint, "
          "restored an untouched glyph, and left the original primary screen intact.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path, help="verify a staged Huawei cache")
    args = parser.parse_args()
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    with tempfile.TemporaryDirectory(prefix="paneskin-badge-") as path:
        review(Path(path), args.binary.resolve(), Path(tmux).resolve(), args.cache)
