#!/usr/bin/env python3
"""Run idle, static, pack and worker-protocol measurements."""
import json
import os
import subprocess
import sys
from pathlib import Path

EVIDENCE = Path(__file__).resolve().parents[1]
SCRIPTS = Path(__file__).resolve().parent
ROOT = Path('/tmp/paneskin-cache-investigation/aux')
RAW = EVIDENCE / 'raw'


def env():
    result = {key: value for key, value in os.environ.items()
              if key not in ('TMUX', 'TERM_PROGRAM', 'AGENT_THEME_DEBUG',
                             'AGENT_THEME_GLYPHS', 'AGENT_THEME_PALETTE',
                             'AGENT_THEME_CELL_RATIO')}
    result['PYTHONUNBUFFERED'] = '1'
    return result


def run(script, args, label, out_dir, timeout=300):
    command = [sys.executable, str(SCRIPTS / script)] + [str(arg) for arg in args]
    completed = subprocess.run(command, capture_output=True, text=True, timeout=timeout,
                               env=env(), cwd='/Users/ghot/repo/own/agent-bloom')
    if completed.returncode != 0:
        raise RuntimeError('%s failed: %s\n%s' % (label, completed.stdout, completed.stderr))
    data = json.loads(completed.stdout)
    data['label'] = label
    data['command'] = command
    (out_dir / (label + '.json')).write_text(
        json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
    print(label + ': ' + json.dumps({key: data.get(key) for key in
          ('wall_seconds', 'prepare_seconds', 'elapsed_seconds', 'frames') if key in data}),
          flush=True)
    return data


def main():
    ROOT.mkdir(parents=True, exist_ok=True)
    for kind in ('idle', 'static', 'pack', 'worker'):
        (RAW / kind).mkdir(parents=True, exist_ok=True)

    # Idle: live render + PNG encode, not a clip.
    results = []
    for rep in range(1, 4):
        cache = ROOT / 'idle' / str(rep)
        cache.mkdir(parents=True, exist_ok=True)
        results.append(run('run_idle.py',
                           ['--cache', cache, '--pixels', '924x814',
                            '--label', 'idle-%d' % rep], 'idle-%d' % rep, RAW / 'idle'))
    (RAW / 'idle' / 'idle-summary.json').write_text(
        json.dumps(results, ensure_ascii=False, indent=2, sort_keys=True))

    # Static: cold process + warm process for target and master.
    for name, pixels in (('target', '924x814'), ('master', '1848x1628')):
        warm_cache = None
        for rep in range(1, 4):
            cold_cache = ROOT / 'static' / ('%s-cold-%d' % (name, rep))
            cold_cache.mkdir(parents=True, exist_ok=True)
            run('run_static.py', ['--cache', cold_cache, '--pixels', pixels,
                                  '--mode', 'cold', '--label', '%s-static-cold-%d' % (name, rep)],
                '%s-static-cold-%d' % (name, rep), RAW / 'static')
            if warm_cache is None:
                warm_cache = cold_cache
        for rep in range(1, 4):
            run('run_static.py', ['--cache', warm_cache, '--pixels', pixels,
                                  '--mode', 'warm', '--label', '%s-static-warm-%d' % (name, rep)],
                '%s-static-warm-%d' % (name, rep), RAW / 'static')

    # Existing-PNG pack/validate simulation.
    for fps in (30, 120):
        for rep in range(1, 4):
            run('run_pack.py', ['--pixels', '924x814', '--fps', fps,
                                '--label', 'pack-%dfps-%d' % (fps, rep)],
                'pack-%dfps-%d' % (fps, rep), RAW / 'pack', timeout=600)

    # Worker-protocol end-to-end: cold and warm, target and master.
    for name, pixels in (('target', '924x814'), ('master', '1848x1628')):
        warm_cache = None
        for rep in range(1, 4):
            cold_cache = ROOT / 'worker' / ('%s-cold-%d' % (name, rep))
            cold_cache.mkdir(parents=True, exist_ok=True)
            run('run_worker.py',
                ['--cache', cold_cache, '--pixels', pixels,
                 '--mode', 'cold', '--label', '%s-worker-cold-%d' % (name, rep)],
                '%s-worker-cold-%d' % (name, rep), RAW / 'worker')
            if warm_cache is None:
                warm_cache = cold_cache
        for rep in range(1, 4):
            run('run_worker.py', ['--cache', warm_cache, '--pixels', pixels,
                                  '--mode', 'warm', '--label', '%s-worker-warm-%d' % (name, rep)],
                '%s-worker-warm-%d' % (name, rep), RAW / 'worker')
    print('done')


if __name__ == '__main__':
    main()
