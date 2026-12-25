# Session waits on Linux, 2026-12-25

Compared the release build from `git archive HEAD` at `a714f71` with the
signal-driven `ChildGuard::shutdown` change. Linux x86_64, Rust 1.98.0,
CPU 2, private HOME/XDG and fixture cache. One warm-up per build per
state, then four pairs alternating baseline first and candidate first.
The entire measurement ran under `flock -w 330 /tmp/paneskin-a714f71-bench.lock`.
Builds ran outside the lock with two jobs at most.

## Observations

[Paired samples](pairs.csv) are in execution order. CPU is the Linux process
CPU clock delta, including worker threads. Voluntary context switches across
threads approximate wakeups. Reads and writes come from `/proc/PID/io`.
Preemptions and run-queue delay show scheduling noise. The table gives
medians within each window. Zero means no measured increment during that
window. Startup, final teardown and the scripted peer are excluded.

| State | Window (ms) | CPU (µs) before → after | Voluntary switches before → after |
|---|---:|---:|---:|
| Delayed monitor exit | 160 | 930 → 0 | 148 → 0 |
| Monitor held through kill deadline | 160 | 840 → 0 | 147.5 → 0 |
| Delayed exit with four SIGWINCH events | 160 | 918 → 95 | 151.5 → 4 |
| Transparent, static, rate denied, lost target (each) | 600 | 0 → 0 | 0 → 0 |
| Backpressure after exit, recover or time out (each) | 550 | 0 → 0 | 0 → 0 |
| Missing KGP probe reply | 600 | 36 → 27 | 1 → 1 |
| Alternating blobs at 10 Hz | 1000 | 1367 → 1474 | 57.5 → 59 |
| Two samples referencing one blob | 1000 | 308 → 363 | 19 → 19 |
| Unchanging synthetic pane route | 1000 | 246 → 266 | 10 → 10 |

The baseline polled `try_wait` around a 1 ms sleep even with no child
transition. The candidate drains a bounded signal prefix before checking
status, then polls the existing signal descriptor against the original
deadline. A delayed child released during cleanup returned 47. With no
release, median time through forced exit was 251.08 → 250.93 ms. The
largest observed run-queue delay was 7.71 ms on the interrupted baseline.

## Reproduction and limits

The sandbox denied Unix socket send and SO_TYPE. The unchanged CLI failed
before starting the application on both builds. The private unit harness
invoked the real relay on two PTYs. EOF on the fixture child's unused stderr
provided one synthetic exit report of 47. The harness separately checked
the child's actual status and terminal restoration. The guard tests used
a live controlled child, a no-op abort and the real signal pipe. After the
guard began shutdown, allow 10 ms for setup, observe the next 160 ms, then
release the child or leave it blocked. Send four SIGWINCH signals about
25 ms apart for the interrupted case. For a real monitor, rerun
`ProxySmokeTests.test_hangup_preserves_exit_queued_during_monitor_cleanup`
in `tests/pty_smoke.py` and hold the stopped monitor for the observation
window after the private slave reports HUP.

* Stop reading the outer PTY while the child writes 131072 binary bytes
  and exits. Check the child was reaped before sampling. Resume the reader
  and compare every byte, or keep it blocked through the two-second limit.
  The latter preserved code 47 and reported `PS_OUTPUT_DRAIN_TIMEOUT` on
  both builds (median completion 2003.58 → 2003.68 ms).
* Use the Codex startup and KGP peer from `tests/owned_playback_smoke.py`,
  58 × 160 cells, 10 × 20 px. Deny the 10 Hz rate with a 5 Hz host ceiling,
  or erase the welcome after the first selection and repaint after sampling.
  Repaint reallocated the paused blob and playback advanced again. Withhold
  the probe reply to exercise its single 400 ms expiry. In live cases the
  child checked every input byte. Input time runs from the outer write to
  the child's timestamp after reading, including scheduling. For lost
  targets the probe follows the first resumed selection.
* Both moving runs selected ten frames per second in every pair. CPU
  differences ranged from −196 to +183 µs per pair. Changing the idle
  indices from `[0, 1]` to `[0, 0]` with two 100000 µs durations produced
  zero writes but 54–60 reads per second. Separate poll traces show a
  prefetch wake followed by the sample boundary. `Owned::next_animation_step`
  can schedule both even when the next blob matches the current one.
* A constant valid client snapshot, inactive probe and unrecognized output
  reproduce the 100 ms route audit. It also covers missed notifications
  and retry checks. These two graphics scheduling paths remain unchanged.

These checks cover Linux host behavior. Monitor IPC, real tmux clients and
macOS display quality remain unverified here.
