#!/usr/bin/env python3
"""Resource-contention proxy: fixed-rate PTY child with and without a build.

This is not a PaneSkin end-to-end responsiveness test. The child emits output
every 20 ms and echoes input; the parent measures echo round-trip latency and
output inter-arrival gaps while a cold clip build runs in another process or in
a simulated same-process thread.
"""
import argparse
import json
import os
import pty
import select
import statistics
import subprocess
import sys
import termios
import threading
import time
import tty
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common

EVIDENCE = Path(__file__).resolve().parents[1]
ROOT = Path('/tmp/paneskin-cache-investigation/pty')


def percentile(values, fraction):
    ordered = sorted(values)
    return ordered[max(0, min(len(ordered) - 1, int(round(len(ordered) * fraction)) - 1))]


def run_once(condition, round_number, duration=10.0, build_at=2.0):
    master, slave = pty.openpty()
    tty.setraw(slave)
    child = subprocess.Popen([sys.executable, str(Path(__file__).with_name('pty_child.py'))],
                             stdin=slave, stdout=slave, stderr=slave,
                             close_fds=True, env={key: value for key, value in os.environ.items()
                                                  if key not in ('TMUX', 'TERM_PROGRAM')})
    os.close(slave)
    os.set_blocking(master, False)
    build = None
    thread = None
    build_started = None
    build_finished = None
    if condition == 'separate-build':
        cache = ROOT / ('separate-%d' % round_number)
        if cache.exists():
            import shutil
            shutil.rmtree(cache)
        cache.mkdir(parents=True, exist_ok=True)
    elif condition == 'in-process-thread':
        cache = ROOT / ('thread-%d' % round_number)
        if cache.exists():
            import shutil
            shutil.rmtree(cache)
        cache.mkdir(parents=True, exist_ok=True)

    latencies = []
    output_arrivals = []
    buffer = b''
    sequence = 0
    loadavg_before = os.getloadavg()
    start = time.monotonic()
    next_ping = start
    try:
        while True:
            now = time.monotonic()
            if now - start >= duration:
                break
            if (condition != 'baseline' and build_at <= now - start
                    and build_started is None):
                build_started = now
                if condition == 'separate-build':
                    command = [sys.executable, str(Path(__file__).with_name('run_clip.py')),
                               '--cache', str(cache), '--pixels', '924x814', '--fps', '120',
                               '--mode', 'cold', '--label', 'pty-separate-%d' % round_number]
                    build = subprocess.Popen(command, stdout=subprocess.PIPE,
                                             stderr=subprocess.PIPE, text=True,
                                             env={key: value for key, value in os.environ.items()
                                                  if key not in ('TMUX', 'TERM_PROGRAM')})
                elif condition == 'in-process-thread':
                    def work():
                        nonlocal build_finished
                        session = common.Session(cache)
                        try:
                            session.clip(common.surface((924, 814)), 120, allow_render=True)
                        finally:
                            session.close()
                            build_finished = time.monotonic()
                    thread = threading.Thread(target=work, daemon=True)
                    thread.start()
            if now >= next_ping:
                sequence += 1
                payload = ('P %d %d\n' % (sequence, time.monotonic_ns())).encode()
                try:
                    os.write(master, payload)
                except OSError:
                    break
                next_ping = now + .1
            readable, _, _ = select.select([master], [], [], .005)
            if not readable:
                continue
            try:
                data = os.read(master, 65536)
            except BlockingIOError:
                continue
            if not data:
                break
            buffer += data
            while b'\n' in buffer:
                line, buffer = buffer.split(b'\n', 1)
                text = line.decode('ascii', 'replace')
                if text.startswith('E P '):
                    parts = text.split()
                    if len(parts) >= 4:
                        sent = int(parts[3])
                        latencies.append((time.monotonic_ns() - sent) / 1_000_000)
                elif text.startswith('T '):
                    output_arrivals.append(time.monotonic())
    finally:
        if build is not None:
            try:
                build.wait(timeout=30)
            except subprocess.TimeoutExpired:
                build.kill()
        if thread is not None:
            thread.join(timeout=30)
        try:
            child.terminate()
            child.wait(timeout=2)
        except (OSError, subprocess.TimeoutExpired):
            child.kill()
        os.close(master)

    gaps = [(later - earlier) * 1000 for earlier, later in zip(output_arrivals, output_arrivals[1:])]
    build_seconds = None
    if build_started is not None:
        end = build_finished if build_finished is not None else time.monotonic()
        build_seconds = end - build_started
    return dict(
        condition=condition, round=round_number, duration_seconds=duration,
        pings=len(latencies), output_lines=len(output_arrivals),
        latency_ms=dict(
            median=statistics.median(latencies) if latencies else None,
            p95=percentile(latencies, .95) if latencies else None,
            maximum=max(latencies) if latencies else None,
        ),
        output_gap_ms=dict(
            median=statistics.median(gaps) if gaps else None,
            p95=percentile(gaps, .95) if gaps else None,
            maximum=max(gaps) if gaps else None,
            stalls_over_40ms=sum(gap > 40 for gap in gaps),
        ),
        build_seconds=build_seconds,
        loadavg_start=loadavg_before, loadavg_end=os.getloadavg(),
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--duration', type=float, default=10.0)
    parser.add_argument('--build-at', type=float, default=2.0)
    args = parser.parse_args()
    ROOT.mkdir(parents=True, exist_ok=True)
    raw = EVIDENCE / 'raw' / 'pty'
    raw.mkdir(parents=True, exist_ok=True)
    results = []
    for round_number in range(1, args.rounds + 1):
        for condition in ('baseline', 'separate-build', 'in-process-thread'):
            data = run_once(condition, round_number, args.duration, args.build_at)
            results.append(data)
            (raw / ('%s-%d.json' % (condition, round_number))).write_text(
                json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True))
            print(json.dumps(data, ensure_ascii=False), flush=True)
    (raw / 'pty-summary.json').write_text(
        json.dumps(results, ensure_ascii=False, indent=2, sort_keys=True))
    print('wrote raw/pty/pty-summary.json')


if __name__ == '__main__':
    main()
