#!/usr/bin/env python3
"""Measure the PaneSkin-like path: existing PNG frames -> index/pack -> validate.

This is a simulation, not an existing Agent Bloom cache format. It separates
render+encode generation from the I/O+hash work that remains when frames already
exist.
"""
import argparse
import hashlib
import io
import json
import os
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--frames-dir-root', default='/tmp/paneskin-cache-investigation/pack')
    parser.add_argument('--pixels', default='924x814')
    parser.add_argument('--cells', default='77x33')
    parser.add_argument('--fps', type=int, default=30)
    parser.add_argument('--label', default='')
    args = parser.parse_args()
    width, height = (int(value) for value in args.pixels.lower().split('x'))
    cols, rows = (int(value) for value in args.cells.lower().split('x'))
    root = Path(args.frames_dir_root)
    root.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix='%s-fps%d-' % (args.label or 'pack', args.fps), dir=root))
    frames_dir = work / 'frames'
    pack_dir = work / 'pack'
    frames_dir.mkdir()
    pack_dir.mkdir()
    cache = work / 'cache'
    cache.mkdir()

    times = common.frame_times(args.fps)
    generation = []
    png_bytes = 0
    session = common.Session(cache)
    try:
        prepare_seconds = session.prepare(common.surface((width, height), (cols, rows)))
        renderer = None
        import copy
        renderer = copy.copy(session.theme)
        renderer.environment = dict(session.theme.environment)
        renderer.born = {}
        renderer.last_motion_time = -1
        for index, instant in enumerate(times):
            started = time.perf_counter()
            image = renderer.render(instant)
            render_seconds = time.perf_counter() - started
            output = io.BytesIO()
            started = time.perf_counter()
            image.save(output, format='PNG', compress_level=3)
            encode_seconds = time.perf_counter() - started
            payload = output.getvalue()
            image.close()
            path = frames_dir / ('%06d.png' % index)
            started = time.perf_counter()
            path.write_bytes(payload)
            write_seconds = time.perf_counter() - started
            png_bytes += len(payload)
            generation.append(dict(render_seconds=render_seconds,
                                   encode_seconds=encode_seconds,
                                   write_seconds=write_seconds))
    finally:
        session.close()

    pack_started = time.perf_counter()
    records = []
    payload_path = pack_dir / 'frames.bin'
    offset = 0
    read_seconds = hash_seconds = write_seconds = 0.0
    with payload_path.open('wb') as output:
        for index, instant in enumerate(times):
            path = frames_dir / ('%06d.png' % index)
            started = time.perf_counter()
            data = path.read_bytes()
            read_seconds += time.perf_counter() - started
            started = time.perf_counter()
            digest = hashlib.sha256(data).hexdigest()
            hash_seconds += time.perf_counter() - started
            started = time.perf_counter()
            output.write(data)
            write_seconds += time.perf_counter() - started
            records.append(dict(time=instant, offset=offset, size=len(data), sha256=digest))
            offset += len(data)
    manifest = dict(version=1, width=width, height=height, frames=records)
    started = time.perf_counter()
    started = time.perf_counter()
    (pack_dir / 'manifest.json').write_text(json.dumps(manifest, separators=(',', ':')))
    manifest_seconds = time.perf_counter() - started
    pack_total = time.perf_counter() - pack_started

    started = time.perf_counter()
    loaded = json.loads((pack_dir / 'manifest.json').read_text())
    validate_read = validate_hash = 0.0
    with payload_path.open('rb') as handle:
        for frame in loaded['frames']:
            started_read = time.perf_counter()
            handle.seek(frame['offset'])
            data = handle.read(frame['size'])
            validate_read += time.perf_counter() - started_read
            started_hash = time.perf_counter()
            if hashlib.sha256(data).hexdigest() != frame['sha256']:
                raise SystemExit('packed frame failed validation')
            validate_hash += time.perf_counter() - started_hash
    validate_total = time.perf_counter() - started

    generation_render = sum(item['render_seconds'] for item in generation)
    generation_encode = sum(item['encode_seconds'] for item in generation)
    generation_write = sum(item['write_seconds'] for item in generation)
    print(json.dumps(dict(
        label=args.label, pixels=args.pixels, fps=args.fps, frames=len(times),
        canvas=dict(width=width, height=height), prepare_seconds=prepare_seconds,
        generation=dict(
            render_seconds=generation_render, encode_seconds=generation_encode,
            write_seconds=generation_write,
            total_seconds=generation_render + generation_encode + generation_write,
        ),
        pack=dict(read_seconds=read_seconds, hash_seconds=hash_seconds,
                  write_seconds=write_seconds, manifest_seconds=manifest_seconds,
                  total_seconds=pack_total, bytes=offset),
        validate=dict(read_seconds=validate_read, hash_seconds=validate_hash,
                      total_seconds=validate_total),
        png_bytes=png_bytes,
        frames_dir=str(frames_dir), pack_dir=str(pack_dir), cache=str(cache),
        usage=common.usage(), loadavg=os.getloadavg(),
        finished_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'),
    ), ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
