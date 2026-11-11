#!/usr/bin/env python3
"""P0-C: authored idle timeline, static hold, CPU and input echo.

Cycle: 8 s = 6 s static hold + 2 s motion. Motion sends authored frames 1..59
at 30 fps; the static frame (0) is not re-uploaded. The last motion frame is
held during the quiet interval, so this is an authored idle approximation for
memory/CPU, not a pixel-identical static hold.
"""
import argparse
import json
import os
import sys
import threading
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES, mono_ns  # noqa: E402

META = {
    "full": {"dir": FRAMES + "/idle924-30", "bbox": None, "size": (924, 814)},
    "tight": {"dir": FRAMES + "/idle924-30-tight", "bbox": (37, 19, 888, 814),
              "size": (851, 795)},
}


def placement(lab, variant):
    meta = META[variant]
    pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
    cols, rows = map(int, pane["size"].split("x"))
    c = max(8, min(50, cols - 2))
    r = max(6, min(22, rows - 2))
    base = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
    if meta["bbox"] is None:
        base.update({"w": meta["size"][0], "h": meta["size"][1]})
    else:
        x0, y0, x1, y1 = meta["bbox"]
        base.update({"x": x0, "y": y0, "w": x1 - x0, "h": y1 - y0})
    return base


def marker_thread(lab, window, seconds, prefix):
    end = time.monotonic() + seconds
    seq = 0
    while time.monotonic() < end:
        seq += 1
        lab.inject(window, "%s%05d\n" % (prefix, seq))
        time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("variant", choices=("full", "tight"))
    parser.add_argument("--seconds", type=float, default=300.0)
    parser.add_argument("--inject-seconds", type=float, default=24.0)
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--cycles-after", type=int, default=0)
    args = parser.parse_args()
    meta = META[args.variant]
    files = sorted(os.path.join(meta["dir"], n) for n in os.listdir(meta["dir"])
                   if n.endswith(".png"))
    lab = Lab("idle-%s-%d-%d" % (args.variant, args.round, int(time.time())),
              "tmux", id_base=9400000 + args.round * 100)
    host = None
    injector = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        place = placement(lab, args.variant)
        image_id = lab.id_base + 1
        lab.logger.event("idle_setup", variant=args.variant, placement=place,
                         frames=len(files), seconds=args.seconds)
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        lab.send(host, {"cmd": "upload_anim3", "id": image_id,
                        "frames": [files[0], files[1]], "placement": place},
                 timeout=30)
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)
        lab.capture_window("loaded")
        lab.send(host, {"cmd": "echo", "on": True})
        if args.inject_seconds > 0:
            injector = threading.Thread(target=marker_thread,
                                        args=(lab, 0, args.inject_seconds, "P"),
                                        daemon=True)
            injector.start()
        cycle = 0
        started = time.monotonic()
        next_snapshot = started + 30
        while time.monotonic() - started < args.seconds:
            cycle += 1
            cycle_t0 = time.monotonic()
            lab.cpu_time("cycle_%03d_start" % cycle)
            lab.logger.event("idle_cycle_start", cycle=cycle, t_cycle_ns=mono_ns())
            lab.send(host, {"cmd": "play", "id": image_id, "frames": files[1:],
                            "fps": 30, "seconds": 2.0, "start_index": 0,
                            "loop": False}, timeout=5)
            done = lab.server.wait_play_done(image_id, timeout=10)
            select_ack = lab.send(host, {"cmd": "select", "id": image_id, "slot": 3})
            play_end = time.monotonic()
            lab.cpu_time("cycle_%03d_motion_end" % cycle)
            lab.logger.event("idle_play_done", cycle=cycle, done=done,
                             play_s=round(play_end - cycle_t0, 3),
                             select_ack=select_ack)
            sleep_for = 8.0 - (play_end - cycle_t0)
            if sleep_for > 0:
                time.sleep(sleep_for)
            lab.cpu_time("cycle_%03d_end" % cycle)
            lab.logger.event("idle_cycle_end", cycle=cycle,
                             cycle_s=round(time.monotonic() - cycle_t0, 3))
            if time.monotonic() >= next_snapshot:
                lab.quick_snapshot("idle_%03ds" % int(time.monotonic() - started))
                next_snapshot += 30
        if injector is not None:
            injector.join(timeout=5)
        lab.snapshot("idle_before_recovery", vmmap=True)
        if args.cycles_after > 0:
            lab.logger.event("post_idle_recovery_start", cycles=args.cycles_after)
            for index in range(args.cycles_after):
                lab.send(host, {"cmd": "delete_image", "id": image_id})
                time.sleep(0.3)
                lab.send(host, {"cmd": "upload_anim3", "id": image_id,
                                "frames": [files[0], files[1]], "placement": place},
                         timeout=30)
                time.sleep(0.3)
                lab.logger.event("post_idle_recovery_cycle", cycle=index + 1)
            lab.quick_snapshot("post_idle_recovery")
            # Two further authored cycles check for queued uploads/timers.
            for extra in range(2):
                cycle += 1
                t0 = time.monotonic()
                lab.cpu_time("post_cycle_%03d_start" % extra)
                lab.send(host, {"cmd": "play", "id": image_id, "frames": files[1:],
                                "fps": 30, "seconds": 2.0, "start_index": 0,
                                "loop": False}, timeout=5)
                done = lab.server.wait_play_done(image_id, timeout=10)
                lab.send(host, {"cmd": "select", "id": image_id, "slot": 3})
                lab.cpu_time("post_cycle_%03d_motion_end" % extra)
                lab.logger.event("post_idle_play_done", extra=extra, done=done,
                                 play_s=round(time.monotonic() - t0, 3))
                sleep_for = 8.0 - (time.monotonic() - t0)
                if sleep_for > 0:
                    time.sleep(sleep_for)
            lab.quick_snapshot("post_idle_two_cycles")
        lab.snapshot("idle_end", vmmap=True)
        lab.capture_window("idle_end")
        stats = lab.stats(host)
        lab.logger.event("idle_stats", stats=stats)
        print(json.dumps({"variant": args.variant, "round": args.round,
                          "cycles": cycle, "seconds": args.seconds,
                          "frames": len(files), "stats": stats},
                         ensure_ascii=False))
    finally:
        if injector is not None:
            injector.join(timeout=1)
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
