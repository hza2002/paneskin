#!/usr/bin/env python3
"""P0-C input echo latency under no theme, static, 60 fps intro, and restore."""
import argparse
import json
import os
import sys
import threading
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def placement(lab, w, h):
    pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
    cols, rows = map(int, pane["size"].split("x"))
    return {"p": 1, "cols": max(8, min(50, cols - 2)),
            "rows": max(6, min(22, rows - 2)), "row": 0, "col": 0, "z": 1,
            "w": w, "h": h}


def inject_for(lab, seconds, prefix):
    end = time.monotonic() + seconds
    seq = 0
    errors = []
    while time.monotonic() < end:
        seq += 1
        try:
            lab.inject(0, "%s%05d\n" % (prefix, seq))
        except Exception as exc:
            errors.append(str(exc))
            break
        time.sleep(0.1)
    lab.logger.event("inject_end", count=seq, errors=errors)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("scenario", choices=("baseline", "static", "intro60", "restore"))
    args = parser.parse_args()
    lab = Lab("input-%s-%d" % (args.scenario, int(time.time())), "tmux",
              id_base=9500000 + abs(hash(args.scenario)) % 1000)
    host = None
    injector = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        image_id = lab.id_base + 1
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        if args.scenario == "static":
            place = placement(lab, 924, 814)
            lab.send(host, {"cmd": "upload_static", "id": image_id,
                            "path": FRAMES + "/static924.png", "placement": place})
        elif args.scenario == "intro60":
            place = placement(lab, 924, 814)
            lab.send(host, {"cmd": "upload_anim", "id": image_id,
                            "frames": [FRAMES + "/intro924-60/000.png",
                                       FRAMES + "/intro924-60/040.png"],
                            "placement": place})
        elif args.scenario == "restore":
            place = placement(lab, 924, 814)
            lab.send(host, {"cmd": "upload_anim", "id": image_id,
                            "frames": [FRAMES + "/intro924-30/000.png",
                                       FRAMES + "/intro924-30/040.png"],
                            "placement": place})
        time.sleep(3)
        lab.snapshot("loaded", vmmap=True)
        lab.cpu_time("loaded")
        lab.send(host, {"cmd": "echo", "on": True})
        if args.scenario == "intro60":
            files = sorted(FRAMES + "/intro924-60/" + n
                           for n in os.listdir(FRAMES + "/intro924-60")
                           if n.endswith(".png"))
            lab.send(host, {"cmd": "play", "id": image_id, "frames": files,
                            "fps": 60, "seconds": 10.0, "start_index": 0,
                            "loop": True}, timeout=5)
        if args.scenario == "restore":
            def restore_loop():
                for index in range(20):
                    try:
                        lab.send(host, {"cmd": "delete_image", "id": image_id})
                        time.sleep(0.25)
                        lab.send(host, {"cmd": "restore_upload", "id": image_id,
                                        "frames": [FRAMES + "/intro924-30/000.png",
                                                   FRAMES + "/intro924-30/040.png"],
                                        "placement": place}, timeout=30)
                        time.sleep(0.25)
                    except Exception as exc:
                        lab.logger.event("restore_loop_error", error=str(exc),
                                         index=index)
                        break
                lab.logger.event("restore_loop_done")
            worker = threading.Thread(target=restore_loop, daemon=True)
        else:
            worker = None
        lab.cpu_time("phase_start")
        injector = threading.Thread(target=inject_for, args=(lab, 10.0, "P"),
                                    daemon=True)
        injector.start()
        if worker is not None:
            worker.start()
        injector.join()
        if args.scenario == "intro60":
            done = lab.server.wait_play_done(image_id, timeout=15)
            lab.logger.event("input_play_done", done=done)
        if worker is not None:
            worker.join(timeout=30)
        time.sleep(2)
        lab.cpu_time("phase_end")
        lab.snapshot("after", vmmap=True)
        lab.capture_window("after")
        stats = lab.stats(host)
        lab.logger.event("input_end", scenario=args.scenario, stats=stats)
        print(json.dumps({"scenario": args.scenario, "stats": stats}, ensure_ascii=False))
    finally:
        if injector is not None:
            injector.join(timeout=1)
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
