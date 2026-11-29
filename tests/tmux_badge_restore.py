"""Verify tmux overlays and exact cell restoration with recorded startup output."""

import argparse
import base64
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unicodedata

ROOT = Path(__file__).resolve().parents[1]
RECORDINGS = ROOT / "docs/evidence/owned-preview-2026-11-25"
TARGETS = {
    "badge": ("codex", "codex-0.172.0-startup.events.json", 3, ">_"),
    "codex-title": ("codex", "codex-0.172.0-startup.events.json", 6, "OpenAI Codex"),
    "claude-title": ("claude", "claude-2.1.326-startup.events.json", 12, "Claude Code"),
}
PLACEHOLDER = chr(0x10EEEE)


def fixture(directory, target):
    app, recording, column, original = TARGETS[target]
    events = json.loads((RECORDINGS / recording).read_text())
    startup = b"".join(
        base64.b64decode(event["base64"], validate=True)
        for event in events
        if event["kind"] == "output"
    )
    if target == "badge":
        original_mark = b"  >_ \x1b[1mOpenAI Codex"
        # Different neighboring backgrounds leave the ambient backdrop
        # ambiguous and exercise retention of both original target colors.
        colored_mark = (
            b" \x1b[48;2;1;2;3m \x1b[48;2;12;34;56m>\x1b[48;2;67;89;123m_"
            b"\x1b[48;2;4;5;6m \x1b[49m\x1b[1mOpenAI Codex"
        )
        assert startup.count(original_mark) == 1
        startup = startup.replace(original_mark, colored_mark, 1)
    if app == "claude":
        # The recorded start left the inherited pen unspecified. Use a
        # positive control with an explicit known pen for restoration.
        startup = b"\x1b[0m" + startup
    (directory / "startup").write_bytes(startup)
    # Mutate only the first cell. The untouched suffix can survive only if
    # PaneSkin restores its original glyphs before permitting app output.
    update_start = f"\x1b[?2026h\x1b[2;{column}H\x1b[38;2;123;45;67m".encode()
    update_end = b"\x1b[0m\x1b[56;3H\x1b[?2026l"
    restyle = update_start + original[0].encode() + update_end
    update = update_start + b"X" + update_end
    code = directory / app
    code.write_text(
        f"#!{sys.executable}\n"
        "import os, time, tty\n"
        "from pathlib import Path\n"
        "directory = Path(__file__).parent\n"
        "tty.setraw(0)\n"
        "os.write(1, (directory / 'startup').read_bytes())\n"
        "while not (directory / 'restyle').exists(): time.sleep(0.02)\n"
        f"for _ in range(10): os.write(1, {restyle!r}); time.sleep(0.065)\n"
        "(directory / 'restyled').touch()\n"
        "while not (directory / 'change').exists(): time.sleep(0.02)\n"
        f"os.write(1, {update!r})\n"
        "while not (directory / 'exit').exists(): time.sleep(0.02)\n"
        r"os.write(1, b'\x1b[?1049l')" + "\n"
    )
    code.chmod(0o700)


def review(directory, binary, tmux, cache, target):
    fixture(directory, target)
    app, _, column, original = TARGETS[target]

    def header_text(header):
        plain = re.sub(r"\x1b\[[0-9;:]*m", "", header)
        return "".join(char for char in plain if not unicodedata.combining(char))

    def target_cells(header):
        return header_text(header)[column - 1:column - 1 + len(original)]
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

    primary = "PaneSkin overlay restore marker"
    start = directory / "start.sh"
    launch = [str(binary), app, "--theme", "huawei"]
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
        if target == "badge":
            wait_for("mixed backdrops were not retained under the badge",
                     lambda _, header: target_cells(header) == PLACEHOLDER * len(original)
                     and "48;2;12;34;56m" in header and "48;2;67;89;123m" in header)
        else:
            native_title = {"codex": "盤古 · Codex", "claude": "盤古·Claude"}[app]
            wait_for("native title and application version were not both visible",
                     lambda _, header: native_title in header_text(header)
                     and "v" in header_text(header).split(native_title, 1)[1])
        (directory / "restyle").touch()
        if target == "badge":
            wait_for("badge contention did not expose the original glyphs and style",
                     lambda screen, header: "38;2;123;45;67m" in header
                     and target_cells(header) == original
                     and PLACEHOLDER in "\n".join(screen.splitlines()[5:]))
        else:
            # Native text is redrawn immediately. Observing the original title
            # between writes would depend on the capture command winning a race.
            wait_for("style-only redraw did not preserve the themed title and hero",
                     lambda screen, header: (directory / "restyled").exists()
                     and native_title in header_text(header)
                     and PLACEHOLDER in "\n".join(screen.splitlines()[5:]))
        (directory / "change").touch()
        wait_for("single-cell app update did not retain the original suffix",
                 lambda screen, header: "38;2;123;45;67m" in header
                 and target_cells(header) == "X" + original[1:]
                 and (target != "badge" or "48;2;67;89;123m" in header)
                 and PLACEHOLDER not in screen)
        (directory / "exit").touch()
        wait_for("alternate exit did not restore the primary screen",
                 lambda screen, _: primary in screen and PLACEHOLDER not in screen)
    finally:
        subprocess.run(command + ["kill-server"], env=env, check=True, timeout=5)
        os.close(descriptor)
        os.waitpid(pid, 0)

    print(f"{target} withdrawal preserved the hero during a target-only repaint, "
          "restored untouched glyphs, and left the original primary screen intact.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path, help="verify a staged Huawei cache")
    parser.add_argument("--target", choices=TARGETS, default="badge")
    args = parser.parse_args()
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    with tempfile.TemporaryDirectory(prefix="paneskin-overlay-") as path:
        review(Path(path), args.binary.resolve(), Path(tmux).resolve(), args.cache, args.target)
