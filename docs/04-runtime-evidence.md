# Runtime evidence

Captured 2026-10-31 from the old `agent-bloom` worktree and its prototypes.
Evidence only; the old worktree is dirty and not the v2 baseline.

## Environment

| Item | Value |
|---|---|
| Terminal | Ghostty `1.4.0-HEAD+422e5221a` |
| Multiplexer | tmux `3.8-fork+392782ae02ac` |
| tmux passthrough | `allow-passthrough=all` |
| Old test suite | 761 tests pass; env-sensitive; not a v2 acceptance run |
| SSH | not tested |

## KGP playback

**OBSERVED**

- Two-slot frame editing (`a=f` non-current slot, then `a=a` select) was clean
  in the tested Ghostty/tmux path. 120fps felt smoother than 60fps on a 120Hz
  display.
- Uploading into the current slot can expose a partial large upload; write the
  non-current slot first.
- Image+placement swapping flashed at the swap; it is not the primary path.
- Native tmux 3.8 KGP rejects `a=f`, `a=a`, `a=c` and non-zero
  `U/P/Q/H/V`; passthrough is required.
- Current host policy is `max_updates_per_second=60`. A controller-level
  override to 120 exists and is unit-tested, but no end-to-end 120fps host
  latency test exists.
- Host packet construction to `/dev/null` was ~0.05ms/frame; this measures only
  host packet production, not terminal decode/display, tmux or SSH.

## Multi-placement

**OBSERVED**

- Two direct `a=p` placements with distinct image IDs display simultaneously;
  z-order and cleanup are controllable.
- During resize, cell-anchored placements can reflow independently; one image
  can briefly jump.
- Withdraw both images, use synchronized update, and wait ~200ms for a settled
  size removed the visible jump in one Ghostty/tmux observation. This is not a
  terminal matrix.
- Immediate per-layer replay during `SIGWINCH` is unsafe.

**INFERRED**

- Multi-placement must be a scene transaction, not independent layer updates.
- A composed single-image fallback is required where multi-placement is
  unstable.

## High-reference scaling

924×814 target vs 1848×1628 (2×) master. Mean absolute RGB difference and
percentage >32, composited on dark background.

| Sample | nearest mean | Lanczos mean | Lanczos >32 |
|---|---:|---:|---:|
| static | 1.247 | 1.408 | 1.054% |
| components (flower+wordmark) | — | 1.069 | 0.591% |
| 800ms code condensation | 17.054 | 17.036 | 14.72% |
| 1600ms | 1.640 | 1.785 | 1.31% |
| 2400ms | 1.373 | 1.536 | 1.12% |

At 600×528 the 800ms nearest result was 0.146 but bilinear/Lanczos were about
3–5; at 400×352 all 800ms modes were about 20. The result is sensitive to code
grid/downscale alignment.

**INFERRED**

- Static art, flower, wordmark and settled frames scale acceptably.
- Code condensation is resolution-sensitive: a 2× master has a denser code
  pattern, so downscaling does not reproduce the 1× pattern. This is a content
  issue, not a resampler bug. It needs a display-space overlay or an explicit
  acceptance of the changed pattern.

## Frame budgets

924×814, 2.95s intro. `prepared` = compressed PNG disk; `native` = raw
`W×H×4×frames`; `MB/s` = compressed PNG + base64 at the given rate.

Target:

| fps | frames | prepared MB | native raw MB | MB/s |
|---:|---:|---:|---:|---:|
| 30 | 89 | 3.6 | 267.8 | 1.6 |
| 60 | 177 | 7.2 | 532.5 | 3.2 |
| 120 | 354 | 14.4 | 1065.0 | 6.5 |
| 144 | 425 | 17.3 | 1278.6 | 7.8 |

2× master:

| fps | frames | prepared MB | native raw MB | MB/s |
|---:|---:|---:|---:|---:|
| 30 | 89 | 7.8 | 1071.0 | 3.5 |
| 60 | 177 | 15.6 | 2130.0 | 7.0 |
| 120 | 354 | 31.2 | 4260.1 | 14.1 |
| 144 | 425 | 37.4 | 5114.5 | 16.9 |

At 400×352, 144fps native is about 239MB; 2× master about 957MB.

**INFERRED**

- Native full framesets are limited to small/low-rate cases; 924×814 exceeds a
  typical 320MB terminal budget at 60fps.
- Prepared PNG/client streaming keeps terminal memory near two frames and is
  the only plausible large-image high-fps path.
- 144fps high-ref ~16.9MB/s is not a safe WAN default.
- Pre-render at 924×814 was roughly 8s at 144fps target and 20s at 2× master,
  one-time.

## Gaps

No full terminal/version matrix, SSH/WAN run, 120fps high-ref host-latency run,
long-duration multi-layer memory test, generic blank-space prototype, or
PaneSkin implementation.
