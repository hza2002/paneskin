#!/usr/bin/env python3
"""Measure the live-rendered idle cycle (not cached in the old project)."""
import argparse
import io
import json
import statistics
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
    parser.add_argument('--label', default='')
    args = parser.parse_args()
    width, height = (int(value) for value in args.pixels.lower().split('x'))
    cols, rows = (int(value) for value in args.cells.lower().split('x'))
    cache = Path(args.cache)
    cache.mkdir(parents=True, exist_ok=True)

    wall_start = time.perf_counter()
    session = common.Session(cache)
    frames = []
    try:
        surf = common.surface((width, height), (cols, rows))
        prepare_seconds = session.prepare(surf)
        # The theme's update path renders 60 frames for the two-second pass.
        for index in range(60):
            instant = 10_000_000 + index * 33_334
            progress = index * 33_334 / common.IDLE_DURATION_US
            started = time.perf_counter()
            image = session.theme.render(instant, progress)
            render_seconds = time.perf_counter() - started
            output = io.BytesIO()
            started = time.perf_counter()
            image.save(output, format='PNG', compress_level=3)
            encode_seconds = time.perf_counter() - started
            frames.append(dict(index=index, render_seconds=render_seconds,
                               encode_seconds=encode_seconds,
                               png_bytes=len(output.getvalue())))
            image.close()
    finally:
        session.close()
    wall = time.perf_counter() - wall_start
    renders = [frame['render_seconds'] for frame in frames]
    encodes = [frame['encode_seconds'] for frame in frames]
    totals = [frame['render_seconds'] + frame['encode_seconds'] for frame in frames]

    def summary(values):
        ordered = sorted(values)
        return dict(
            median=statistics.median(ordered),
            p95=ordered[max(0, int(round(len(ordered) * .95)) - 1)],
            maximum=max(ordered),
            mean=statistics.fmean(ordered),
            total=sum(ordered),
        )

    print(json.dumps(dict(
        label=args.label, pixels=args.pixels, fps=30, frames=len(frames),
        prepare_seconds=prepare_seconds, wall_seconds=wall,
        render=summary(renders), encode=summary(encodes), frame_total=summary(totals),
        png_bytes=sum(frame['png_bytes'] for frame in frames),
        per_frame=frames,
        usage=common.usage(), loadavg=__import__('os').getloadavg(),
        finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'),
    ), ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
