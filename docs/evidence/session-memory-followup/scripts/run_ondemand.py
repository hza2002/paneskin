#!/usr/bin/env python3
"""P0-A: ten-session on-demand image lifecycle in one dedicated terminal.

Modes:
  immediate : delete the hidden session's image before showing the next one.
  overlap   : show the next window first, then delete old and upload new in
              parallel; record the short overlap.
  retain5   : keep a hidden image for five seconds; cancel on quick return.

Each round launches a new dedicated Ghostty + tmux server + ten hosts. The
terminal starts with no images. The controller records every switch, upload,
delete, pending cleanup, footprint, and process sample.
"""
import argparse
import json
import os
import sys
import threading
import time

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
from lab import Lab, FRAMES, mono_ns  # noqa: E402


def frame_paths(res):
    if res == "1848":
        base = FRAMES + "/intro1848-30"
    else:
        base = FRAMES + "/intro924-30"
    return [base + "/000.png", base + "/040.png"]


def placement_for(lab, window):
    out = lab.tmux_ok("display", "-p", "-t", "main:%d" % window,
                      "#{pane_width}\t#{pane_height}")
    cols, rows = map(int, out.split("\t"))
    c = max(8, min(50, cols - 2))
    r = max(6, min(22, rows - 2))
    return {"p": 1, "cols": c, "rows": r, "row": 0, "col": 0, "z": 1}


class Shared:
    def __init__(self, lab):
        self.lab = lab
        self.lock = threading.Lock()
        self.loaded = {}          # window -> image id
        self.pending = {}         # window -> due monotonic
        self.active = set()
        self.inflight = set()
        self.max_active = 0
        self.uploads = 0
        self.deletes = 0
        self.unfinished = 0

    def begin_transfer(self, image_id):
        with self.lock:
            self.inflight.add(image_id)
            self.max_active = max(self.max_active, len(self.active | self.inflight))

    def end_transfer(self, image_id):
        with self.lock:
            self.inflight.discard(image_id)

    def add(self, window, image_id):
        with self.lock:
            self.loaded[window] = image_id
            self.active.add(image_id)
            self.max_active = max(self.max_active, len(self.active | self.inflight))
            self.uploads += 1

    def remove(self, window, image_id):
        with self.lock:
            if self.loaded.get(window) == image_id:
                self.loaded.pop(window, None)
            self.active.discard(image_id)
            self.deletes += 1

    def snapshot_counts(self):
        with self.lock:
            return {"loaded": dict(self.loaded), "active_count": len(self.active),
                    "inflight_count": len(self.inflight),
                    "max_active": self.max_active, "pending": len(self.pending),
                    "uploads": self.uploads, "deletes": self.deletes}


class Retention(threading.Thread):
    def __init__(self, shared, delay):
        super().__init__(daemon=True)
        self.shared = shared
        self.delay = delay
        self.stop_flag = False
        self.cond = threading.Condition()

    def schedule(self, window):
        with self.shared.lock:
            self.shared.pending[window] = time.monotonic() + self.delay
        with self.cond:
            self.cond.notify_all()

    def cancel(self, window):
        with self.shared.lock:
            self.shared.pending.pop(window, None)

    def run(self):
        while not self.stop_flag:
            with self.cond:
                self.cond.wait(0.05)
            now = time.monotonic()
            due = []
            with self.shared.lock:
                for window, when in list(self.shared.pending.items()):
                    if when <= now:
                        due.append(window)
                for window in due:
                    self.shared.pending.pop(window, None)
            for window in due:
                image_id = None
                with self.shared.lock:
                    image_id = self.shared.loaded.get(window)
                if image_id is None:
                    continue
                host = self.shared.lab.host_pids[("main", window, 0)]
                t0 = mono_ns()
                try:
                    self.shared.lab.pause(host)
                    self.shared.lab.send(host, {"cmd": "delete_image", "id": image_id})
                    self.shared.remove(window, image_id)
                    self.shared.lab.logger.event(
                        "retained_delete", window=window, id=image_id,
                        scheduled_delay_s=self.delay, latency_ns=mono_ns() - t0,
                        counts=self.shared.snapshot_counts())
                except Exception as exc:
                    self.shared.lab.logger.event("retained_delete_failed",
                                                 window=window, error=str(exc))
            time.sleep(0.02)

    def stop(self):
        self.stop_flag = True


def upload(shared, window, host, image_id, frames):
    placement = placement_for(shared.lab, window)
    t0 = mono_ns()
    ack = shared.lab.send(host, {"cmd": "upload_anim", "id": image_id,
                                 "frames": frames, "placement": placement},
                          timeout=30)
    shared.add(window, image_id)
    shared.lab.logger.event("resource_create", window=window, id=image_id,
                            latency_ns=mono_ns() - t0, png_bytes=ack.get("png_bytes"),
                            counts=shared.snapshot_counts())
    return mono_ns() - t0


def delete(shared, window, host, image_id):
    t0 = mono_ns()
    shared.lab.pause(host)
    shared.lab.send(host, {"cmd": "delete_image", "id": image_id})
    shared.remove(window, image_id)
    shared.lab.logger.event("resource_delete", window=window, id=image_id,
                            latency_ns=mono_ns() - t0,
                            counts=shared.snapshot_counts())
    return mono_ns() - t0


