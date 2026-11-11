#!/usr/bin/env python3
"""Five-minute visible 924 playback plus one hidden released session."""
import glob
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    seconds = int(sys.argv[1]) if len(sys.argv) > 1 else 300
    frames = sorted(glob.glob(FRAMES + "/intro924-30/*.png"))
    lab = Lab("play5-%d" % int(time.time()), "tmux", id_base=8400000)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        host_hidden = lab.new_window(1)
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c = max(8, min(50, cols - 2))
        r = max(6, min(22, rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        visible_id = lab.id_base + 1
        lab.send(host, {"cmd": "upload_anim", "id": visible_id,
                        "frames": [frames[0], frames[len(frames) // 3]],
                        "placement": placement}, timeout=30)
        hidden_id = lab.id_base + 101
        lab.send(host_hidden, {"cmd": "upload_anim", "id": hidden_id,
                               "frames": [frames[0], frames[len(frames) // 3]]}, timeout=30)
        lab.send(host_hidden, {"cmd": "delete_image", "id": hidden_id})
        lab.logger.event("hidden_released", host=host_hidden, id=hidden_id)
        time.sleep(5)
        lab.snapshot("loaded_and_hidden_released", vmmap=True)
        lab.send(host, {"cmd": "play", "id": visible_id, "frames": frames,
                        "fps": 30, "seconds": seconds, "start_index": 0})
        time.sleep(60)
        lab.snapshot("play_60s", vmmap=False)
        remaining = seconds - 60
        while remaining > 0:
            step = min(60, remaining)
            time.sleep(step)
            remaining -= step
            lab.snapshot("play_%ds" % (seconds - remaining), vmmap=False)
        done = lab.server.wait_play_done(visible_id, timeout=60)
        lab.logger.event("play_done_seen", data=done)
        time.sleep(2)
        lab.snapshot("play_end", vmmap=True)
        lab.send(host, {"cmd": "delete_image", "id": visible_id})
        time.sleep(5)
        lab.snapshot("visible_deleted", vmmap=True)
        hidden_frames = 0
        for path in glob.glob(lab.run_dir + "/host-*.jsonl"):
            if "w1" in path:
                for line in open(path):
                    if '"ev":"frame"' in line:
                        hidden_frames += 1
        lab.logger.event("hidden_frame_count", count=hidden_frames)
        print(json.dumps({"seconds": seconds, "done": done,
                          "hidden_frame_count": hidden_frames}, indent=1))
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
