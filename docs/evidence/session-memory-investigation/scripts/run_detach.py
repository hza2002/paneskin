#!/usr/bin/env python3
"""Detach/no-client deletion reachability test.

The Ghostty window runs a shell loop: attach tmux, then after detach wait for a
reattach marker, then attach again. This keeps the terminal process alive while
no tmux client is attached, so a deletion can be sent to the pane host and the
terminal memory compared before/after reattach.
"""
import json
import os
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    lab = Lab("detach-%d" % int(time.time()), "tmux", id_base=8600000)
    lab.launcher_override = (
        '#!/bin/sh\n'
        '"{tmux}" -L "{socket}" -f "{config}" attach-session -t main\n'
        'while [ ! -f "{run_dir}/reattach" ]; do sleep 0.2; done\n'
        'rm -f "{run_dir}/reattach"\n'
        'exec "{tmux}" -L "{socket}" -f "{config}" attach-session -t main\n'
    )
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c = max(8, min(50, cols - 2))
        r = max(6, min(22, rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        image_id = lab.id_base + 1
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [FRAMES + "/intro924-30/000.png",
                                   FRAMES + "/intro924-30/040.png"],
                        "placement": placement}, timeout=30)
        time.sleep(5)
        lab.snapshot("attached_loaded", vmmap=True)
        tty = lab.tmux_ok("list-clients", "-F", "#{client_tty}").splitlines()
        if not tty:
            raise RuntimeError("no client to detach")
        lab.tmux_ok("detach-client", "-t", tty[0])
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            clients = lab.tmux_ok("list-clients", "-F", "#{client_pid}")
            if not clients.strip():
                break
            time.sleep(0.1)
        time.sleep(1)
        lab.snapshot("no_client", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(5)
        lab.snapshot("deleted_no_client", vmmap=True)
        open(os.path.join(lab.run_dir, "reattach"), "w").close()
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            clients = lab.tmux_ok("list-clients", "-F", "#{client_pid}")
            if clients.strip():
                break
            time.sleep(0.1)
        time.sleep(2)
        lab.snapshot("reattached", vmmap=True)
        print(json.dumps({"image_id": image_id, "clients_after_reattach": clients}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
