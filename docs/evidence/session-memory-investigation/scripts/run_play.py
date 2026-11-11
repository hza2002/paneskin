#!/usr/bin/env python3
"""60-second two-slot playback probe at a requested fps."""
import glob
import json
import sys
import time

sys.path.insert(0, "/tmp/paneskin-session-memory/scripts")
from lab import Lab, FRAMES  # noqa: E402


def main():
    size = sys.argv[1] if len(sys.argv) > 1 else "924"
    fps = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    seconds = int(sys.argv[3]) if len(sys.argv) > 3 else 60
    if size == "924":
        base_id = 7600000
        frame_dir = FRAMES + "/intro924-%d" % fps
        if fps == 30:
            frame_dir = FRAMES + "/intro924-30"
        elif fps == 60:
            frame_dir = FRAMES + "/intro924-60"
    else:
        base_id = 7700000
        frame_dir = FRAMES + "/intro1848-30" if fps == 30 else FRAMES + "/intro1848-60"
    frames = sorted(glob.glob(frame_dir + "/*.png"))
    if not frames:
        raise SystemExit("no frames in %s" % frame_dir)
    name = "play-%s-%dfps-%ds-%d" % (size, fps, seconds, int(time.time()))
    lab = Lab(name, "tmux", id_base=base_id)
    host = None
    try:
        lab.start()
        host = next(iter(lab.host_pids.values()))
        pane = next(p for p in lab.pane_info() if p["window"] == 0 and p["pane"] == 0)
        cols, rows = map(int, pane["size"].split("x"))
        c = max(8, min(50, cols - 2))
        r = max(6, min(22, rows - 2))
        placement = {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}
        lab.snapshot("base", vmmap=True)
        time.sleep(10)
        image_id = base_id + 1
        lab.send(host, {"cmd": "upload_anim", "id": image_id,
                        "frames": [frames[0], frames[len(frames) // 3]],
                        "placement": placement}, timeout=30)
        time.sleep(5)
        lab.snapshot("loaded", vmmap=True)
        lab.send(host, {"cmd": "play", "id": image_id, "frames": frames,
                        "fps": fps, "seconds": seconds, "start_index": 0})
        mid = max(1, min(10, seconds // 2))
        time.sleep(mid)
        lab.snapshot("play_mid", vmmap=False)
        time.sleep(max(1, min(20, seconds - mid)))
        lab.snapshot("play_late", vmmap=False)
        done = lab.server.wait_play_done(image_id, timeout=seconds + 30)
        lab.logger.event("play_done_seen", data=done)
        time.sleep(1)
        lab.snapshot("play_end", vmmap=True)
        lab.send(host, {"cmd": "pause"})
        lab.snapshot("paused", vmmap=False)
        lab.send(host, {"cmd": "remove_placement", "id": image_id, "placement_id": 1})
        time.sleep(3)
        lab.snapshot("placement_removed", vmmap=False)
        lab.send(host, {"cmd": "delete_image", "id": image_id})
        time.sleep(4)
        lab.snapshot("deleted", vmmap=True)
        print("done", json.dumps(done, indent=2)[:1000])
        print("stats", json.dumps(lab.stats(host), indent=2)[:600])
    finally:
        lab.close()
        print("events:", lab.log_path)


if __name__ == "__main__":
    main()
