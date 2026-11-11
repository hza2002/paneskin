#!/usr/bin/env python3
"""Two dedicated tmux clients: duplicate terminal image storage and detach.

Client 1 is the lab's Ghostty. Client 2 is a second dedicated Ghostty window
attached to the same test tmux server/session. The image is re-uploaded after
client 2 attaches so both terminals receive it. We then detach client 1 and
check that client 2 still holds/clears the image.
"""
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES, run  # noqa: E402


def ps_pid(needle):
    res = run(["ps", "-axo", "pid=,command="])
    pids = []
    for line in res.stdout.splitlines():
        if needle in line and "Ghostty.app/Contents/MacOS/ghostty" in line:
            try:
                pids.append(int(line.split(None, 1)[0]))
            except ValueError:
                pass
    return max(pids) if pids else None


def vm(pid, label, run_dir):
    data = {}
    fp = run(["footprint", "-p", str(pid)])
    for line in fp.stdout.splitlines():
        s = line.strip()
        if s.startswith("phys_footprint:"):
            data["phys_footprint"] = s.split(":", 1)[1].strip()
        if s.startswith("phys_footprint_peak:"):
            data["phys_footprint_peak"] = s.split(":", 1)[1].strip()
    v = run(["vmmap", "-summary", str(pid)])
    path = os.path.join(run_dir, "client2-vmmap-%s.txt" % label)
    with open(path, "w") as fh:
        fh.write(v.stdout)
    for line in v.stdout.splitlines():
        if line.startswith("IOAccelerator (graphics)"):
            data["ioaccel"] = line.split()[2]
        if line.startswith("MALLOC_LARGE (empty)"):
            data["malloc_empty"] = line.split()[2]
        if line.startswith("MALLOC_LARGE "):
            data["malloc_active"] = line.split()[2]
    res = run(["ps", "-p", str(pid), "-o", "rss="])
    data["rss_kb"] = int(res.stdout.strip() or 0)
    return data


def main():
    lab = Lab("twoclient-%d" % int(time.time()), "tmux", id_base=8700000)
    host = None
    client2 = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c = max(8, min(50, cols - 2))
        r = max(6, min(22, rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        image_id = lab.id_base + 1
        frames = [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"]
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": frames,
                        "placement": placement}, timeout=30)
        time.sleep(5)
        lab.snapshot("client1_loaded", vmmap=True)
        # Launch a second dedicated client attached to the same test server.
        script = os.path.join(lab.run_dir, "client2.sh")
        with open(script, "w") as fh:
            fh.write("#!/bin/sh\nexec %s -L %s -f %s attach-session -t main\n" % (
                self_tmux(), lab.tmux_socket, lab.tmux_config))
        os.chmod(script, 0o755)
        args = ["open", "-na", "/Applications/Ghostty.app", "--args",
                "--command=" + script, "--quit-after-last-window-closed=true",
                "--window-save-state=never", "--window-padding-x=0",
                "--window-padding-y=0", "--background-opacity=1",
                "--macos-titlebar-style=hidden"]
        run(args)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            client2 = ps_pid("--command=" + script)
            if client2:
                clients = lab.tmux("list-clients", "-F", "#{client_pid} #{client_tty}")
                if clients.returncode == 0 and len(clients.stdout.splitlines()) >= 2:
                    break
            time.sleep(0.2)
        if not client2:
            raise RuntimeError("second client not launched")
        time.sleep(2)
        lab.logger.event("client2", pid=client2,
                         vmmap=vm(client2, "baseline", lab.run_dir),
                         clients=lab.tmux_ok("list-clients", "-F", "#{client_pid} #{client_tty}"))
        # Re-upload so client 2 receives the image data too.
        lab.send(host, {"cmd": "restore_upload", "id": image_id,
                        "frames": frames, "placement": placement}, timeout=30)
        time.sleep(5)
        lab.snapshot("both_loaded", vmmap=True)
        lab.logger.event("client2", pid=client2,
                         vmmap=vm(client2, "both_loaded", lab.run_dir),
                         clients=lab.tmux_ok("list-clients", "-F", "#{client_pid} #{client_tty}"))
        # Detach client 1; the lab's Ghostty may close, client 2 remains.
        lines = lab.tmux_ok("list-clients", "-F", "#{client_pid} #{client_tty}").splitlines()
        first = None
        for line in lines:
            pid_s, tty = line.split()
            if int(pid_s) == lab.client_pid:
                first = tty
                break
        if first is None and lines:
            first = lines[0].split()[1]
        lab.tmux_ok("detach-client", "-t", first)
        time.sleep(3)
        lab.logger.event("client2", pid=client2,
                         vmmap=vm(client2, "after_client1_detach", lab.run_dir),
                         clients=lab.tmux_ok("list-clients", "-F", "#{client_pid} #{client_tty}"))
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(5)
        lab.logger.event("client2", pid=client2,
                         vmmap=vm(client2, "after_delete", lab.run_dir),
                         clients=lab.tmux_ok("list-clients", "-F", "#{client_pid} #{client_tty}"))
        print(json.dumps({"client2": client2, "image_id": image_id}, indent=1))
    finally:
        if client2:
            try:
                os.kill(client2, 15)
            except OSError:
                pass
        lab.close()
        print("events:", lab.log_path)


def self_tmux():
    return "/Users/ghot/.local/bin/tmux"


if __name__ == "__main__":
    main()
