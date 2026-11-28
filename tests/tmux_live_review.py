"""Measure a real themed CLI in a disposable Ghostty/tmux session on macOS."""

import argparse
import csv
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
GHOSTTY = "/Applications/Ghostty.app/Contents/MacOS/ghostty"


def review(args, root):
    config = root / "tmux.conf"
    config.write_text(
        "set -g allow-passthrough all\nset -g status off\nset -g remain-on-exit on\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    command = [args.tmux, "-S", str(root / "socket"), "-f", str(config)]
    env = {k: v for k, v in os.environ.items() if k not in ("TMUX", "TMUX_PANE")}
    ready = root / "ready"
    status = root / "status"
    start = root / "start.sh"
    start.write_text(
        f"while [ ! -f {shlex.quote(str(ready))} ]; do sleep .05; done\n"
        + "printf '%s\\n' 'PaneSkin primary screen sentinel'\n"
        + shlex.join([str(args.binary.resolve()), args.app])
        + f'\necho "$?" > {shlex.quote(str(status))}\nsleep 10\n'
    )

    def tmux(*argv):
        return subprocess.check_output(command + list(argv), env=env, text=True, timeout=5).strip()

    phases = []

    def observe(stage):
        cells = tmux("capture-pane", "-p", "-t", pane)
        red = None
        if args.snapshots:
            # A stream emits only on compositor changes. Request a fresh snapshot
            # for each checkpoint rather than assigning the last frame to a resize.
            left, top, width, height, window_width, window_height = map(int, tmux(
                "display-message", "-p", "-t", pane,
                "#{pane_left} #{pane_top} #{pane_width} #{pane_height} #{window_width} #{window_height}",
            ).split())
            bounds = [left / window_width, (top + height / 3) / window_height,
                      (left + width) / window_width, (top + 3 * height / 4) / window_height]
            red = int(subprocess.check_output(
                [args.sampler, str(window.pid), "--snapshot", *map(str, bounds)],
                text=True, timeout=12,
            ))
        phases.append({
            "stage": stage,
            "window_red_samples_in_pane_band": red,
            "timestamp_ns": time.monotonic_ns(),
            "placeholder_cells": cells.count(chr(0x10EEEE)),
            "test_input_visible": "PaneSkin-input-check" in cells,
            "grid": tmux("display-message", "-p", "-t", pane, "#{pane_width}x#{pane_height}"),
        })

    pane = tmux("new-session", "-d", "-s", "review", "-P", "-F", "#{pane_id}",
                shlex.join(["/bin/sh", str(start)]))
    restored_primary = None
    window = sampler = None
    frames = root / "frames.csv"
    try:
        window = subprocess.Popen(
            [GHOSTTY, "--config-default-files=false", "--window-save-state=never",
             "--shell-integration=none", "--fullscreen=true", f"--font-size={args.font_size}",
             "--background=0e0f12", "--window-padding-x=0", "--window-padding-y=0",
             "-e", *command, "attach", "-t", "review"],
            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        with frames.open("w") as output:
            time.sleep(1.5)
            if args.pane_width:
                tmux("split-window", "-h", "-b", "-d", "-t", pane, "sleep 90")
                tmux("resize-pane", "-t", pane, "-x", str(args.pane_width))
                # resize-pane returns before tmux delivers TIOCSWINSZ. A user
                # typing a command into an established split starts after this.
                path = tmux("display-message", "-p", "-t", pane, "#{pane_tty}")
                fd = os.open(path, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
                try:
                    deadline = time.monotonic() + 4
                    while os.get_terminal_size(fd).columns != args.pane_width:
                        if time.monotonic() >= deadline:
                            raise RuntimeError("pane PTY did not reach its requested width")
                        time.sleep(0.02)
                finally:
                    os.close(fd)
            if args.snapshots:
                ready.touch()
            else:
                sampler = subprocess.Popen([args.sampler, str(window.pid), "31", str(ready)], stdout=output)
            deadline = time.monotonic() + 20
            while not ready.exists():
                if (sampler and sampler.poll() is not None) or time.monotonic() >= deadline:
                    raise RuntimeError("could not start the Ghostty window capture")
                time.sleep(0.05)
            time.sleep(4)
            observe("welcome")
            tmux("send-keys", "-t", pane, "-l", "PaneSkin-input-check")
            time.sleep(1)
            observe("typing")
            tmux("send-keys", "-t", pane, "C-u")
            time.sleep(5)
            observe("idle")
            peer = tmux("split-window", "-h", "-d", "-P", "-F", "#{pane_id}", "-t", pane, "sleep 60")
            time.sleep(2)
            observe("split")
            tmux("kill-pane", "-t", peer)
            time.sleep(2)
            observe("expanded")
            tmux("new-window", "-n", "away", "sleep 60")
            time.sleep(1)
            tmux("select-window", "-t", pane)
            time.sleep(2)
            observe("returned")
            tmux("send-keys", "-t", pane, "C-c")
            time.sleep(0.15)
            if not status.exists():
                tmux("send-keys", "-t", pane, "C-c")
            time.sleep(1)
            if not status.exists():
                tmux("send-keys", "-t", pane, "C-d")
            for _ in range(40):
                if status.exists():
                    primary = tmux("capture-pane", "-p", "-t", pane)
                    restored_primary = ("PaneSkin primary screen sentinel" in primary
                                        and chr(0x10EEEE) not in primary)
                    break
                time.sleep(0.05)
            if sampler:
                sampler.wait(timeout=20)
                if sampler.returncode:
                    raise RuntimeError(f"window sampler exited {sampler.returncode}")
    finally:
        for process in (sampler, window):
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        subprocess.run(command + ["kill-server"], env=env, capture_output=True, timeout=5)
    with frames.open() as handle:
        samples = [(int(t), int(h), int(r)) for t, _, h, r in csv.reader(handle)]
    return {
        "app": args.app, "phases": phases, "window_samples": samples,
        "primary_screen_restored": restored_primary,
        "exit_status": int(status.read_text()) if status.exists() else None,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=("codex", "claude"))
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--sampler", required=True,
                        help="compiled docs/evidence/huawei-integration/window-motion.swift")
    parser.add_argument("--snapshots", action="store_true", help="capture the current pane at each checkpoint instead of streaming motion")
    parser.add_argument("--pane-width", type=int, help="initial width of a right-hand split")
    parser.add_argument("--font-size", type=float, default=12)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="paneskin-live-") as directory:
        result = review(args, Path(directory))
    args.output.write_text(json.dumps(result, indent=2) + "\n")
