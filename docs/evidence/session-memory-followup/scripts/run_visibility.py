#!/usr/bin/env python3
"""P1: 2-4 visible panes, hidden panes, pane zoom, per-image deletion."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def pane_placement(lab, pane_key, w=924, h=814):
    info = next(p for p in lab.pane_info()
                if (p["window"], p["pane"]) == (pane_key[1], pane_key[2]))
    cols, rows = map(int, info["size"].split("x"))
    return {"p": 1, "cols": max(6, min(30, cols - 2)),
            "rows": max(4, min(16, rows - 2)), "row": 0, "col": 0, "z": 1,
            "w": w, "h": h}


def main():
    lab = Lab("visibility-%d" % int(time.time()), "tmux", id_base=9900000)
    try:
        lab.start()
        # Split the active window into four visible panes.
        for index, direction in ((1, "h"), (2, "v"), (3, "v")):
            script = lab.write_host_launcher("p%d" % index, index)
            target = "main:0.0"
            if index == 3:
                target = "main:0.1"
            lab.tmux_ok("split-window", "-%s" % direction, "-t", target, script)
            time.sleep(0.5)
        time.sleep(2)
        for key, pid in lab.pane_pids().items():
            if key not in lab.host_pids:
                host = lab.server.wait_host(pid, timeout=10)
                if host:
                    lab.host_pids[key] = host.pid
        lab.activate()
        panes = lab.pane_info()
        lab.logger.event("visibility_panes", panes=panes, hosts={
            str(k): v for k, v in lab.host_pids.items()})
        lab.snapshot("base4", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base4_10s")
        ids = {}
        for key in sorted(k for k in lab.host_pids if k[0] == "main" and k[1] == 0):
            image_id = lab.id_base + 100 + key[2]
            ids[key] = image_id
            lab.send(lab.host_pids[key], {"cmd": "upload_anim", "id": image_id,
                                          "frames": [FRAMES + "/intro924-30/000.png",
                                                     FRAMES + "/intro924-30/040.png"],
                                          "placement": pane_placement(lab, key)},
                     timeout=30)
        time.sleep(5)
        lab.snapshot("four_visible", vmmap=True)
        lab.capture_window("four_visible")
        # A fifth image in a hidden window.
        lab.new_window(1)
        hidden_key = ("main", 1, 0)
        hidden_id = lab.id_base + 500
        lab.send(lab.host_pids[hidden_key], {"cmd": "upload_anim", "id": hidden_id,
                                             "frames": [FRAMES + "/intro924-30/000.png",
                                                        FRAMES + "/intro924-30/040.png"]},
                 timeout=30)
        lab.tmux_ok("select-window", "-t", "main:0")
        time.sleep(3)
        lab.snapshot("four_visible_one_hidden", vmmap=True)
        # Zoom and unzoom the first pane; the other three are temporarily not
        # visible, but their images remain in terminal storage.
        lab.tmux_ok("resize-pane", "-Z", "-t", "main:0.0")
        time.sleep(3)
        lab.snapshot("zoomed", vmmap=True)
        lab.capture_window("zoomed")
        lab.tmux_ok("resize-pane", "-Z", "-t", "main:0.0")
        time.sleep(3)
        lab.snapshot("unzoomed", vmmap=True)
        # Delete only the hidden window's image; visible images must remain.
        before = lab.stats(lab.host_pids[hidden_key])
        lab.send(lab.host_pids[hidden_key], {"cmd": "delete_image", "id": hidden_id})
        time.sleep(4)
        lab.snapshot("hidden_deleted", vmmap=True)
        after = lab.stats(lab.host_pids[hidden_key])
        lab.logger.event("visibility_delete", hidden_before=before,
                         hidden_after=after)
        print(json.dumps({"ids": {str(k): v for k, v in ids.items()},
                          "hidden": hidden_id, "panes": panes}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