def switch_to(shared, window, mode, lap, index, retention=None, frames=None):
    lab = shared.lab
    previous = shared.current if hasattr(shared, "current") else None
    if mode == "immediate" and previous is not None and previous in shared.loaded:
        # The old image is paused and deleted while its pane is still visible,
        # before the next session is shown.
        delete(shared, previous, lab.host_pids[("main", previous, 0)],
               shared.loaded[previous])
    t_select0 = mono_ns()
    lab.tmux_ok("select-window", "-t", "main:%d" % window)
    t_selected = mono_ns()
    lab.logger.event("switch", mode=mode, lap=lap, index=index, window=window,
                     previous=previous, t_select_ns=t_selected - t_select0,
                     counts=shared.snapshot_counts())
    if mode == "immediate":
        upload(shared, window, lab.host_pids[("main", window, 0)],
               lab.id_base + 1000 + window, frames)
    elif mode == "overlap":
        tasks = []
        if previous is not None and previous in shared.loaded:
            tasks.append(("delete", previous, shared.loaded[previous]))
        target_id = lab.id_base + 1000 + window
        tasks.append(("upload", window, target_id))
        results = {}
        threads = []

        def work(kind, win, ident):
            host = lab.host_pids[("main", win, 0)]
            shared.begin_transfer(ident)
            t0 = mono_ns()
            try:
                if kind == "delete":
                    delete(shared, win, host, ident)
                else:
                    upload(shared, win, host, ident, frames)
            finally:
                shared.end_transfer(ident)
            results[kind] = mono_ns() - t0

        for kind, win, ident in tasks:
            thread = threading.Thread(target=work, args=(kind, win, ident))
            threads.append(thread)
            thread.start()
        for thread in threads:
            thread.join()
        lab.logger.event("overlap_complete", lap=lap, index=index, window=window,
                         previous=previous, results=results,
                         counts=shared.snapshot_counts())
    elif mode == "retain5":
        if previous is not None and previous in shared.loaded:
            retention.schedule(previous)
        if window in retention.shared.pending:
            retention.cancel(window)
        if window in shared.loaded:
            lab.logger.event("retained_show", window=window, id=shared.loaded[window],
                             counts=shared.snapshot_counts())
        else:
            upload(shared, window, lab.host_pids[("main", window, 0)],
                   lab.id_base + 1000 + window, frames)
    else:
        raise ValueError(mode)
    shared.current = window
    lab.quick_snapshot("%s_lap%d_%02d_w%d" % (mode, lap, index, window))
    lab.logger.event("switch_done", mode=mode, lap=lap, index=index, window=window,
                     counts=shared.snapshot_counts(),
                     window_order=lab.window_order())


def run_round(mode, resolution, round_no, rounds, dwell, lab_name):
    lab = Lab("ondemand-%s-%s-r%d-%d" % (mode, resolution, round_no, int(time.time())),
              "tmux", id_base=9200000 + round_no * 1000)
    shared = Shared(lab)
    retention = Retention(shared, 5.0)
    frames = frame_paths(resolution)
    try:
        lab.start()
        for index in range(1, 10):
            lab.new_window(index)
        time.sleep(2)
        lab.activate()
        lab.snapshot("base10", vmmap=True)
        time.sleep(10)
        lab.quick_snapshot("base10_10s")
        lab.logger.event("baseline_counts", counts=shared.snapshot_counts(),
                         hosts=len(lab.host_pids))
        if mode == "retain5":
            retention.start()
        total_switches = 0
        for lap in range(3):
            for index in range(10):
                switch_to(shared, index, mode, lap, total_switches,
                          retention=retention, frames=frames)
                total_switches += 1
                if mode == "retain5" and dwell == "fast":
                    time.sleep(0.5)
                elif mode == "retain5" and dwell == "10s":
                    time.sleep(10.0)
                elif mode in ("immediate", "overlap"):
                    time.sleep(0.3)
        if mode == "retain5" and dwell == "fast":
            # One additional traversal at ten-second dwell.
            for index in range(10):
                switch_to(shared, index, mode, 3, total_switches,
                          retention=retention, frames=frames)
                total_switches += 1
                time.sleep(10.0)
        # Stay on the last window for a 60-second plateau.
        lab.snapshot("plateau_start", vmmap=True)
        for tick in range(6):
            time.sleep(10)
            lab.quick_snapshot("plateau_%02ds" % ((tick + 1) * 10))
        lab.snapshot("plateau_end", vmmap=True)
        path = lab.capture_window("plateau")
        lab.logger.event("round_end", mode=mode, resolution=resolution,
                         round=round_no, switches=total_switches,
                         counts=shared.snapshot_counts(), screenshot=path)
        print(json.dumps({"mode": mode, "resolution": resolution, "round": round_no,
                          "switches": total_switches,
                          "counts": shared.snapshot_counts(),
                          "screenshot": path}, ensure_ascii=False))
    finally:
        retention.stop()
        time.sleep(0.1)
        lab.close()
        print("events:", lab.log_path)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=("immediate", "overlap", "retain5"))
    parser.add_argument("resolution", choices=("924", "1848"))
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--dwell", choices=("fast", "10s"), default="fast")
    parser.add_argument("--start-round", type=int, default=1)
    args = parser.parse_args()
    for round_no in range(args.start_round, args.rounds + 1):
        run_round(args.mode, args.resolution, round_no, args.rounds,
                  args.dwell, "ondemand")


if __name__ == "__main__":
    main()
