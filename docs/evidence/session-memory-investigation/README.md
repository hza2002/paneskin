# Session-memory investigation evidence

Companion evidence for
[`../../session-memory-investigation-report.md`](../../session-memory-investigation-report.md).

Measured 2026-10-31 22:36-23:22 +0800 on macOS 26.7.1 / M1 Max / Ghostty
`1.4.0-HEAD+422e5221a` / tmux `3.8-fork+392782ae02ac`. The screen locked at
23:22:49; later GUI runs are invalid and are kept under `blocked/`.

## Contents

- `summary/summary.md`, `summary/summary.json`: aggregated snapshot tables and
  raw run metadata.
- `environment.json`: OS, hardware, versions, source hashes, tmux test config,
  frame cache location/size, blockers, cleanup state.
- `raw/<run>/`: primary terminal runs. `events.jsonl.gz` is the controller time
  series plus action markers; `host-*.jsonl.gz` is the per-pane host protocol
  log; `vmmap-*.txt` are the saved vmmap summaries; `cycles.json` contains the
  per-cycle restore/hide timings where applicable.
- `supplementary/`: early smoke/scale runs. Use only as supplementary; the
  scale run ended near the 22:50 screen lock.
- `blocked/`: failed or invalid runs (22:50-22:55 lock; an occluded-window run;
  the direct-ACK run blocked at 23:22). Their events document why they are not
  evidence for memory conclusions.
- `scripts/`: the experiment host/lab, per-scenario drivers, frame preparation,
  analysis, and Swift helpers for window order/activation/screen-lock state.
- `component-geometry.json`: source dimensions, alpha bbox and raw/PNG bytes for
  the multilayer test assets.
- `resolution-offline-metrics.json`: offline Pillow comparison of 924 vs 1848
  source tiers; not a terminal visual acceptance.
- `frames-summary.json`: frame counts/sizes prepared in the temp directory.
- `visual/README.md`: why no screenshots exist and the manual visual checklist.
- `cleanup.json`: what was removed and what remains in the temp directory.

Memory units: MiB for memory (`ps` KB/1024, footprint bytes/2^20); MB for PNG
transfer bytes. RSS is not exclusive physical memory. `phys_footprint` is the
primary process physical metric. IOAccelerator is the GPU texture region visible
to `vmmap`; there is no reliable separate total-GPU metric in this setup.

## What is measured vs inferred

Measured: Ghostty/tmux/host RSS and footprint; vmmap IOAccelerator/IOSurface/
MALLOC active/empty; host upload/place timings; playback sent/dropped/bytes;
system compressor/swap; 30-cycle restore command round trips.

Inferred (clearly marked in the report): per-layer CPU/GPU storage model, tight
vs full-canvas savings, 10x1848 budget, 5-second policy. Not measured: screens,
direct-Ghostty KGP ACKs, 5-minute observation, multi-client/detach, 120 fps,
30/50 sessions, Rust runtime.

## Reproduce

The drivers expect the temp workspace `/tmp/paneskin-session-memory` with
`scripts/` and `frames/`. The scripts in this evidence directory are copies.
Compile the Swift helpers and prepare frames first:

```sh
mkdir -p /tmp/paneskin-session-memory/{scripts,frames}
cp scripts/*.py scripts/*.swift /tmp/paneskin-session-memory/scripts/
swiftc -O /tmp/paneskin-session-memory/scripts/winlist.swift -o /tmp/paneskin-session-memory/scripts/winlist
swiftc -O /tmp/paneskin-session-memory/scripts/activate.swift -o /tmp/paneskin-session-memory/scripts/activate
swiftc -O /tmp/paneskin-session-memory/scripts/session_state.swift -o /tmp/paneskin-session-memory/scripts/session_state
# prepare_frames.py reads the existing cache at /tmp/paneskin-cache-investigation
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I /tmp/paneskin-session-memory/scripts/prepare_frames.py
```

Check the lock state before any GUI run:

```sh
/tmp/paneskin-session-memory/scripts/session_state   # CGSSessionScreenIsLocked must be 0
```

Example single-session runs (each launches its own dedicated Ghostty process
and tmux server; do not use a user pane):

```sh
cd /tmp/paneskin-session-memory
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I -u scripts/run_storage.py 924
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I -u scripts/run_background.py 1848
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I -u scripts/run_play.py 924 30 60
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I -u scripts/run_cycles.py retain 30 extended
PYTHONDONTWRITEBYTECODE=1 /Users/ghot/repo/own/agent-bloom/.venv/bin/python -I -u scripts/run_ten.py retain
```

The lab writes only under `/tmp/paneskin-session-memory` and the evidence
directory. It removes test processes and the test tmux server on exit. It does
not modify `/Users/ghot/repo/own/agent-bloom`, the user tmux server, the user
Ghostty config or user caches. `prepare_frames.py` reads the old cache and the
old repo read-only.

## Known blockers

- Screen locked at 23:22:49; new Ghostty instances become a ~74 MB process with
  no window and the command never starts. Do not interpret such a run as data.
- Screen Recording permission is absent; `screencapture` fails for display,
  rect and window captures. See `visual/README.md`.
