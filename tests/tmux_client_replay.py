"""Exercise quiet KGP replay across equal-size tmux clients on a private socket."""

import argparse
import base64
import json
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


def tmux(binary, root):
    return [binary, "-S", str(root / "socket"), "-f", str(root / "tmux.conf")]


def pane(binary, root, image_id):
    # The two IDs belong only to this private protocol peer.
    fixture = json.loads((root / "fixture.json").read_text())
    resource = fixture["virtual_uploads"][str(image_id)]
    upload = base64.b64decode(resource["upload"], validate=True)
    previous = set()
    first = True
    while True:
        # Deliberately poll only in this bounded private experiment.
        members = subprocess.check_output(
            tmux(binary, root)
            + ["list-clients", "-F", "#{client_pid}:#{client_created}"],
            text=True,
        ).splitlines()
        current = set(members)
        if current - previous:
            os.write(1, upload)
            if first:
                cells = f"\x1b[2;3H\x1b[38;2;1;2;3m{resource['row']}\x1b[0m"
                os.write(1, cells.encode())
                first = False
        previous = current
        time.sleep(0.1)


def attach(command, env, cell_width, cell_height):
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 55, 140, 140 * cell_width, 55 * cell_height))
        os.execve(command[0], command + ["attach", "-t", "trial"], env)
    return pid, fd


def check_uploads(clients, rows):
    expected = [f"a=T,U=1,i={i},".encode() for i in (0x01010203, 0xFE010203)]
    streams = {fd: bytearray() for _, fd in clients}
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        ready, _, _ = select.select(list(streams), [], [], 0.1)
        for fd in ready:
            streams[fd].extend(os.read(fd, 65536))
        if (all(all(tag in data for tag in expected) for data in streams.values())
                and all(row in streams[clients[-1][1]] for row in rows)):
            return
    raise AssertionError(
        [[data.count(tag) for tag in expected] for data in streams.values()]
    )


def exercise(binary, root):
    command = tmux(binary, root)
    env = {k: v for k, v in os.environ.items() if k not in ("TMUX", "TMUX_PANE")}
    env["TERM"] = "xterm-ghostty"

    def run(*args):
        subprocess.run(command + list(args), check=True, env=env, timeout=5)

    def check_metrics(expected):
        output = subprocess.check_output(
            command + ["list-clients", "-F",
                       "#{client_pid} #{client_cell_width} #{client_cell_height}"],
            env=env, text=True, timeout=5,
        )
        actual = {}
        for line in output.splitlines():
            pid, width, height = map(int, line.split())
            actual[pid] = (width, height)
        assert actual == expected, (actual, expected)

    def child(i):
        return shlex.join(
            [
                sys.executable,
                str(Path(__file__).resolve()),
                "--tmux",
                binary,
                "--pane",
                str(root),
                str(i),
            ]
        )

    (root / "tmux.conf").write_text(
        "set -g allow-passthrough all\nset -g status off\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    subprocess.run(
        ["cargo", "run", "--quiet", "--locked", "-p", "paneskin-runtime",
         "--features", "graphics-lab", "--example", "graphics_fixture", "--",
         "--tmux", "--output", str(root / "fixture.json")],
        check=True, cwd=Path(__file__).resolve().parents[1],
    )
    rows = [v["row"].encode() for v in json.loads((root / "fixture.json").read_text())["virtual_uploads"].values()]
    clients = []
    run("new-session", "-d", "-s", "trial", child(0x01010203))
    try:
        run("split-window", "-h", child(0xFE010203))
        clients.append(attach(command, env, 14, 32))
        check_uploads(clients, rows)
        check_metrics({clients[0][0]: (14, 32)})
        clients.append(attach(command, env, 10, 20))
        check_uploads(clients, rows)
        check_metrics({clients[0][0]: (14, 32), clients[1][0]: (10, 20)})
        run("detach-client", "-s", "trial")
        clients.append(attach(command, env, 0, 0))
        check_uploads(clients[-1:], rows)
        check_metrics({clients[-1][0]: (0, 0)})
    finally:
        run("kill-server")
        for pid, fd in clients:
            os.close(fd)
            os.waitpid(pid, 0)
    print("Both pane resources reached the new, existing, and reattached clients.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--pane", nargs=2, help=argparse.SUPPRESS)
    args = parser.parse_args()
    binary = shutil.which(args.tmux)
    if binary is None:
        parser.error("tmux executable not found")
    if args.pane:
        pane(binary, Path(args.pane[0]), int(args.pane[1]))
    else:
        with tempfile.TemporaryDirectory(prefix="paneskin-client-") as temp:
            exercise(binary, Path(temp))
