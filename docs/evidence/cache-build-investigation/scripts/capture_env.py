#!/usr/bin/env python3
"""Record measurement environment without exporting secrets or user config."""
import hashlib
import json
import os
import platform
import subprocess
import sys
import time
from pathlib import Path

REPO = Path('/Users/ghot/repo/own/agent-bloom')
FILES = (
    'examples/themes/huawei/theme.py',
    'examples/themes/huawei/theme.json',
    'examples/themes/huawei/config.schema.json',
    'examples/themes/huawei/assets/motion.json',
    'examples/themes/huawei/assets/logo-master.png',
    'examples/themes/huawei/assets/wordmark-master.png',
    'examples/themes/huawei/assets/badge-master.png',
    'agent_theme/runtime/clip_cache.py',
    'agent_theme/runtime/prepared.py',
    'agent_theme/runtime/sdk.py',
    'agent_theme/runtime/cache_warm.py',
    'agent_theme/runtime/session.py',
    'agent_theme/runtime/lifecycle.py',
    'agent_theme/runtime/controller.py',
    'agent_theme/runtime/styles.py',
    'agent_theme/runtime/manifest.py',
    'agent_theme/runtime/cache_management.py',
    'agent_theme/launcher.py',
    'agent_theme/cache_commands.py',
    'docs/theme-runtime-architecture.md',
    'prototypes/high-ref-animation/benchmark.py',
    'tools/pty_benchmark.py',
)


def command(*args):
    try:
        return subprocess.run(args, capture_output=True, text=True, timeout=10).stdout.strip()
    except (OSError, subprocess.TimeoutExpired) as exc:
        return 'unavailable: ' + str(exc)


def main():
    import PIL
    files = {}
    for relative in FILES:
        path = REPO / relative
        if not path.exists():
            files[relative] = None
            continue
        data = path.read_bytes()
        files[relative] = dict(sha256=hashlib.sha256(data).hexdigest(),
                               bytes=len(data), lines=data.count(b'\n') + 1)
    status = command('git', '-C', str(REPO), 'status', '--porcelain')
    relevant = command('git', '-C', str(REPO), 'status', '--porcelain', '--',
                       'examples/themes/huawei', 'agent_theme/runtime')
    result = dict(
        captured_at=time.strftime('%Y-%m-%dT%H:%M:%S%z'),
        python=sys.version,
        pillow=PIL.__version__,
        platform=platform.platform(),
        uname=dict(sysname=os.uname().sysname, release=os.uname().release,
                   version=os.uname().version, machine=os.uname().machine),
        macos=command('sw_vers'),
        cpu=command('sysctl', '-n', 'machdep.cpu.brand_string'),
        cores=command('sysctl', '-n', 'hw.ncpu'),
        memory_bytes=command('sysctl', '-n', 'hw.memsize'),
        power=command('pmset', '-g', 'batt'),
        thermal=command('pmset', '-g', 'therm'),
        loadavg=os.getloadavg(),
        git_head=command('git', '-C', str(REPO), 'rev-parse', 'HEAD'),
        worktree_changed_entries=len(status.splitlines()),
        relevant_status=relevant.splitlines(),
        files=files,
        caches={str(path): sum(
            item.stat().st_size for item in path.rglob('*') if item.is_file())
            for path in Path('/tmp/paneskin-cache-investigation').glob('*') if path.exists()},
        evidence_root=str(Path(__file__).resolve().parents[1]),
        note='No environment variables, secrets, or user session content are recorded.',
    )
    print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
