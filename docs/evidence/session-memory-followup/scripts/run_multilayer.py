#!/usr/bin/env python3
"""Terminal comparison: full transparent canvases vs tight component bounds.

Same visual components, same pane. Full variant places three 924x814 canvases;
tight variant places cropped 600x457 / 375x64 / 160x126 sources at mapped cell
offsets. Source content and placement region are kept as close as possible.
"""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402

# Content bboxes inside the 924x814 component canvases.
BOX = {
    "main": (162, 160, 762, 617),
    "word": (272, 690, 647, 754),
    "badge": (740, 97, 900, 223),
}


def cell_aspect(lab):
    g = lab.geometry or {}
    try:
        w = g["window_points"]["Width"] * 2
        h = g["window_points"]["Height"] * 2
        cols = g["client_cols"]
        rows = g["client_rows"]
        return (w / cols) / (h / rows)
    except (KeyError, TypeError, ZeroDivisionError):
        return 0.46


def mapped_tight(lab, c_full, r_full):
    aspect = cell_aspect(lab)
    out = {}
    for name, (x0, y0, x1, y1) in BOX.items():
        w_px, h_px = x1 - x0, y1 - y0
        out[name] = {
            "p": {"main": 1, "word": 2, "badge": 3}[name],
            "cols": max(1, round(w_px * c_full / 924)),
            "rows": max(1, round(h_px * c_full / 924 * aspect)),
            "col": round(x0 * c_full / 924),
            "row": round(y0 * c_full / 924 * aspect),
            "z": {"main": 1, "word": 2, "badge": 3}[name],
        }
    return out, aspect


def main():
    variant = sys.argv[1] if len(sys.argv) > 1 else "full"
    base_id = 8200000 if variant == "full" else 8300000
    lab = Lab("multilayer-%s-%d" % (variant, int(time.time())), "tmux", id_base=base_id)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c_full = max(8, min(50, cols - 2))
        r_full = max(6, min(22, rows - 2))
        tight, aspect = mapped_tight(lab, c_full, r_full)
        lab.logger.event("multilayer_geometry", variant=variant, pane=(cols, rows),
                         c_full=c_full, r_full=r_full, cell_aspect=round(aspect, 4),
                         tight=tight)
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        ids = {name: base_id + i for i, name in enumerate(("main", "word", "badge"), 1)}
        if variant == "full":
            main_p = {"p": 1, "cols": c_full, "rows": r_full, "row": 0, "col": 0, "z": 1}
            lab.send(host, {"cmd": "upload_anim", "id": ids["main"],
                            "frames": [FRAMES + "/components-924/main-full-1.png",
                                       FRAMES + "/components-924/main-full-2.png"],
                            "placement": main_p}, timeout=30)
            lab.send(host, {"cmd": "upload_static", "id": ids["word"],
                            "path": FRAMES + "/components-924/word-full.png",
                            "placement": {"p": 2, "cols": c_full, "rows": r_full,
                                          "row": 0, "col": 0, "z": 2}})
            lab.send(host, {"cmd": "upload_static", "id": ids["badge"],
                            "path": FRAMES + "/components-924/badge-full.png",
                            "placement": {"p": 3, "cols": c_full, "rows": r_full,
                                          "row": 0, "col": 0, "z": 3}})
        else:
            lab.send(host, {"cmd": "upload_anim", "id": ids["main"],
                            "frames": [FRAMES + "/components-924/main-tight-1.png",
                                       FRAMES + "/components-924/main-tight-2.png"],
                            "placement": tight["main"]}, timeout=30)
            lab.send(host, {"cmd": "upload_static", "id": ids["word"],
                            "path": FRAMES + "/components-924/word-tight.png",
                            "placement": tight["word"]})
            lab.send(host, {"cmd": "upload_static", "id": ids["badge"],
                            "path": FRAMES + "/components-924/badge-tight.png",
                            "placement": tight["badge"]})
        time.sleep(8)
        lab.snapshot(variant + "_loaded", vmmap=True)
        for name, image_id in ids.items():
            lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(5)
        lab.snapshot(variant + "_deleted", vmmap=True)
        print(json.dumps({"variant": variant, "ids": ids, "geometry": {
            "c_full": c_full, "r_full": r_full, "cell_aspect": aspect,
            "tight": tight}}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
