"""Check safe region changes and focus in an isolated tmux server."""

import argparse
from collections import Counter
import fcntl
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

from tmux_height_sweep import PLACEHOLDER, ROOT, UPLOAD_HEAD, placeholder_rect


COLUMNS, HEIGHT = 92, 31
CELL_WIDTH, CELL_HEIGHT = 17, 37
TITLES = {"claude": "盤古·Claude", "codex": "盤古 · Codex"}


def startup_fixture(directory):
    def frame(body, cursor="28;3"):
        return (f"\x1b[?2026h{body}\x1b[{cursor}H\x1b[?2026l").encode()

    divider = "─" * COLUMNS
    start = frame(
        "\x1b[0m\x1b[?1049h\x1b[2J"
        "\x1b[2;2H▐▛███▛█\x1b[2;12HClaude Code v2.1.326"
        "\x1b[3;1H▝▜██████▖\x1b[3;12HOpus 5.5"
        "\x1b[4;2H▝▝\x1b[4;7H▝▝\x1b[4;12H/fixture"
        # Row 25 initially looks blank but was written, so it lacks blank proof.
        "\x1b[25;2H "
        "\x1b[26;1HStarting fixture"
        f"\x1b[27;1H{divider}\x1b[28;1H❯\x1b[29;1H{divider}"
    )
    updates = {
        "grow": frame("\x1b[26;1H\x1b[2K\x1b[31;1Hspace grew"),
        "prove": frame("\x1b[25;1H\x1b[2K\x1b[31;1H\x1b[2Kproof available"),
        "intrude": frame("\x1b[8;32HApplication output occupies the hero"),
        "vacate": frame("\x1b[8;1H\x1b[2K"),
        "exit": b"\x1b[?1049l",
    }
    script = directory / "claude"
    script.write_text(
        f"#!{sys.executable}\n"
        "import os, time, tty\n"
        "assert os.environ.get('CLAUDE_CODE_NO_FLICKER') == '1', 'fullscreen renderer not requested'\n"
        "from pathlib import Path\n"
        "directory = Path(__file__).parent\n"
        "tty.setraw(0)\n"
        f"os.write(1, {start!r})\n"
        f"for name, output in {list(updates.items())!r}:\n"
        "    while not (directory / name).exists(): time.sleep(0.01)\n"
        "    os.write(1, output)\n"
    )
    script.chmod(0o700)


