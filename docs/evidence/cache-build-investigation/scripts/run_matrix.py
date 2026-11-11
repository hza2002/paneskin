#!/usr/bin/env python3
"""Run the cold/warm clip matrix, one fresh process per measurement."""
import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

EVIDENCE = Path(__file__).resolve().parents[1]
SCRIPT = Path(__file__).resolve().parent / 'run_clip.py'
REPO = Path('/Users/ghot/repo/own/agent-bloom')

GROUPS = (
    ('target-30', '924x814', '77x33', 30),
    ('target-60', '924x814', '77x33', 60),
    ('target-120', '924x814', '77x33', 120),
    ('master-30', '1848x1628', '77x33', 30),
    ('master-60', '1848x1628', '77x33', 60),
    ('master-120', '1848x1628', '77x33', 120),
)


def env():
    result = {key: value for key, value in os.environ.items()
              if key not in ('TMUX', 'TERM_PROGRAM', 'AGENT_THEME_DEBUG',
                             'AGENT_THEME_GLYPHS', 'AGENT_THEME_PALETTE',
                             'AGENT_THEME_CELL_RATIO')}
    result['PYTHONUNBUFFERED'] = '1'
    return result


def run(cache, pixels, cells, fps, mode, label):
    command = [sys.executable, str(SCRIPT), '--cache', str(cache),
               '--pixels', pixels, '--cells', cells, '--fps', str(fps),
               '--mode', mode, '--label', label]
    started = time.time()
    completed = subprocess.run(command, capture_output=True, text=True,
                               timeout=300, env=env(), cwd=str(REPO))
    elapsed = time.time() - started
    if completed.returncode != 0:
        raise RuntimeError('%s failed: %s\n%s' % (label, completed.stdout, completed.stderr))
    data = json.loads(completed.stdout)
    data['driver_elapsed_seconds'] = elapsed
    data['command'] = command
    return data


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--root', default='/tmp/paneskin-cache-investigation/matrix')
    parser.add_argument('--reps', type=int, default=3)
    args = parser.parse_args()

    root = Path(args.root)
    root.mkdir(parents=True, exist_ok=True)
    raw = EVIDENCE / 'raw' / 'clip'
    raw.mkdir(parents=True, exist_ok=True)
    summary = []
    for name, pixels, cells, fps in GROUPS:
        cold_dirs = []
        for rep in range(1, args.reps + 1):
            cache = root / name / ('cold-%d' % rep)
            if cache.exists() and any(cache.iterdir()):
                raise SystemExit('cold cache is not empty: ' + str(cache))
            cache.mkdir(parents=True, exist_ok=True)
            data = run(cache, pixels, cells, fps, 'cold', '%s-cold-%d' % (name, rep))
            (raw / ('%s-cold-%d.json' % (name, rep))).write_text(
                json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
            summary.append(data)
            cold_dirs.append(cache)
            print('%s cold %d: %.3fs clip, %.3fs total, %d frames, %.2f MiB' % (
                name, rep, data['clip_seconds'], data['total_seconds'], data['frames'],
                data['clip_bytes'] / 1024 / 1024), flush=True)
        warm_cache = cold_dirs[0]
        for rep in range(1, args.reps + 1):
            data = run(warm_cache, pixels, cells, fps, 'warm', '%s-warm-%d' % (name, rep))
            (raw / ('%s-warm-%d.json' % (name, rep))).write_text(
                json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
            summary.append(data)
            print('%s warm %d: %.4fs clip, %.4fs total, renders %d' % (
                name, rep, data['clip_seconds'], data['total_seconds'],
                data['render_calls']), flush=True)
    (raw / 'clip-summary.json').write_text(
        json.dumps(summary, ensure_ascii=False, indent=2, sort_keys=True))
    print('wrote', raw / 'clip-summary.json')


if __name__ == '__main__':
    main()
