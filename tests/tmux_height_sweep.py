"""Check settled and rapid pane resize recovery with a real CLI in a private tmux."""

import argparse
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
import tempfile
import termios
import time


ROOT = Path(__file__).resolve().parents[1]
FIRST = 58
LAST = 12
PLACEHOLDER = chr(0x10EEEE)
COPY = {
    "codex": ("讓想法，碼上成真", "C O D E   I T   P O S S I B L E"),
    "claude": ("從一行代碼，打開新的可能", "M A K E   I T   P O S S I B L E"),
}


def review(directory, app, binary, tmux, cache, settle):
    config = directory / "tmux.conf"
    config.write_text(
        "set -g allow-passthrough all\nset -g status off\nset -g remain-on-exit on\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    env = {
        key: value for key, value in os.environ.items()
        if key not in ("TMUX", "TMUX_PANE", "NO_COLOR")
    }
    env["TERM"] = "xterm-ghostty"
    env["PATH"] = str(tmux.parent) + os.pathsep + env["PATH"]
    prefix = [str(tmux), "-S", str(directory / "socket"), "-f", str(config)]
    ready = directory / "ready"
    launch = [str(binary.resolve()), app]
    if cache is not None:
        launch.extend(["--cache", str(cache.resolve())])
    start = directory / "start.sh"
    start.write_text(
        f"while [ ! -e {shlex.quote(str(ready))} ]; do sleep .05; done\n"
        "printf '\\033[0m'\n"
        + shlex.join(launch)
        + "\nsleep 5\n"
    )

    def run(*tokens):
        return subprocess.check_output(prefix + list(tokens), env=env, text=True, timeout=5)

    pane = run("new-session", "-d", "-s", "sweep", "-P", "-F", "#{pane_id}",
               "-c", str(ROOT), shlex.join(["/bin/sh", str(start)])).strip()
    pid, descriptor = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 70, 89, 1246, 2240))
        os.execve(prefix[0], prefix + ["attach", "-t", "sweep"], env)

    def drain(seconds):
        deadline = time.monotonic() + seconds
        while (remaining := deadline - time.monotonic()) > 0:
            if select.select([descriptor], [], [], min(remaining, .04))[0]:
                os.read(descriptor, 65536)

    def resize(height):
        run("resize-pane", "-t", pane, "-y", str(height))

    def capture(height):
        actual = int(run("display-message", "-p", "-t", pane, "#{pane_height}").strip())
        assert actual == height, (height, actual)
        screen = run("capture-pane", "-p", "-t", pane)
        hero = any(row.count(PLACEHOLDER) > 12 for row in screen.splitlines()[5:])
        copy_lines = (*COPY[app], "盤古大模型 · 昇騰計算平台")
        return hero, all(line in screen for line in copy_lines)

    def monotone(samples, growing):
        for layer, name in enumerate(("hero", "copy")):
            ordered = [(height, state[layer]) for height, state in samples]
            flags = [shown for _, shown in ordered]
            assert flags == sorted(flags, reverse=not growing), (name, ordered)

    try:
        deadline = time.monotonic() + 5
        while not run("list-clients").strip():
            assert time.monotonic() < deadline, "private tmux client did not attach"
            drain(.05)
        run("split-window", "-v", "-d", "-t", pane, "-l", "10", "sleep 180")
        resize(FIRST)
        drain(.35)
        ready.touch()
        drain(5)
        assert capture(FIRST) == (True, True), "real CLI did not enter themed welcome"

        def sweep(heights):
            samples = []
            for height in heights:
                resize(height)
                drain(settle)
                state = capture(height)
                samples.append((height, state))
            return samples

        descending = sweep(range(FIRST, LAST - 1, -1))
        ascending = sweep(range(LAST, FIRST + 1))
        monotone(descending, growing=False)
        monotone(ascending, growing=True)
        for samples in (descending, ascending):
            assert dict(samples)[44] == (True, True), samples
            if app == "codex":
                assert dict(samples)[27] == (True, True), samples

        for height in [*range(FIRST - 1, 26, -1), *range(28, 45)]:
            resize(height)
            drain(.004)
        recovered = False
        for _ in range(20):
            drain(.1)
            if capture(44) == (True, True):
                recovered = True
                break
        assert recovered, "hero and copy did not recover at final height 44"
        return {"app": app, "descending": descending, "ascending": ascending,
                "rapid_final_height": 44, "rapid_recovered": recovered}
    finally:
        subprocess.run(prefix + ["kill-server"], env=env, check=True, timeout=5)
        os.close(descriptor)
        os.waitpid(pid, 0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=COPY)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--settle", type=float, default=.45,
                        help="seconds to allow each resized pane to settle")
    args = parser.parse_args()
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    if args.settle <= 0:
        parser.error("settle duration must be positive")
    with tempfile.TemporaryDirectory(prefix="paneskin-height-") as path:
        result = review(Path(path), args.app, args.binary, Path(tmux).resolve(),
                        args.cache, args.settle)
    print(json.dumps(result))
