#!/usr/bin/env python3
"""Minimal fixed-rate PTY child: periodic output plus byte echo."""
import os
import select
import sys
import time

input_fd = sys.stdin.fileno()
output_fd = sys.stdout.fileno()
next_tick = time.monotonic()
tick = 0
try:
    while True:
        now = time.monotonic()
        if now >= next_tick:
            tick += 1
            os.write(output_fd, b'T %d %d\n' % (tick, time.monotonic_ns()))
            next_tick += .02
            if next_tick < now:
                next_tick = now + .02
        readable, _, _ = select.select([input_fd], [], [], .004)
        if readable:
            data = os.read(input_fd, 4096)
            if not data:
                break
            os.write(output_fd, b'E ' + data.replace(b'\n', b' ') + b'\n')
except KeyboardInterrupt:
    pass
