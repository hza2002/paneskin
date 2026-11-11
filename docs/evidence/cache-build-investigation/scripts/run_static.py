#!/usr/bin/env python3
"""Measure cold and warm static-hero preparation (style cache + composition)."""
import argparse
import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--cache', required=True)
    parser.add_argument('--pixels', default='924x814')
    parser.add_argument('--cells', default='77x33')
    parser.add_argument('--mode', choices=('cold', 'warm'), required=True)
    parser.add_argument('--label', default='')
    args = parser.parse_args()
    width, height = (int(value) for value in args.pixels.lower().split('x'))
    cols, rows = (int(value) for value in args.cells.lower().split('x'))
    cache = Path(args.cache)
    if args.mode == 'cold':
        if cache.exists() and any(cache.iterdir()):
            raise SystemExit('cold run requires an empty cache directory')
    cache.mkdir(parents=True, exist_ok=True)

    started = time.perf_counter()
    session = common.Session(cache)
    surf = common.surface((width, height), (cols, rows))
    try:
        prepare_seconds = session.prepare(surf)
        # A second prepare with the same surface is a no-op; this confirms the
        # in-process layout cache. The process-level warm path is a new process.
        repeat_seconds = session.prepare(surf)
        result = dict(
            prepare_seconds=prepare_seconds,
            repeat_prepare_seconds=repeat_seconds,
            canvas=dict(session.theme.canvas),
            layout_key=repr(session.theme.layout_key),
            cache_stats=common.cache_stats(session.api._owned_cache_root()),
        )
    finally:
        session.close()
    wall = time.perf_counter() - started
    result.update(label=args.label, mode=args.mode, pixels=args.pixels,
                  cells=args.cells, wall_seconds=wall, usage=common.usage(),
                  loadavg=os.getloadavg(), finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'))
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
