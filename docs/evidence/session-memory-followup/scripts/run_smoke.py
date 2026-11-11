#!/usr/bin/env python3
"""Smoke test: load, place, screenshot, play on the real terminal."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    lab = Lab("smoke-%d" % int(time.time()), "tmux", id_base=9100000)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        placement = {"p": 1, "cols": max(8, min(50, cols - 2)),
                     "rows": max(6, min(22, rows - 2)), "row": 0, "col": 0, "z": 1}
        image_id = lab.id_base + 1
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        frames = [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"]
        lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": frames,
                        "placement": placement}, timeout=30)
        time.sleep(3)
        lab.snapshot("loaded", vmmap=True)
        path = lab.capture_window("loaded")
        print("screenshot", path)
        play_frames = [FRAMES + "/intro924-30/%03d.png" % i for i in range(10)]
        lab.send(host, {"cmd": "play", "id": image_id, "frames": play_frames,
                        "fps": 30, "seconds": 1.0, "start_index": 0}, timeout=5)
        done = lab.server.wait_play_done(image_id, timeout=10)
        print("play_done", json.dumps(done, ensure_ascii=False))
        time.sleep(2)
        lab.snapshot("after_play", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(3)
        lab.snapshot("deleted", vmmap=True)
        print("host", host, "image", image_id)
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
