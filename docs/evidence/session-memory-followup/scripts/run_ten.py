#!/usr/bin/env python3
"""Ten-session persistence probe: 1 visible, 9 hidden.

Retain: hidden sessions keep two slots uploaded with no placement.
Release: hidden sessions delete their image data after upload.
"""
import json
import os
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def placements(pane_cols, pane_rows):
    # Keep all layers inside the pane with a one-cell margin.
    main_c = max(8, min(50, pane_cols - 2))
    main_r = max(6, min(22, pane_rows - 2))
    return {
        "main": {"p": 1, "cols": main_c, "rows": main_r, "row": 0, "col": 0, "z": 1},
        "word": {"p": 2, "cols": max(4, min(20, pane_cols - 2)),
                 "rows": max(2, min(3, pane_rows - 2)),
                 "row": min(main_r + 1, pane_rows - 4), "col": 0, "z": 2},
        "badge": {"p": 3, "cols": 8, "rows": 8,
                  "row": min(main_r + 1, pane_rows - 8), "col": 24, "z": 3},
        "spark": {"p": 4, "cols": 6, "rows": 6,
                  "row": min(main_r + 4, pane_rows - 6), "col": 1, "z": 4},
    }


def load_session(lab, host, image_base, place, geom, tag):
    main = image_base + 1
    word = image_base + 2
    badge = image_base + 3
    spark = image_base + 4
    p = placements(geom["cols"], geom["rows"]) if place else None
    lab.send(host, {"cmd": "upload_anim", "id": main,
                    "frames": [FRAMES + "/components-924/main-full-1.png",
                               FRAMES + "/components-924/main-full-2.png"],
                    "placement": p["main"] if p else None}, timeout=30)
    lab.send(host, {"cmd": "upload_static", "id": word,
                    "path": FRAMES + "/components-924/word-tight.png",
                    "placement": p["word"] if p else None})
    lab.send(host, {"cmd": "upload_static", "id": badge,
                    "path": FRAMES + "/components-924/badge-tight.png",
                    "placement": p["badge"] if p else None})
    lab.send(host, {"cmd": "upload_anim", "id": spark,
                    "frames": [FRAMES + "/components-924/spark-tight-1.png",
                               FRAMES + "/components-924/spark-tight-2.png"],
                    "placement": p["spark"] if p else None})
    lab.logger.event("session_loaded", tag=tag, host=host, image_base=image_base,
                     placed=bool(place))


def main():
    scenario = sys.argv[1] if len(sys.argv) > 1 else "retain"
    lab = Lab("ten-%s-%d" % (scenario, int(time.time())), "tmux", id_base=7500000)
    hosts = {}
    try:
        lab.start()
        hosts[0] = next(iter(lab.host_pids.values()))
        for index in range(1, 10):
            hosts[index] = lab.new_window(index)
        time.sleep(2)
        lab.snapshot("ten_empty", vmmap=True)
        time.sleep(10)

        panes = {p["window"]: p for p in lab.pane_info() if p["pane"] == 0}
        for index in range(10):
            pane = panes[index]
            cols, rows = map(int, pane["size"].split("x"))
            load_session(lab, hosts[index], lab.id_base + index * 100,
                         index == 0, {"cols": cols, "rows": rows}, "w%d" % index)
        time.sleep(5)
        lab.snapshot("ten_loaded_1visible", vmmap=True)

        if scenario == "release":
            for index in range(1, 10):
                for offset in range(1, 5):
                    lab.send(hosts[index], {"cmd": "delete_image",
                                            "id": lab.id_base + index * 100 + offset})
            time.sleep(5)
            lab.snapshot("ten_hidden_released", vmmap=True)
            time.sleep(60)
            lab.snapshot("ten_hidden_released_60s", vmmap=True)
        else:
            time.sleep(60)
            lab.snapshot("ten_hidden_retained_60s", vmmap=True)

        # Switch to window 1: its retained data is still in the terminal and
        # must be placed now; window 0 is hidden and its placement removed.
        if scenario == "retain":
            lab.select_window(1)
            pane = next(p for p in lab.pane_info() if p["window"] == 1 and p["pane"] == 0)
            cols, rows = map(int, pane["size"].split("x"))
            geom = {"cols": cols, "rows": rows}
            p = placements(cols, rows)
            base = lab.id_base + 100
            lab.send(hosts[1], {"cmd": "restore_placement", "id": base + 1,
                                "placement": p["main"]})
            lab.send(hosts[1], {"cmd": "restore_placement", "id": base + 2,
                                "placement": p["word"]})
            lab.send(hosts[1], {"cmd": "restore_placement", "id": base + 3,
                                "placement": p["badge"]})
            lab.send(hosts[1], {"cmd": "restore_placement", "id": base + 4,
                                "placement": p["spark"]})
            lab.send(hosts[0], {"cmd": "remove_placement", "id": lab.id_base + 1,
                                "placement_id": 1})
            lab.send(hosts[0], {"cmd": "remove_placement", "id": lab.id_base + 2,
                                "placement_id": 2})
            lab.send(hosts[0], {"cmd": "remove_placement", "id": lab.id_base + 3,
                                "placement_id": 3})
            lab.send(hosts[0], {"cmd": "remove_placement", "id": lab.id_base + 4,
                                "placement_id": 4})
            time.sleep(5)
            lab.snapshot("ten_switch_to_w1_retained", vmmap=True)

            # Hidden-pane data delete with an existing GPU texture. Window 0 is
            # hidden after the switch; delete its main image from the hidden
            # host and observe whether the terminal releases the texture.
            lab.send(hosts[0], {"cmd": "delete_image", "id": lab.id_base + 1})
            time.sleep(5)
            lab.snapshot("ten_hidden_pane_delete_reached", vmmap=True)

        print("stats", json.dumps(lab.stats(hosts[0]), indent=2)[:800])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