def review(directory, app, binary, tmux, cache, real_cli):
    if not real_cli:
        startup_fixture(directory)
    config = directory / "tmux.conf"
    config.write_text(
        "set -g allow-passthrough all\n"
        "set -g status off\n"
        "set -g focus-events on\n"
        "set -g mouse on\n"
        "set -g remain-on-exit on\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    env = {key: value for key, value in os.environ.items()
           if key not in ("TMUX", "TMUX_PANE", "NO_COLOR")}
    env.update(TERM="xterm-ghostty", COLORTERM="truecolor")
    paths = [str(tmux.parent), env["PATH"]]
    if not real_cli:
        env.pop("CLAUDE_CODE_NO_FLICKER", None)
        paths.insert(0, str(directory))
    env["PATH"] = os.pathsep.join(paths)
    command = [str(tmux), "-S", str(directory / "socket"), "-f", str(config)]
    launch = [str(binary), app]
    if cache is not None:
        launch.extend(["--cache", str(cache.resolve())])
    start = directory / "start.sh"
    ready = directory / "ready"
    start.write_text(
        f"while [ ! -e {shlex.quote(str(ready))} ]; do sleep 0.02; done\n"
        "printf '\\033[0m'\n"
        + shlex.join(launch)
        + "\n"
    )

    def run(*tokens):
        return subprocess.check_output(command + list(tokens), env=env, text=True, timeout=5)

    pane = run("new-session", "-d", "-s", "region", "-P", "-F", "#{pane_id}",
               "-c", str(ROOT), shlex.join(["/bin/sh", str(start)])).strip()
    # Codex's startup help may occupy several extra lines.
    height = 44 if app == "codex" else HEIGHT
    client_rows = height + 11
    pid, descriptor = pty.fork()
    if pid == 0:
        window = struct.pack("HHHH", client_rows, COLUMNS,
                             COLUMNS * CELL_WIDTH, client_rows * CELL_HEIGHT)
        fcntl.ioctl(1, termios.TIOCSWINSZ, window)
        os.execve(command[0], command + ["attach", "-t", "region"], env)

    wire_tail = b""
    uploads = Counter()
    virtual_resizes = 0
    frame_selections = 0

    def drain():
        nonlocal wire_tail, virtual_resizes, frame_selections
        if not select.select([descriptor], [], [], 0.025)[0]:
            return
        # Drain image data at PTY speed between grid observations. Sampling
        # one chunk per tmux subprocess can backpressure a larger intro.
        until = time.monotonic() + 0.025
        while select.select([descriptor], [], [], 0)[0] and time.monotonic() < until:
            chunk = wire_tail + os.read(descriptor, 65536)
            for match in UPLOAD_HEAD.finditer(chunk):
                if match.end() <= len(wire_tail):
                    continue
                fields = dict(pair.split(b"=", 1) for pair in match[1].split(b","))
                width, height = fields.get(b"c", b""), fields.get(b"r", b"")
                if fields.get(b"U") == b"1" and width.isdigit() and height.isdigit():
                    uploads[(int(width), int(height))] += 1
            select_frame = b"a=a,i="
            frame_selections += chunk[max(0, len(wire_tail) - len(select_frame) + 1):].count(select_frame)
            resize = b"a=p,U=1,"
            virtual_resizes += chunk[max(0, len(wire_tail) - len(resize) + 1):].count(resize)
            wire_tail = chunk[-256:]

    def snapshots(seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            drain()
            # Read the flag and grid in one tmux command queue. The grid is
            # mutable during synchronization even though the client sees the
            # final frame only. A partial grid is not a visible frame.
            status, _, screen = run(
                "display-message", "-pt", pane, "#{synchronized_output_flag}",
                ";", "capture-pane", "-pt", pane,
            ).partition("\n")
            assert status in ("0", "1"), "tmux lacks synchronized-output observation"
            if status == "0":
                yield screen

    def wait_for(message, condition, seconds=10):
        for screen in snapshots(seconds):
            if condition(screen):
                return screen
        raise AssertionError(message)

    def header(screen):
        rows = screen.splitlines()
        return len(rows) > 1 and TITLES[app] in rows[1] and any(
            PLACEHOLDER in row for row in rows[:4]
        )

    def themed(screen):
        return header(screen) and placeholder_rect(screen)

    def stays_themed(reason, seconds=1):
        observed = False
        for screen in snapshots(seconds):
            observed = True
            assert themed(screen), (
                reason, {"title_and_badge": header(screen), "hero": placeholder_rect(screen)},
            )
        assert observed, "no committed tmux grid during sustained visibility check"

    def fresh_hero_upload(screen, previous):
        rect = themed(screen)
        if not rect:
            return False
        shape = (rect["width"], rect["height"])
        return uploads[shape] > previous[shape]

    try:
        wait_for("private tmux client did not attach", lambda _: run("list-clients").strip())
        other = run("split-window", "-v", "-d", "-t", pane, "-l", "10", "-P",
                    "-F", "#{pane_id}", "sleep 90").strip()
        assert run("display-message", "-pt", pane, "#{pane_width} #{pane_height}").strip() == (
            f"{COLUMNS} {height}"
        )
        # Wait for the split size to reach the controlling PTY via SIGWINCH.
        for _ in snapshots(.35):
            pass
        ready.touch()
        initial = placeholder_rect(wait_for("theme did not appear at startup", themed))
        wait_for("no image upload for initial theme", lambda screen: fresh_hero_upload(screen, Counter()))
        wait_for("intro did not advance on the attached client", lambda _: frame_selections >= 2, seconds=2)
        if real_cli:
            stays_themed("idle CLI lost its initial theme", seconds=12)
        else:
            (directory / "grow").touch()
            # Evaluate the frame that first exposes the app marker, then
            # sample through the complete next second to detect clear/repaint.
            screen = wait_for("fixture growth did not reach tmux", lambda s: "space grew" in s)
            assert themed(screen) and placeholder_rect(screen) == initial, (
                "growth with one unproven row should retain the original layout"
            )
            stays_themed("theme became blank after growth with one unproven row")
        run("select-pane", "-t", other)
        stays_themed("switching pane focus removed the theme")
        run("select-pane", "-t", pane)
        stays_themed("restoring pane focus removed the theme")
        run("copy-mode", "-t", pane)
        assert run("display-message", "-pt", pane, "#{pane_in_mode}").strip() == "1"
        # capture-pane reads the underlying application grid while tmux
        # displays its separate copy-mode view. Wait for actual withdrawal
        # from the underlying grid, rather than assuming the polling delay.
        wait_for("copy mode did not withdraw the underlying theme",
                 lambda screen: PLACEHOLDER not in screen and TITLES[app] not in screen)
        before_cancel = uploads.copy()
        run("send-keys", "-t", pane, "-X", "cancel")
        assert run("display-message", "-pt", pane, "#{pane_in_mode}").strip() == "0"
        wait_for("theme did not recover after leaving copy mode",
                 lambda screen: fresh_hero_upload(screen, before_cancel))
        if not real_cli:
            prior_resizes = virtual_resizes
            (directory / "prove").touch()
            for screen in snapshots(10):
                if "proof available" not in screen:
                    continue
                assert themed(screen), "proven expansion briefly removed the theme"
                if placeholder_rect(screen)["height"] > initial["height"]:
                    break
            else:
                raise AssertionError("layout did not grow after the expanded region became safe")
            wait_for("same-raster growth did not reuse the live image placement",
                     lambda _: virtual_resizes > prior_resizes)
            (directory / "intrude").touch()
            screen = wait_for("foreground application output after intrusion did not arrive",
                              lambda s: "Application output occupies the hero" in s)
            assert not any(PLACEHOLDER in row for row in screen.splitlines()[4:]), (
                "the hero did not yield to the app's write"
            )
            assert header(screen), "the independent title and badge should remain in place"
            before_restore = uploads.copy()
            (directory / "vacate").touch()
            wait_for("hero did not return after the foreground app cleared its row",
                     lambda s: "Application output occupies the hero" not in s
                     and fresh_hero_upload(s, before_restore))
            (directory / "exit").touch()
            wait_for("overlay cells persisted after alternate-screen exit",
                     lambda s: PLACEHOLDER not in s and TITLES[app] not in s)
    finally:
        subprocess.run(command + ["kill-server"], env=env, check=True, timeout=5)
        os.close(descriptor)
        os.waitpid(pid, 0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", choices=TITLES, default="claude")
    parser.add_argument("--real-cli", action="store_true",
                        help="use the installed app without submitting model input")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path)
    args = parser.parse_args()
    if not args.real_cli and args.app != "claude":
        parser.error("the deterministic fixture models Claude")
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    with tempfile.TemporaryDirectory(prefix="paneskin-region-") as path:
        review(Path(path), args.app, args.binary.resolve(), Path(tmux).resolve(), args.cache,
               args.real_cli)
    print(f"{args.app} region recovery passed ({'real CLI' if args.real_cli else 'fixture'}).")
