#!/usr/bin/env python3
"""Ten sessions each made visible once, then 9 hidden.

Measures retained GPU textures for hidden sessions and what data deletion
actually frees. Retain: hidden data and placement removed, texture expected to
remain. Release: hidden data deleted from hidden panes.
"""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab  # noqa: E402
from run_ten import load_session  # noqa: E402


def main():
    scenario = sys.argv[1] if len(sys.argv) > 1 else "retain"
    lab = Lab("ten-seen-%s-%d" % (scenario, int(time.time())), "tmux", id_base=7800000)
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
            lab.select_window(index)
            pane = panes[index]
            cols, rows = map(int, pane["size"].split("x"))
            load_session(lab, hosts[index], lab.id_base + index * 100,
                         True, {"cols": cols, "rows": rows}, "w%d" % index)
            time.sleep(1)
        lab.select_window(0)
        # Hide windows 1-9 but keep their image data.
        for index in range(1, 10):
            base = lab.id_base + index * 100
            for offset, pid in ((1, 1), (2, 2), (3, 3), (4, 4)):
                lab.send(hosts[index], {"cmd": "remove_placement",
                                        "id": base + offset, "placement_id": pid})
        time.sleep(5)
        lab.snapshot("all_seen_hidden_retained", vmmap=True)

        if scenario == "release":
            for index in range(1, 10):
                base = lab.id_base + index * 100
                for offset in range(1, 5):
                    lab.send(hosts[index], {"cmd": "delete_image", "id": base + offset})
            time.sleep(5)
            lab.snapshot("all_seen_hidden_released", vmmap=True)
            time.sleep(60)
            lab.snapshot("all_seen_hidden_released_60s", vmmap=True)
        else:
            time.sleep(60)
            lab.snapshot("all_seen_hidden_retained_60s", vmmap=True)
        print("stats", json.dumps(lab.stats(hosts[0]), indent=2)[:500])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
