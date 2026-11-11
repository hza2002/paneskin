# Session-memory follow-up evidence

Companion evidence for
[`../../session-memory-followup-report.md`](../../session-memory-followup-report.md).

Measured 2026-11-01 00:53–10:13 +0800 on macOS 26.7.1 / M1 Max / Ghostty
`1.4.0-HEAD+422e5221a` / tmux `3.8-fork+392782ae02ac`. The screen locked at
02:30; GUI groups after that were refused by the preflight and are under
`raw/blocked/`. The screen unlocked at 09:50; input/static, pause/stall/cycles,
visibility/two-client and a clean tight-idle rerun were then completed. Older
investigation evidence remains at
[`../session-memory-investigation/`](../session-memory-investigation/).

## Contents

- `scripts/`: follow-up KGP host, lab, frame preparation/tightening, each test
  driver, analysis and screenshot comparison.
- `summary/environment.json`: OS, hardware, versions, source hashes, frame
  hashes, screen state, cleanup state.
- `summary/tight-intro-924.json`, `tight-idle-924.json`,
  `tight-intro-1848.json`, `tight-idle-1848.json`: union-bbox reconstruction
  and per-frame equality checks.
- `summary/synthetic-regression.json`: old +4,+2 full/tight regression.
- `summary/frames-sha256.json`: every prepared frame SHA-256.
- `summary/idle-5min.json`: full/tight idle cycles, CPU and memory points.
- `summary/ondemand-table.json`: per-run on-demand peaks, latencies, host RSS and vmmap summaries.
- `summary/p0cd-p1-summary.json`: input RTT, static retransmit, pause/stall/cycles and visibility/two-client summaries.
- `summary/cleanup.json`: removed/kept paths, process state and screen state at the end.
- `summary/followup-raw-summary.json`: machine-readable aggregation of the
  first-pass runs present at the 03:16 analysis time; the post-unlock reruns
  are summarized in `summary/p0cd-p1-summary.json`.
- `raw/<run>/`: `events.jsonl.gz` (controller time series), `host-*.jsonl.gz`
  (per-pane protocol log), `vmmap-*.txt.gz`, `cycles.json`, test `tmux.conf`
  and `launch.sh`. Window screenshots are not copied here; selected ones are
  in `visual/`.
- `raw/blocked/`: pre-lock invalid runs and runs whose preflight failed during
  the 02:30 lock. Their events document why they are not evidence.
- `visual/`: contact sheets for union-bbox full/tight; synthetic regression
  images; selected dedicated-window screenshots. All screenshots use
  `screencapture -l <test-window-id>`; no full-display capture is retained.

Memory units are MiB; PNG transfer units are MB (10^6 bytes). `phys_footprint`
is the terminal process physical memory metric; RSS includes shared pages.
IOAccelerator is the GPU texture region visible to `vmmap`; it is not a total
GPU metric.

## What is measured vs inferred

Measured: terminal `footprint`/RSS, vmmap IOAccelerator/MALLOC, host ack
round trips, host PNG bytes, Ghostty/host CPU time via `ps -o time=`, idle
cycle counts, 10-session on-demand lifecycle, full/tight offline equality and
selected window screenshots.

Inferred: the per-image CPU/GPU storage model, the size of allocator pools, the
meaning of tight area savings for other themes. Initially blocked by the 02:30
lock, then rerun after 09:50: input echo RTT, static retransmit, pause/resume,
congestion, 30-cycle recovery, pane zoom/visibility/two-client. Still not
measured: 1848 terminal tight playback; 120 fps; 30/50 sessions; SSH; Rust
end-to-end; different-session automatic visibility.

## Reproduce

The drivers expect `/tmp/paneskin-followup/scripts` and `frames/`. Copy the
scripts and generate/prepare frames:

```sh
mkdir -p /tmp/paneskin-followup/{scripts,frames,summary,visual,cache}
cp scripts/*.py scripts/*.swift /tmp/paneskin-followup/scripts/
swiftc -O /tmp/paneskin-followup/scripts/winlist.swift -o /tmp/paneskin-followup/scripts/winlist
swiftc -O /tmp/paneskin-followup/scripts/activate.swift -o /tmp/paneskin-followup/scripts/activate
swiftc -O /tmp/paneskin-followup/scripts/session_state.swift -o /tmp/paneskin-followup/scripts/session_state
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I \
  /tmp/paneskin-followup/scripts/make_idle_frames.py
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I \
  /tmp/paneskin-followup/scripts/tighten_frames.py --input ... --output ... --manifest ... --contact ...
```

The intro frames are read-only copies from the previous investigation cache
(`/tmp/paneskin-session-memory/frames`); see `frames-sha256.json` for the
content hashes. A missing temp cache can be rebuilt only from the original
Agent Bloom theme/cache, not by this evidence directory alone.

Run examples:

```sh
PY=/Users/ghot/repo/own/agent-bloom/.venv/bin/python
export PYTHONDONTWRITEBYTECODE=1
$PY -I -u /tmp/paneskin-followup/scripts/run_ondemand.py immediate 924 --rounds 3
$PY -I -u /tmp/paneskin-followup/scripts/run_ondemand.py immediate 1848 --rounds 3
$PY -I -u /tmp/paneskin-followup/scripts/run_alt_sizes.py
$PY -I -u /tmp/paneskin-followup/scripts/run_tight_terminal.py intro full memory --rounds 3
$PY -I -u /tmp/paneskin-followup/scripts/run_tight_terminal.py intro full play --rounds 1
$PY -I -u /tmp/paneskin-followup/scripts/run_idle_cycle.py full --seconds 300 --cycles-after 10
$PY -I -u /tmp/paneskin-followup/scripts/run_input.py baseline
```

Every GUI driver calls the lab preflight, which refuses to start when
`CGSSessionScreenIsLocked` is set or memory free is below 20%. Each key group
starts its own dedicated Ghostty and tmux server (`-L paneskin_mem_*`), and
uses only its own image IDs. It does not touch the user's tmux server, panes,
Ghostty config or caches.

## Known blockers

- The screen locked at 02:30: first tight-idle and input/static attempts are
  under `raw/blocked/`. It unlocked at 09:50; the rerun data (input, static,
  pause, stall, cycles, visibility, two-client, tight idle) are in `raw/` and
  `summary/p0cd-p1-summary.json`. The old invalid tight-idle run was moved to
  `raw/blocked/`.
- `screencapture` permission was available in this pass; selected window
  captures are in `visual/`. The old investigation's Screen Recording blocker
  no longer applies to this pass.
- tmux passthrough has no KGP replies; host ack is not screen presentation.

## Cleanup

Raw run directories were compressed into `raw/`; the full-resolution run
directories (including 1900×2072 window screenshots) were removed from
`/tmp/paneskin-followup/runs`. The prepared frames remain in
`/tmp/paneskin-followup/frames` (about 54 MiB) for reproduction; scripts and
summaries remain in `/tmp/paneskin-followup`. The previous investigation's
`/tmp/paneskin-session-memory` and `/tmp/paneskin-cache-investigation` were not
deleted or modified. No user image, placement or tmux server was touched.
