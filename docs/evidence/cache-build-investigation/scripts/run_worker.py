#!/usr/bin/env python3
"""End-to-end cold/warm preparation through the real worker protocol."""
import argparse
import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common
from agent_theme.runtime.cache_warm import warm_theme


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--cache', required=True)
    parser.add_argument('--theme', default=str(common.THEME))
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

    before = common.usage()
    started = time.perf_counter()
    result = warm_theme(args.theme, surface=common.surface((width, height), (cols, rows)),
                        cache_root=cache, timeout=180,
                        environment=dict(app='codex', language='zh-Hant',
                                         color_scheme='dark', intro_enabled=True))
    wall = time.perf_counter() - started
    after = common.usage()
    result.update(
        label=args.label, mode=args.mode, pixels=args.pixels, cells=args.cells,
        wall_seconds=wall, usage_before=before, usage_after=after,
        cache_stats=common.cache_stats(cache),
        loadavg_start=os.getloadavg(), loadavg_end=os.getloadavg(),
        finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'),
    )
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
