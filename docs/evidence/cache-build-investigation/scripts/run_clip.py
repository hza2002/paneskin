#!/usr/bin/env python3
"""One cold or warm clip preparation through the production clip cache."""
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
    parser.add_argument('--fps', type=int, default=30)
    parser.add_argument('--mode', choices=('cold', 'warm'), required=True)
    parser.add_argument('--theme', default=str(common.THEME))
    parser.add_argument('--label', default='')
    args = parser.parse_args()

    width, height = (int(value) for value in args.pixels.lower().split('x'))
    cols, rows = (int(value) for value in args.cells.lower().split('x'))
    cache = Path(args.cache)
    if args.mode == 'cold':
        if cache.exists() and any(cache.iterdir()):
            raise SystemExit('cold run requires an empty cache directory: ' + str(cache))
    elif not cache.exists():
        raise SystemExit('warm run requires an existing cache directory: ' + str(cache))

    before = common.usage()
    wall_start = time.perf_counter()
    session = common.Session(cache, theme=args.theme)
    try:
        result = session.clip(common.surface((width, height), (cols, rows)),
                              args.fps, allow_render=(args.mode == 'cold'))
        result['theme_cache'] = str(session.api._owned_cache_root())
        result['cache_stats'] = common.cache_stats(result['theme_cache'])
    finally:
        session.close()
    wall = time.perf_counter() - wall_start
    after = common.usage()
    result.update(
        label=args.label,
        mode=args.mode,
        pixels=args.pixels,
        cells=args.cells,
        fps=args.fps,
        wall_seconds=wall,
        usage_before=before,
        usage_after=after,
        loadavg_start=os.getloadavg(),
        loadavg_end=os.getloadavg(),
        finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'),
    )
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
