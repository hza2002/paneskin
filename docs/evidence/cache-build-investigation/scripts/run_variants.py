#!/usr/bin/env python3
"""Validate 60/120fps builds through the real worker using theme copies.

The production Huawei theme authors 89 frames at 30fps. The copies change only
FRAME_US so the same renderer, key and clip-cache path produce 177/354 frames.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

EVIDENCE = Path(__file__).resolve().parents[1]
SCRIPTS = Path(__file__).resolve().parent
ROOT = Path('/tmp/paneskin-cache-investigation/variants-worker')
BASE = Path('/Users/ghot/repo/own/agent-bloom/examples/themes/huawei')
RAW = EVIDENCE / 'raw' / 'worker-variant'


def env():
    result = {key: value for key, value in os.environ.items()
              if key not in ('TMUX', 'TERM_PROGRAM', 'AGENT_THEME_DEBUG',
                             'AGENT_THEME_GLYPHS', 'AGENT_THEME_PALETTE',
                             'AGENT_THEME_CELL_RATIO')}
    result['PYTHONUNBUFFERED'] = '1'
    return result


def variant(fps, frame_us):
    target = ROOT / ('huawei-%dfps' % fps)
    if target.exists():
        shutil.rmtree(target)
    shutil.copytree(BASE, target, ignore=shutil.ignore_patterns('__pycache__'))
    source = target / 'theme.py'
    text = source.read_text()
    needle = 'FRAME_US = 33_334'
    if text.count(needle) != 1:
        raise SystemExit('unexpected FRAME_US definition')
    source.write_text(text.replace(needle, 'FRAME_US = %s' % frame_us))
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    count = (2_950_000 + int(frame_us) - 1) // int(frame_us)
    (target / 'variant.json').write_text(json.dumps(dict(
        fps=fps, frame_us=frame_us, frames=count, theme_sha256=digest,
        note='copy of examples/themes/huawei with FRAME_US changed only'), indent=2))
    return target, count, digest


def run(theme, cache, pixels, mode, label):
    command = [sys.executable, str(SCRIPTS / 'run_worker.py'),
               '--theme', str(theme), '--cache', str(cache), '--pixels', pixels,
               '--mode', mode, '--label', label]
    completed = subprocess.run(command, capture_output=True, text=True, timeout=300,
                               env=env(), cwd='/Users/ghot/repo/own/agent-bloom')
    if completed.returncode != 0:
        raise RuntimeError('%s failed: %s\n%s' % (label, completed.stdout, completed.stderr))
    data = json.loads(completed.stdout)
    data['command'] = command
    (RAW / (label + '.json')).write_text(
        json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
    frames = [entry['frames'] for entry in data['cache_stats'].get('clips', [])]
    print(label, 'wall', round(data['wall_seconds'], 3),
          'elapsed', round(data['elapsed_seconds'], 3),
          'frames', frames, flush=True)
    return data


def main():
    if ROOT.exists():
        shutil.rmtree(ROOT)
    ROOT.mkdir(parents=True)
    RAW.mkdir(parents=True, exist_ok=True)
    results = []
    for fps, frame_us in ((60, '16_667'), (120, '8_334')):
        theme, count, digest = variant(fps, frame_us)
        for name, pixels in (('target', '924x814'), ('master', '1848x1628')):
            cache = ROOT / ('%s-%d' % (name, fps))
            cache.mkdir()
            cold = run(theme, cache, pixels, 'cold', '%s-%dfps-cold' % (name, fps))
            warm = run(theme, cache, pixels, 'warm', '%s-%dfps-warm' % (name, fps))
            for data in (cold, warm):
                data['variant'] = dict(fps=fps, frame_us=frame_us, frames=count,
                                       theme_sha256=digest)
            results.extend((cold, warm))
    (RAW / 'variant-summary.json').write_text(
        json.dumps(results, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
