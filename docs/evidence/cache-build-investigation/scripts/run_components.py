#!/usr/bin/env python3
"""Measure static component preprocessing (logo and wordmark) cold/warm."""
import json
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common


def main():
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument('--cache', required=True)
    parser.add_argument('--pixels', default='924x814')
    parser.add_argument('--label', default='')
    args = parser.parse_args()
    width, height = (int(value) for value in args.pixels.lower().split('x'))
    pixels = (width, height)
    cache = Path(args.cache)
    cache.mkdir(parents=True, exist_ok=True)
    session = common.Session(cache)
    result = {}
    try:
        surface = common.surface(pixels)
        started = time.perf_counter()
        canvas, logo_rect, word_rect = session.theme.layout(surface, word_visible=True)
        result['layout_seconds'] = time.perf_counter() - started
        result['canvas'] = canvas
        result['logo_rect'] = list(logo_rect)
        result['word_rect'] = None if word_rect is None else list(word_rect)
        for name, relative, style, dest in (
                ('logo', 'assets/logo-master.png', 'logo', logo_rect),
                ('wordmark', 'assets/wordmark-master.png', 'wordmark', word_rect)):
            if dest is None:
                continue
            started = time.perf_counter()
            path = session.api.prepare_asset(relative, style=style, canvas=canvas,
                                             dest=dest, surface=surface)
            seconds = time.perf_counter() - started
            result[name] = dict(seconds=seconds, bytes=path.stat().st_size,
                                path=str(path))
        result['cache_stats'] = common.cache_stats(session.api._owned_cache_root())
    finally:
        session.close()
    result.update(label=args.label, pixels=args.pixels,
                  loadavg=os.getloadavg(), usage=common.usage(),
                  finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'))
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