- The tmux path cannot provide KGP replies for visible/display confirmation;
  host ack is write/command completion only.

## Cleanup

See `cleanup.json`. The raw run directories and the temporary Ghostty app copy
were removed after the compressed evidence and summaries were copied here. The
35 MiB prepared frames are kept under `/tmp/paneskin-session-memory/frames` for
follow-up; the pre-existing `/tmp/paneskin-cache-investigation` cache was not
deleted.

## Supplementary session (2026-11-01 00:00-00:29 +0800)

The screen unlocked at 2026-10-31 23:42:38 +0800. The following runs were
then completed with 10-second baselines and compressed into `raw/`:

- storage 924 and 1848: 3 independent rounds each.
- 10-session `retain` and `release`: 3 rounds each.
- 10-session all-seen `retain` and `release`: 2 new rounds each, plus the
  earlier single round (ranges in `summary/supplementary.md`).
- 5-minute 924@30 playback with one hidden released session (9000 frames,
  0 dropped, hidden host frame count 0).
- Direct Ghostty `q=0`: replies observed for `a=t`, `a=f,r=2` and `a=p`;
  no replies for `a=a`, `d=i` or `d=I`. This confirms terminal processing,
  not screen visibility. See `raw/direct-1793463024/host-direct.jsonl.gz`.
- Multilayer full-canvas vs tight-bounds: one run each. Full footprint
  +31.5 MiB, tight +4.8 MiB; no screenshot.
- Scripts added: `run_multilayer.py`, `run_play_5min.py`; `kgp_host.py` now
  sets stdin raw so direct KGP replies can be read.

The test window often reported `window_order.front=false` while tiled side by
side with the user's window. Three-round memory curves were stable and no
drawable release occurred in those runs, so `front=false` is not treated as
occlusion. One supplementary retain run lost its drawable at the final
hidden-delete snapshot; that memory point is invalid and is not used.

Known remaining gaps: hidden-only 5-minute release (the 5-minute run combined
visible playback and one released hidden session), detach/no-client deletion,
multi-client visibility, pane zoom, 120 fps, 10x1848, 30/50 sessions, SSH,
Screen Recording/pixel visual acceptance, and Rust end-to-end.

## Further supplement (2026-11-01 00:30-00:44 +0800)

- Hidden-only 5-minute release (`raw/hidden5-1793464583`): five hidden
  924x814 two-frame images, no placement. Base 211 MB; loaded 246 MB;
  released 5 s 246 MB, 300 s 243 MB; MALLOC active 28.8 -> empty 43.1 MiB;
  IOAccel constant 107.0; all hosts frame count 0. The CPU image data did not
  return to the OS in 5 minutes.
- Detach single client (`raw/detach-1793464927`): detaching the only tmux
  client cleared the KGP image (IOAccel 110.1 -> 107.0, active -> empty);
  a subsequent no-client delete was a no-op; reattach did not restore the
  image. The host must re-upload/re-place on reattach.
- Two clients (`raw/twoclient-1793464980`): each terminal stored its own copy;
  client 2 IOAccel 58.8 -> 61.9 MiB after re-upload (+3.1 texture; 107.6 when
  front). Detaching client 1 left client 2 holding the image; delete reduced
  client 2 IOAccel 107.6 -> 104.5 MiB (-3.1). Client 1 was occluded during the
  run, so its exact baseline is not used.

Remaining gaps now: pane zoom, different-session/multi-client visibility logic,
120 fps, 10x1848, 30/50 sessions, SSH, Screen Recording/pixel visual
acceptance, idle separate acceptance, Rust end-to-end, and 3-round repeats for
the 30-cycle hide/restore test.

## Errata and follow-up (2026-11-01)

- The "not measured" list above is stale relative to the supplementary report:
  5-minute 924 playback, hidden-only 5-minute release, detach, two-client and
  direct q=0 were measured in the report's supplement. The remaining gaps are
  listed in the report, not in this short README list.
- `run_ten_seen.py` uploads all ten images first and deletes nine afterwards.
  It measures the release high-water mark, not an on-demand policy where the
  background never preloads. The old 62-100 MiB figures remain correct for that
  script but are not the PaneSkin on-demand budget.
- `prepare_frames.py` moves the main art by (+4,+2) in the full second frame but
  crops the tight frames independently. The old +31.5 -> +4.8 MiB comparison
  shows source-pixel storage savings, not motion-equivalent animation. See the
  follow-up report for a fixed union-bbox reconstruction and a regression.
- `kgp_host.py::playback_tick` skipped stale deadlines but selected source
  frames with `start_index + play_sent`, so skipped frames did not advance the
  content position. The follow-up host selects by accumulated active playback
  time. Old zero-drop playback runs are unaffected; the 1848@30 one-drop run
  has a slightly slowed content timeline and is not precise timeline evidence.
- "0 dropped" is a host send counter. No tmux KGP replies or per-frame screen
  evidence were captured in the old runs; do not read it as "zero display
  frames dropped".
- Follow-up report: `../../session-memory-followup-report.md`; follow-up
  evidence: `../session-memory-followup/`.
