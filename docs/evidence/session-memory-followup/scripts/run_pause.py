#!/usr/bin/env python3
"""P0-D: pause/resume an intro at early, middle, or late logical time."""
import argparse
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402

PHASE = {"early": 0.25, "mid": 1.40, "late": 2.60}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("phase", choices=tuple(PHASE))
    parser.add_argument("--round", type=int, default=1)
    args = parser.parse_args()
    lab = Lab("pause-%s-%d-%d" % (args.phase, args.round, int(time.time())),
              "tmux", id_base=9600000 + args.round * 100)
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
                       for n in __import__("os").listdir(FRAMES + "/intro924-30")
                       if n.endswith(".png"))
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [files[0], files[40]], "placement": place})
        time.sleep(3)
        lab.snapshot("loaded", vmmap=True)
        lab.cpu_time("play_start")
        lab.send(host, {"cmd": "play", "id": image_id, "frames": files,
                        "fps": 30, "seconds": 3.0, "start_index": 0,
                        "loop": False}, timeout=5)
        time.sleep(PHASE[args.phase])
        t_pause = time.monotonic()
        lab.cpu_time("pause_request")
        ack = lab.send(host, {"cmd": "pause"}, timeout=10)
        lab.logger.event("pause_ack", phase=args.phase, round=args.round,
                         wall_s=round(t_pause - lab.start_wall, 3), ack=ack)
        lab.capture_window("paused")
        # Drain the paused play_done event so the resume wait sees the new one.
        lab.server.wait_play_done(image_id, timeout=0.2)
        lab.quick_snapshot("paused")
        time.sleep(5.0)
        lab.quick_snapshot("hidden_5s")
        next_index = ack.get("next_index", 0)
        remaining = max(0.10, 2.95 - next_index / 30.0)
        lab.cpu_time("resume_request")
        lab.send(host, {"cmd": "play", "id": image_id, "frames": files,
                        "fps": 30, "seconds": remaining,
                        "start_index": next_index, "offset_us": 0.0,
                        "loop": False}, timeout=5)
        lab.logger.event("resume_start", phase=args.phase, round=args.round,
                         next_index=next_index, remaining_s=remaining)
        done = lab.server.wait_play_done(image_id, timeout=10)
        lab.logger.event("resume_done", phase=args.phase, round=args.round,
                         done=done)
        lab.snapshot("resumed", vmmap=True)
        lab.capture_window("resumed")
        print(json.dumps({"phase": args.phase, "round": args.round,
                          "pause_ack": ack, "resume_done": done},
                         ensure_ascii=False))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
