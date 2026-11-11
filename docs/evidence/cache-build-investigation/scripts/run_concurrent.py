#!/usr/bin/env python3
"""Two simultaneous first launches against the same empty clip cache."""
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

EVIDENCE = Path(__file__).resolve().parents[1]
SCRIPT = Path(__file__).resolve().parent / 'run_clip.py'
ROOT = Path('/tmp/paneskin-cache-investigation/concurrent')
RAW = EVIDENCE / 'raw' / 'concurrent'


def env():
    result = {key: value for key, value in os.environ.items()
              if key not in ('TMUX', 'TERM_PROGRAM', 'AGENT_THEME_DEBUG',
                             'AGENT_THEME_GLYPHS', 'AGENT_THEME_PALETTE',
                             'AGENT_THEME_CELL_RATIO')}
    result['PYTHONUNBUFFERED'] = '1'
    return result


def main():
    if ROOT.exists():
        shutil.rmtree(ROOT)
    ROOT.mkdir(parents=True)
    RAW.mkdir(parents=True, exist_ok=True)
    results = []
    for round_number in range(1, 4):
        cache = ROOT / ('round-%d' % round_number)
        cache.mkdir()
        commands = [
            [sys.executable, str(SCRIPT), '--cache', str(cache), '--pixels', '924x814',
             '--fps', '30', '--mode', 'cold', '--label', 'concurrent-%d-%d' % (round_number, index)]
            for index in (1, 2)
        ]
        started = time.monotonic()
        processes = [subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      text=True, env=env(),
                                      cwd='/Users/ghot/repo/own/agent-bloom')
                     for command in commands]
        outputs = [process.communicate(timeout=120) for process in processes]
        wall = time.monotonic() - started
        records = []
        for process, (stdout, stderr), command in zip(processes, outputs, commands):
            if process.returncode != 0:
                raise SystemExit('concurrent run failed: %s\n%s' % (stdout, stderr))
            data = json.loads(stdout)
            data['command'] = command
            records.append(data)
        result = dict(round=round_number, wall_seconds=wall,
                      process_render_calls=[record['render_calls'] for record in records],
                      clip_seconds=[record['clip_seconds'] for record in records],
                      total_render_calls=sum(record['render_calls'] for record in records),
                      duplicate_render_calls=sum(record['render_calls'] for record in records)
                      - records[0]['frames'],
                      frames=records[0]['frames'],
                      cache_bytes=records[0]['cache_stats']['bytes'],
                      cache_clips=len(records[0]['cache_stats']['clips']))
        results.append(result)
        (RAW / ('round-%d.json' % round_number)).write_text(
            json.dumps(dict(result, processes=records), ensure_ascii=False, indent=2, sort_keys=True))
        print(json.dumps(result, ensure_ascii=False), flush=True)
    (RAW / 'concurrent-summary.json').write_text(
        json.dumps(results, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
