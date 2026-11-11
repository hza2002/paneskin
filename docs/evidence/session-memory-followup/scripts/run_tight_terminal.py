#!/usr/bin/env python3
"""P0-B terminal comparison: full canvas vs union-bbox tight canvas.

The offline tight frames preserve every frame's content at one fixed origin.
Both variants are placed at 1:1 source pixels in the same cell region; the
tight placement uses X/Y pixel offsets and w/h. Each run uses a new isolated
terminal. This does not claim exact visual equivalence unless the screenshot
comparison also passes.
"""
import argparse
import json
import os
import re
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402

META = {
    "intro": {
        "full": FRAMES + "/intro924-30",
        "tight": FRAMES + "/intro924-30-tight",
        "bbox": (24, 4, 910, 814),
        "size": (924, 814),
        "rep": (0, 40),
    },
    "idle": {
        "full": FRAMES + "/idle924-30",
        "tight": FRAMES + "/idle924-30-tight",
        "bbox": (37, 19, 888, 814),
        "size": (924, 814),
        "rep": (0, 30),
    },
}


def all_frames(path):
    names = sorted(n for n in os.listdir(path) if n.endswith(".png"))
    return [os.path.join(path, n) for n in names]


def placement(lab, clip, variant):
    meta = META[clip]
    pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
    cols, rows = map(int, pane["size"].split("x"))
    c = max(8, min(50, cols - 2))
    r = max(6, min(22, rows - 2))
    if variant == "full":
        return {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1,
                "w": meta["size"][0], "h": meta["size"][1]}
    x0, y0, x1, y1 = meta["bbox"]
    return {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1,
            "x": x0, "y": y0, "w": x1 - x0, "h": y1 - y0}


def run_one(clip, variant, mode, round_no):
    meta = META[clip]
    path = meta[variant]
    files = all_frames(path)
    rep = [files[i] for i in meta["rep"]]
    lab = Lab("tight-%s-%s-%s-r%d-%d" % (clip, variant, mode, round_no, int(time.time())),
              "tmux", id_base=9300000 + round_no * 100)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        place = placement(lab, clip, variant)
        image_id = lab.id_base + 1
        lab.logger.event("tight_variant", clip=clip, variant=variant, mode=mode,
                         round=round_no, placement=place, files=len(files),
                         pinned_hashes=[os.path.basename(p) for p in rep])
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base_10s")
        lab.cpu_time("base_10s")
        lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": rep,
                        "placement": place}, timeout=30)
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)
        shot = lab.capture_window("loaded")
        if mode == "memory":
            time.sleep(5)
            lab.snapshot("plateau", vmmap=True)
            lab.send(host, {"cmd": "delete_image", "id": image_id})
            time.sleep(5)
            lab.snapshot("deleted", vmmap=True)
            lab.capture_window("deleted")
        elif mode == "play":
            lab.cpu_time("play_start")
            lab.send(host, {"cmd": "play", "id": image_id, "frames": files,
                            "fps": 30, "seconds": 60.0, "start_index": 0,
                            "loop": True}, timeout=5)
            time.sleep(5)
            lab.snapshot("play_5s", vmmap=True)
            lab.capture_window("play_5s")
            done = lab.server.wait_play_done(image_id, timeout=90)
            lab.cpu_time("play_end")
            lab.logger.event("play_result", clip=clip, variant=variant,
                             round=round_no, done=done)
            time.sleep(2)
            lab.snapshot("play_end", vmmap=True)
            lab.capture_window("play_end")
            lab.send(host, {"cmd": "delete_image", "id": image_id})
            time.sleep(5)
            lab.snapshot("deleted", vmmap=True)
        else:
            raise ValueError(mode)
        lab.logger.event("tight_run_end", clip=clip, variant=variant, mode=mode,
                         round=round_no, screenshot=shot)
        print(json.dumps({"clip": clip, "variant": variant, "mode": mode,
                          "round": round_no, "image": image_id,
                          "placement": place, "screenshot": shot},
                         ensure_ascii=False))
    finally:
        lab.close()
        print("events:", lab.log_path)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("clip", choices=("intro", "idle"))
    parser.add_argument("variant", choices=("full", "tight"))
    parser.add_argument("mode", choices=("memory", "play"))
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--start-round", type=int, default=1)
    args = parser.parse_args()
    for round_no in range(args.start_round, args.rounds + 1):
        run_one(args.clip, args.variant, args.mode, round_no)


if __name__ == "__main__":
    main()
