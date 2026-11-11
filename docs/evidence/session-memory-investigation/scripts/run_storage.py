#!/usr/bin/env python3
"""Clean single-instance frame-storage probe for one source size.

Fresh Ghostty/tmux per invocation. One two-frame animation, slot selections,
placement removal, data deletion. Records RAM, GPU regions, open files and
Ghostty cache directory sizes.
"""
import json
import os
import subprocess
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402

CACHE_DIRS = [
    "/Users/ghot/Library/Caches/com.mitchellh.ghostty",
    "/Users/ghot/Library/Application Support/com.mitchellh.ghostty",
]


def disk_evidence(pid):
    out = {"cache_dirs": {}}
    for path in CACHE_DIRS:
        res = subprocess.run(["du", "-sk", path], capture_output=True, text=True)
        if res.returncode == 0:
            out["cache_dirs"][path] = int(res.stdout.split()[0]) * 1024
    res = subprocess.run(["lsof", "-p", str(pid)], capture_output=True, text=True)
    files = []
    for line in res.stdout.splitlines()[1:]:
        parts = line.split(None, 8)
        if len(parts) < 9:
            continue
        name = parts[8]
        if any(token in name for token in ("ghostty", "kitty", "image", ".png", ".bin")):
            if name.startswith("/System") or name.startswith("/Applications"):
                continue
            try:
                size = os.path.getsize(name.split(" (")[0])
            except OSError:
                size = None
            files.append({"path": name, "size": size})
    out["lsof_matches"] = files[:50]
    return out


def placement(cols=50, rows=22, p=1):
    return {"p": p, "cols": cols, "rows": rows, "row": 0, "col": 0, "z": 1}


def main():
    size = sys.argv[1] if len(sys.argv) > 1 else "924"
    if size == "924":
        bounds = (7100000, FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png",
                  FRAMES + "/static924.png")
    else:
        bounds = (7200000, FRAMES + "/intro1848-30/000.png", FRAMES + "/intro1848-30/040.png",
                  FRAMES + "/static1848.png")
    base_id, frame1, frame2, static = bounds
    lab = Lab("storage-%s-%d" % (size, int(time.time())), "tmux", id_base=base_id)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        lab.snapshot("base", vmmap=True)
        lab.logger.event("disk", label="base", data=disk_evidence(lab.ghostty_pid))
        time.sleep(10)

        anim_id = base_id + 1
        lab.send(host, {"cmd": "upload_anim", "id": anim_id, "frames": [frame1, frame2],
                        "placement": placement(p=1)})
        time.sleep(8)
        lab.snapshot("anim_2slots_1_selected", vmmap=True)
        lab.logger.event("disk", label="anim_2slots_1_selected",
                         data=disk_evidence(lab.ghostty_pid))
        lab.send(host, {"cmd": "select", "id": anim_id, "slot": 2})
        time.sleep(3)
        lab.snapshot("anim_slot2_selected", vmmap=True)
        lab.send(host, {"cmd": "select", "id": anim_id, "slot": 1})
        time.sleep(3)
        lab.snapshot("anim_slot1_selected", vmmap=True)
        lab.send(host, {"cmd": "remove_placement", "id": anim_id, "placement_id": 1})
        time.sleep(3)
        lab.snapshot("anim_placement_removed", vmmap=True)
        lab.send(host, {"cmd": "restore_placement", "id": anim_id, "placement": placement(p=1)})
        time.sleep(3)
        lab.snapshot("anim_placement_restored", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": anim_id})
        time.sleep(5)
        lab.snapshot("anim_deleted", vmmap=True)
        lab.logger.event("disk", label="anim_deleted", data=disk_evidence(lab.ghostty_pid))

        static_id = base_id + 2
        lab.send(host, {"cmd": "upload_static", "id": static_id, "path": static,
                        "placement": placement(p=2)})
        time.sleep(5)
        lab.snapshot("static", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": static_id})
        time.sleep(5)
        lab.snapshot("static_deleted", vmmap=True)
        print("stats", json.dumps(lab.stats(host), indent=2)[:800])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
