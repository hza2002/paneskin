# Cache build investigation evidence

This directory contains the reproducible harness and raw measurements for
`docs/cache-build-investigation-report.md`. The measured project is the old
Agent Bloom worktree at `/Users/ghot/repo/own/agent-bloom`; it was treated as
read-only.

## Boundaries

- No change was made to Agent Bloom source files, theme sources, configuration,
  or existing user caches. Importing Python may update existing `__pycache__`
  bytecode; that is not source/theme/cache content.
- All build caches and generated frames are under
  `/tmp/paneskin-cache-investigation/`. They are not committed and are not
  part of the PaneSkin repository. They may be removed by the operating system
  or after review; the scripts regenerate them.
- No `.env`, token, session content, full environment dump, full process
  command line, or unrelated diff was read or recorded.
- No dependency was installed; all scripts used the project's existing
  `.venv` and Pillow.
- Measurements are headless (no TTY, no KGP upload, no real agent). The PTY
  test is a resource-contention proxy only.

## Environment

See `raw/environment.json` for the captured OS, CPU, memory, Python/Pillow
versions, git HEAD, worktree change count, and SHA-256 of every relevant source
file. The worktree was dirty at measurement time (173 changed/untracked
entries); `agent_theme/runtime/` and `examples/themes/huawei/` were untracked,
so the HEAD commit alone does not identify the measured code. Use the file
hashes.

Key facts: macOS 26.7.1 / Darwin 25.6.0, Apple M1 Max (10 cores), 32 GiB,
Python 3.14.7, Pillow 13.0.0, AC power. System load average was roughly 3.5-7
during the runs (WindowServer, input method, Claude, node, WeChat active); wall
times are therefore not idle-machine guarantees. CPU times are reported
alongside wall times.

## Scripts

Run from the Agent Bloom worktree with its virtual environment:

```sh
cd /Users/ghot/repo/own/agent-bloom
env -u TMUX -u TERM_PROGRAM -u AGENT_THEME_DEBUG -u AGENT_THEME_GLYPHS \
    -u AGENT_THEME_PALETTE -u AGENT_THEME_CELL_RATIO \
    .venv/bin/python /Users/ghot/repo/own/paneskin/docs/evidence/cache-build-investigation/scripts/<script>.py
```

| Script | Purpose |
| --- | --- |
| `capture_env.py` | Record environment and source hashes. |
| `run_clip.py` | One cold or warm clip preparation through the production `PreparedClipCache` path. |
| `run_matrix.py` | 3 cold + 3 warm repetitions for target/master at 30/60/120fps. |
| `run_static.py` | Cold/warm static-hero preparation (style cache + composition + static PNG encode). |
| `run_components.py` | Cold/warm logo and wordmark preprocessing separately. |
| `run_idle.py` | 60 live idle frames (render + PNG encode), the old project's uncached idle path. |
| `run_pack.py` | Simulation: existing PNG frames -> index/hash/pack -> validate (PaneSkin-like). |
| `run_worker.py` | End-to-end cold/warm through the real worker protocol (`warm_theme`). |
| `run_variants.py` | 60/120fps end-to-end validation using theme copies that change only `FRAME_US`. |
| `run_invalidation.py` | Hit/miss transitions for resize, fps, scheme, code, asset, corruption, version, missing. |
| `run_concurrent.py` | Two simultaneous first launches against one empty clip cache. |
| `run_pty.py` / `pty_child.py` | Fixed-rate PTY child; echo latency and output gaps with/without a build. |

`common.py` is shared setup. `run_variants.py` copies the Huawei package to
`/tmp/paneskin-cache-investigation/variants-worker/` and changes only
`FRAME_US` (16,667us for 60fps, 8,334us for 120fps); the original theme is not
modified. The variant hashes are recorded in each raw JSON and in
`raw/worker-variant/variant-summary.json`.

## Raw data layout

- `raw/environment.json` - environment and hashes.
- `raw/summary.json` - aggregated medians/min/max for the matrix and auxiliary runs.
- `raw/cli-warm-cold.json`, `raw/cli-warm-warm.json` - actual `agent-bloom cache warm` CLI runs with isolated XDG directories.
- `raw/clip/` - one JSON per matrix run and `clip-summary.json`.
- `raw/static/`, `raw/components/`, `raw/idle/`, `raw/pack/`, `raw/worker/`, `raw/worker-variant/`.
- `raw/invalidation.json`, `raw/concurrent/`, `raw/pty/`.
- `logs/` - driver stdout.

Every JSON keeps the exact command or inputs needed to reproduce that row, the
cache path, per-run wall/CPU/RSS, frame count, dimensions, and cache bytes.

## Temporary cache locations and retention

| Path | Approx. size | Retention |
| --- | ---: | --- |
| `/tmp/paneskin-cache-investigation/matrix` | 226 MiB | Kept for review; regenerate with `run_matrix.py`. |
| `/tmp/paneskin-cache-investigation/aux` | 32 MiB | Kept for review. |
| `/tmp/paneskin-cache-investigation/pack` | 106 MiB | Kept for review; contains generated PNG frames, not committed. |
| `/tmp/paneskin-cache-investigation/invalidation` | 80 MiB | Kept for review. |
| `/tmp/paneskin-cache-investigation/pty` | 85 MiB | Kept for review. |
| `/tmp/paneskin-cache-investigation/variants-worker` | 65 MiB | Kept for review. |
| `/tmp/paneskin-cache-investigation/concurrent` | 10.5 MiB | Kept for review. |
| `/tmp/paneskin-cache-investigation/{smoke,master-smoke,fps-smoke}` | 25 MiB | Early single-run smoke tests. |
| Total | about 661 MiB | Not committed; safe to delete after review. |

No generated PNG sequence or cache is committed to PaneSkin.
