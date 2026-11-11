#!/usr/bin/env python3
"""Direct Ghostty control with KGP replies (q=0), no tmux."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    lab = Lab("direct-%d" % int(time.time()), "direct", id_base=8100000, acks=True)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane_cols = lab.geometry.get("host_cols") or 50
        pane_rows = lab.geometry.get("host_rows") or 22
        c = max(8, min(50, pane_cols - 2))
        r = max(6, min(22, pane_rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        image_id = lab.id_base + 1
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [FRAMES + "/intro924-30/000.png",
                                   FRAMES + "/intro924-30/040.png"],
                        "placement": placement}, timeout=30)
        time.sleep(4)
        lab.snapshot("loaded", vmmap=True)
        lab.send(host, {"cmd": "select", "id": image_id, "slot": 2})
        time.sleep(2)
        lab.snapshot("slot2", vmmap=False)
        lab.send(host, {"cmd": "remove_placement", "id": image_id, "placement_id": 1})
        time.sleep(2)
        lab.snapshot("placement_removed", vmmap=True)
        lab.send(host, {"cmd": "restore_placement", "id": image_id, "placement": placement})
        time.sleep(2)
        lab.snapshot("placement_restored", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(3)
        lab.snapshot("deleted", vmmap=True)
        print("stats", json.dumps(lab.stats(host), indent=2)[:600])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
