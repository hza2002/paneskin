#!/usr/bin/env python3
"""Generate the real Huawei idle frames offline (read-only theme import).

The old theme renders idle live; this script calls the same render() path and
saves the 60 RGBA frames so the terminal tests use authored content, not a
synthetic loop.
"""
import argparse
import hashlib
import io
import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, "/tmp/paneskin-followup/scripts")
import common
from PIL import Image

FRAME_US = 33_334
IDLE_DURATION_US = 2_000_000


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--pixels", default="924x814")
    parser.add_argument("--cells", default="77x33")
    parser.add_argument("--out", default="/tmp/paneskin-followup/frames/idle924-30")
    parser.add_argument("--cache", default="/tmp/paneskin-followup/cache/idle")
    args = parser.parse_args()
    width, height = (int(v) for v in args.pixels.lower().split("x"))
    cols, rows = (int(v) for v in args.cells.lower().split("x"))
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    cache = Path(args.cache)
    cache.mkdir(parents=True, exist_ok=True)
    started = time.time()
    session = common.Session(cache)
    records = []
    try:
        surf = common.surface((width, height), (cols, rows))
        prepare_s = session.prepare(surf)
        for index in range(60):
            instant = 10_000_000 + index * FRAME_US
            progress = index * FRAME_US / IDLE_DURATION_US
            image = session.theme.render(instant, progress)
            path = out / ("%03d.png" % index)
            image.save(path, format="PNG", compress_level=3)
            raw = path.read_bytes()
            records.append({"index": index, "file": path.name, "bytes": len(raw),
                            "sha256": hashlib.sha256(raw).hexdigest(),
                            "size": list(image.size)})
            image.close()
    finally:
        session.close()
    meta = {"kind": "idle", "pixels": [width, height], "cells": [cols, rows],
            "fps": 30, "duration_us": IDLE_DURATION_US, "prepare_s": prepare_s,
            "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            "wall_s": time.time() - started, "frames": records}
    (out.parent / (out.name + "-manifest.json")).write_text(
        json.dumps(meta, ensure_ascii=False, indent=2, sort_keys=True))
    print(json.dumps({k: v for k, v in meta.items() if k != "frames"}, indent=2))
    print("frames", len(records), "bytes", sum(r["bytes"] for r in records))


if __name__ == "__main__":
    main()
