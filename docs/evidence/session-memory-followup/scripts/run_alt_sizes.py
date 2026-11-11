#!/usr/bin/env python3
"""P0-A extension: alternate 924 and 1848 on-demand sessions in one terminal."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES  # noqa: E402


def placement(lab, window, w, h):
    out = lab.tmux_ok("display", "-p", "-t", "main:%d" % window,
                      "#{pane_width}\t#{pane_height}")
    cols, rows = map(int, out.split("\t"))
    return {"p": 1, "cols": max(8, min(50, cols - 2)),
            "rows": max(6, min(22, rows - 2)), "row": 0, "col": 0, "z": 1,
            "w": w, "h": h}


def frames_for(res):
    base = FRAMES + ("/intro1848-30" if res == "1848" else "/intro924-30")
    return [base + "/000.png", base + "/040.png"]


def main():
    lab = Lab("alt-sizes-%d" % int(time.time()), "tmux", id_base=9250000)
    host_by_window = {}
    loaded = {}
    current = None
    try:
        lab.start()
        host_by_window[0] = next(iter(lab.host_pids.values()))
        for index in range(1, 10):
            lab.new_window(index)
            host_by_window[index] = lab.host_pids[("main", index, 0)]
        time.sleep(2)
        lab.activate()
        lab.snapshot("base10", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base10_10s")
        size_by_window = {i: ("924" if i % 2 == 0 else "1848") for i in range(10)}
        for lap in range(3):
            for index in range(10):
                res = size_by_window[index]
                w, h = (1848, 1628) if res == "1848" else (924, 814)
                place = placement(lab, index, w, h)
                if current is not None and current in loaded:
                    lab.send(host_by_window[current],
                             {"cmd": "delete_image", "id": loaded[current]})
                    loaded.pop(current, None)
                    lab.logger.event("alt_delete", window=current,
                                     counts={"loaded": dict(loaded)})
                lab.tmux_ok("select-window", "-t", "main:%d" % index)
                image_id = lab.id_base + 1000 + index
                lab.send(host_by_window[index],
                         {"cmd": "upload_anim", "id": image_id,
                          "frames": frames_for(res), "placement": place},
                         timeout=30)
                loaded[index] = image_id
                current = index
                lab.logger.event("alt_switch", lap=lap, window=index,
                                 resolution=res, id=image_id,
                                 loaded=dict(loaded))
                lab.quick_snapshot("alt_l%d_w%d_%s" % (lap, index, res))
                if index == 9:
                    lab.snapshot("alt_after_lap%d" % lap, vmmap=True)
                time.sleep(0.3)
        lab.snapshot("alt_plateau_start", vmmap=True)
        for tick in range(6):
            time.sleep(10)
            lab.quick_snapshot("alt_plateau_%02ds" % ((tick + 1) * 10))
        lab.snapshot("alt_plateau_end", vmmap=True)
        lab.capture_window("alt_plateau")
        print(json.dumps({"loaded": loaded, "current": current}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
