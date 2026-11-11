#!/usr/bin/env python3
"""Memory scaling and lifecycle probe: tiny, 924, 1848, one/two frames."""
import json
import os
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def placement(cols, rows, p=1, row=0, col=0, z=1):
    return {"p": p, "cols": cols, "rows": rows, "row": row, "col": col, "z": z}


def main():
    name = "scale-%d" % int(time.time())
    lab = Lab(name, "tmux", id_base=7100000)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        lab.snapshot("base", vmmap=True)
        time.sleep(5)

        # Tiny images: measure per-image and allocator reuse.
        id1 = lab.id_base + 1
        id2 = lab.id_base + 2
        lab.send(host, {"cmd": "upload_static", "id": id1, "path": FRAMES + "/tiny64.png",
                        "placement": placement(8, 8, p=1)})
        time.sleep(4)
        lab.snapshot("tiny_1", vmmap=True)
        lab.send(host, {"cmd": "upload_static", "id": id2, "path": FRAMES + "/tiny64.png",
                        "placement": placement(8, 8, p=2, row=0, col=10)})
        time.sleep(4)
        lab.snapshot("tiny_2", vmmap=False)
        lab.send(host, {"cmd": "delete_image", "id": id1})
        lab.send(host, {"cmd": "delete_image", "id": id2})
        time.sleep(4)
        lab.snapshot("tiny_deleted", vmmap=False)

        # Two full-size static images, then release one at a time.
        id3 = lab.id_base + 3
        id4 = lab.id_base + 4
        lab.send(host, {"cmd": "upload_static", "id": id3, "path": FRAMES + "/static924.png",
                        "placement": placement(100, 40, p=3)})
        time.sleep(5)
        lab.snapshot("static924_1", vmmap=True)
        lab.send(host, {"cmd": "upload_static", "id": id4, "path": FRAMES + "/intro924-30/040.png",
                        "placement": placement(100, 40, p=4, z=2)})
        time.sleep(5)
        lab.snapshot("static924_2", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": id3})
        time.sleep(4)
        lab.snapshot("static924_del1", vmmap=False)
        lab.send(host, {"cmd": "delete_image", "id": id4})
        time.sleep(4)
        lab.snapshot("static924_del2", vmmap=False)

        # Two-slot animation: append one extra frame, then update without growth.
        id5 = lab.id_base + 5
        lab.send(host, {"cmd": "upload_anim", "id": id5,
                        "frames": [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"],
                        "placement": placement(100, 40, p=5)})
        time.sleep(5)
        lab.snapshot("anim924_2slots", vmmap=True)
        for i in range(60):
            slot = 1 if i % 2 else 2
            path = FRAMES + "/intro924-30/%03d.png" % ((i * 3) % 89)
            lab.send(host, {"cmd": "update", "id": id5, "slot": slot, "path": path})
        time.sleep(3)
        lab.snapshot("anim924_after_60_updates", vmmap=True)
        lab.send(host, {"cmd": "remove_placement", "id": id5, "placement_id": 5})
        time.sleep(4)
        lab.snapshot("anim924_placement_removed", vmmap=True)
        lab.send(host, {"cmd": "restore_placement", "id": id5,
                        "placement": placement(100, 40, p=5)})
        time.sleep(4)
        lab.snapshot("anim924_placement_restored", vmmap=False)
        lab.send(host, {"cmd": "delete_image", "id": id5})
        time.sleep(4)
        lab.snapshot("anim924_deleted", vmmap=True)

        # 1848 static and two-slot animation, same placement region.
        id6 = lab.id_base + 6
        lab.send(host, {"cmd": "upload_static", "id": id6, "path": FRAMES + "/static1848.png",
                        "placement": placement(100, 40, p=6)})
        time.sleep(5)
        lab.snapshot("static1848", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": id6})
        time.sleep(4)
        lab.snapshot("static1848_deleted", vmmap=False)

        id7 = lab.id_base + 7
        lab.send(host, {"cmd": "upload_anim", "id": id7,
                        "frames": [FRAMES + "/intro1848-30/000.png", FRAMES + "/intro1848-30/040.png"],
                        "placement": placement(100, 40, p=7)})
        time.sleep(5)
        lab.snapshot("anim1848_2slots", vmmap=True)
        for i in range(30):
            slot = 1 if i % 2 else 2
            path = FRAMES + "/intro1848-30/%03d.png" % ((i * 3) % 89)
            lab.send(host, {"cmd": "update", "id": id7, "slot": slot, "path": path})
        time.sleep(3)
        lab.snapshot("anim1848_after_30_updates", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": id7})
        time.sleep(4)
        lab.snapshot("anim1848_deleted", vmmap=True)
        print("stats", json.dumps(lab.stats(host), indent=2)[:1000])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
