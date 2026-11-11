#!/usr/bin/env python3
"""P0-D: a controlled host/output stall must skip frames, not slow content."""
import argparse
import json
import os
import signal
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def run_once(stall, round_no):
    lab = Lab("stall-%s-%d-%d" % ("yes" if stall else "no", round_no, int(time.time())),
              "tmux", id_base=9700000 + round_no * 100 + (1 if stall else 0))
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
        files = sorted(FRAMES + "/intro924-30/" + n
                       for n in os.listdir(FRAMES + "/intro924-30")
                       if n.endswith(".png"))
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [files[0], files[40]], "placement": place})
        time.sleep(3)
        lab.snapshot("loaded", vmmap=True)
        lab.cpu_time("play_start")
        lab.send(host, {"cmd": "play", "id": image_id, "frames": files,
                        "fps": 30, "seconds": 3.0, "start_index": 0,
                        "loop": False}, timeout=5)
        if stall:
            time.sleep(0.6)
            t0 = time.monotonic()
            ack = lab.send(host, {"cmd": "stall", "ms": 600}, timeout=5)
            lab.logger.event("stall_begin", wall_s=round(t0 - lab.start_wall, 3),
                             ack=ack)
            lab.logger.event("stall_end", wall_s=round(time.monotonic() - lab.start_wall, 3))
        done = lab.server.wait_play_done(image_id, timeout=15)
        time.sleep(2)
        lab.cpu_time("play_end")
        lab.snapshot("after", vmmap=True)
        lab.logger.event("stall_result", stall=stall, round=round_no, done=done)
        print(json.dumps({"stall": stall, "round": round_no, "done": done},
                         ensure_ascii=False))
    finally:
        lab.close()
        print("events:", lab.log_path)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rounds", type=int, default=1)
    args = parser.parse_args()
    for round_no in range(1, args.rounds + 1):
        run_once(False, round_no)
        run_once(True, round_no)


if __name__ == "__main__":
    main()
