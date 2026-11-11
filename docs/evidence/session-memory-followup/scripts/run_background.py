#!/usr/bin/env python3
"""Background-retention probe: image data uploaded with no placement.

This is the hidden-session case: terminal stores frames but nothing is drawn.
Measures per-image cost, pool sharing, and the cost of later placement.
"""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def placement(cols=50, rows=22, p=1):
    return {"p": p, "cols": cols, "rows": rows, "row": 0, "col": 0, "z": 1}


def main():
    size = sys.argv[1] if len(sys.argv) > 1 else "924"
    if size == "924":
        base_id = 7300000
        f1, f2 = FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"
        static = FRAMES + "/static924.png"
    else:
        base_id = 7400000
        f1, f2 = FRAMES + "/intro1848-30/000.png", FRAMES + "/intro1848-30/040.png"
        static = FRAMES + "/static1848.png"
    lab = Lab("background-%s-%d" % (size, int(time.time())), "tmux", id_base=base_id)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        lab.snapshot("base", vmmap=True)
        time.sleep(10)

        # One two-frame image uploaded without a placement.
        a = base_id + 1
        lab.send(host, {"cmd": "upload_anim", "id": a, "frames": [f1, f2]})
        time.sleep(5)
        lab.snapshot("anim_upload_only", vmmap=True)
        lab.send(host, {"cmd": "restore_placement", "id": a, "placement": placement(p=1)})
        time.sleep(4)
        lab.snapshot("anim_placed", vmmap=True)
        lab.send(host, {"cmd": "remove_placement", "id": a, "placement_id": 1})
        time.sleep(4)
        lab.snapshot("anim_placement_removed", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": a})
        time.sleep(5)
        lab.snapshot("anim_deleted", vmmap=True)

        # Several hidden images: per-image marginal cost and pool reuse.
        ids = [base_id + 10 + i for i in range(5)]
        for i, image_id in enumerate(ids):
            lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": [f1, f2]})
            time.sleep(3)
            lab.snapshot("hidden_%d" % (i + 1), vmmap=(i in (0, 4)))
        for image_id in ids:
            lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(5)
        lab.snapshot("hidden_deleted", vmmap=True)

        # Static image with no placement.
        s = base_id + 20
        lab.send(host, {"cmd": "upload_static", "id": s, "path": static})
        time.sleep(4)
        lab.snapshot("static_upload_only", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": s})
        time.sleep(4)
        lab.snapshot("static_deleted", vmmap=False)
        print("stats", json.dumps(lab.stats(host), indent=2)[:800])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
