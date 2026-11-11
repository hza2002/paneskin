#!/usr/bin/env python3
"""P0-D: 30 release/restore cycles and a post-cycle idle check."""
import argparse
import json
import os
import statistics
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cycles", type=int, default=30)
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--with-idle", action="store_true", default=True)
    args = parser.parse_args()
    lab = Lab("cycles-release-%d-%d" % (args.round, int(time.time())),
              "tmux", id_base=9800000 + args.round * 100)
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
        frames = [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"]
        idle_files = sorted(FRAMES + "/idle924-30/" + n
                            for n in os.listdir(FRAMES + "/idle924-30")
                            if n.endswith(".png"))
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        lab.cpu_time("pre_load")
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": frames, "placement": place})
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)
        results = []
        for index in range(args.cycles):
            t0 = time.monotonic()
            lab.send(host, {"cmd": "delete_image", "id": image_id})
            time.sleep(0.2)
            lab.send(host, {"cmd": "restore_upload", "id": image_id,
                            "frames": frames, "placement": place}, timeout=30)
            ack = lab.send(host, {"cmd": "stats"})
            results.append({"cycle": index, "restore_ms": (time.monotonic() - t0) * 1000,
                            "stats_play": ack.get("play")})
            lab.logger.event("cycle", cycle=index,
                             restore_ms=round((time.monotonic() - t0) * 1000, 2))
            time.sleep(0.2)
            if (index + 1) % 10 == 0:
                lab.quick_snapshot("cycles_%02d" % (index + 1))
        lab.cpu_time("cycles_end")
        lab.snapshot("cycles_end", vmmap=True)
        time.sleep(60)
        lab.quick_snapshot("plateau_60s")
        lab.snapshot("plateau_end", vmmap=True)
        if args.with_idle:
            lab.cpu_time("post_idle_play_start")
            lab.send(host, {"cmd": "play", "id": image_id,
                            "frames": idle_files, "fps": 30, "seconds": 2.0,
                            "start_index": 0, "loop": False}, timeout=5)
            done = lab.server.wait_play_done(image_id, timeout=10)
            lab.cpu_time("post_idle_play_end")
            lab.logger.event("post_cycle_idle_done", done=done)
            time.sleep(10)
            lab.logger.event("post_cycle_idle_stats", stats=lab.stats(host))
            lab.quick_snapshot("after_idle_10s")
        with open(lab.run_dir + "/cycles.json", "w") as fh:
            json.dump(results, fh, indent=1)
        print(json.dumps({"cycles": args.cycles, "round": args.round,
                          "restore_median_ms": statistics.median(
                              [r["restore_ms"] for r in results]),
                          "restore_max_ms": max(r["restore_ms"] for r in results)},
                         ensure_ascii=False))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
