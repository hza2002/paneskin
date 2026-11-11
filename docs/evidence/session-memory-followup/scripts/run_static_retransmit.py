#!/usr/bin/env python3
"""P0-C control: retransmit the same static frame at 30 fps (not recommended)."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    lab = Lab("static-retransmit-%d" % int(time.time()), "tmux", id_base=9450000)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        place = {"p": 1, "cols": max(8, min(50, cols - 2)),
                 "rows": max(6, min(22, rows - 2)), "row": 0, "col": 0, "z": 1,
                 "w": 924, "h": 814}
        image_id = lab.id_base + 1
        static = FRAMES + "/static924.png"
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [static, static], "placement": place})
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)
        lab.cpu_time("play_start")
        lab.send(host, {"cmd": "play", "id": image_id,
                        "frames": [static] * 30, "fps": 30,
                        "seconds": 10.0, "start_index": 0, "loop": True},
                 timeout=5)
        done = lab.server.wait_play_done(image_id, timeout=15)
        lab.cpu_time("play_end")
        lab.logger.event("static_retransmit_done", done=done)
        time.sleep(2)
        lab.snapshot("after", vmmap=True)
        lab.capture_window("after")
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(3)
        lab.snapshot("deleted", vmmap=True)
        print(json.dumps({"done": done}, ensure_ascii=False))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
