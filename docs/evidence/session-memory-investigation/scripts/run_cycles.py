#!/usr/bin/env python3
"""Hide/restore cycles for retain vs release, with dwell variants."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    strategy = sys.argv[1] if len(sys.argv) > 1 else "retain"
    fast_cycles = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    extended = (len(sys.argv) > 3 and sys.argv[3] == "extended")
    base_id = 7900000 if strategy == "retain" else 8000000
    lab = Lab("cycles-%s-%d" % (strategy, int(time.time())), "tmux", id_base=base_id)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c = max(8, min(50, cols - 2))
        r = max(6, min(22, rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        image_id = base_id + 1
        frames = [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"]
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        if strategy == "retain":
            lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": frames,
                            "placement": placement})
        else:
            lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": frames,
                            "placement": placement})
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)

        results = []

        def cycle(i, dwell, tag):
            t0 = time.monotonic()
            if strategy == "retain":
                lab.send(host, {"cmd": "remove_placement", "id": image_id,
                                "placement_id": 1})
            else:
                lab.send(host, {"cmd": "delete_image", "id": image_id})
            hidden_at = time.monotonic()
            time.sleep(dwell)
            if strategy == "retain":
                ack = lab.send(host, {"cmd": "restore_placement", "id": image_id,
                                      "placement": placement})
            else:
                ack = lab.send(host, {"cmd": "restore_upload", "id": image_id,
                                      "frames": frames, "placement": placement})
            restore_at = time.monotonic()
            results.append({"cycle": i, "tag": tag, "dwell_s": dwell,
                            "hide_ms": (hidden_at - t0) * 1000,
                            "restore_ms": (restore_at - hidden_at) * 1000,
                            "ack_ns": ack.get("t_ns", 0) - int(t0 * 1e9),
                            "placement_id": 1})
            lab.logger.event("cycle", cycle=i, tag=tag, dwell_s=dwell,
                             hide_ms=round((hidden_at - t0) * 1000, 2),
                             restore_ms=round((restore_at - hidden_at) * 1000, 2),
                             host_place_ns=ack.get("place_ns"),
                             host_upload_ns=ack.get("upload_ns"))
            time.sleep(0.2)

        for i in range(fast_cycles):
            cycle(i, 0.3, "fast")
            if (i + 1) % 10 == 0:
                lab.snapshot("fast_%d" % (i + 1), vmmap=(i + 1 == fast_cycles))
        if extended:
            for i in range(3):
                cycle(fast_cycles + i, 5.0, "dwell5")
            lab.snapshot("after_dwell5", vmmap=True)
            for i in range(3):
                cycle(fast_cycles + 3 + i, 30.0, "dwell30")
            lab.snapshot("after_dwell30", vmmap=True)
        lab.snapshot("cycles_end", vmmap=True)
        with open(lab.run_dir + "/cycles.json", "w") as fh:
            json.dump(results, fh, indent=1)
        print("cycle summary", json.dumps({
            "strategy": strategy,
            "fast_median_restore_ms": median([r["restore_ms"] for r in results if r["tag"] == "fast"]),
            "dwell5": [r["restore_ms"] for r in results if r["tag"] == "dwell5"],
            "dwell30": [r["restore_ms"] for r in results if r["tag"] == "dwell30"],
        }, indent=1))
        print("stats", json.dumps(lab.stats(host), indent=2)[:500])
    finally:
        lab.close()
        print("events:", lab.log_path)


def median(values):
    if not values:
        return None
    values = sorted(values)
    return values[len(values) // 2]


if __name__ == "__main__":
    main()
