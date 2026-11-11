#!/usr/bin/env python3
"""Hidden-only release observation: 5 hidden sessions for 5 minutes."""
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    seconds = int(sys.argv[1]) if len(sys.argv) > 1 else 300
    lab = Lab("hidden5-%d" % int(time.time()), "tmux", id_base=8500000)
    hosts = []
    try:
        lab.start()
        hosts.append(next(iter(lab.host_pids.values())))
        for index in range(1, 5):
            hosts.append(lab.new_window(index))
        time.sleep(2)
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        ids = []
        frames = [FRAMES + "/intro924-30/000.png", FRAMES + "/intro924-30/040.png"]
        for index, host in enumerate(hosts):
            image_id = lab.id_base + index * 10 + 1
            ids.append(image_id)
            lab.send(host, {"cmd": "upload_anim", "id": image_id, "frames": frames})
        time.sleep(8)
        lab.snapshot("hidden_loaded", vmmap=True)
        for host, image_id in zip(hosts, ids):
            lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(5)
        lab.snapshot("hidden_released_5s", vmmap=True)
        time.sleep(max(0, seconds - 5))
        lab.snapshot("hidden_released_%ds" % seconds, vmmap=True)
        print(json.dumps({"seconds": seconds, "images": ids}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
