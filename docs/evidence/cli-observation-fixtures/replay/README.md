# Offline CLI observation replay

Research date: 2026-11-11. This standalone workspace does not modify PaneSkin
runtime/dependencies, execute a CLI, access a current terminal/session, or send
terminal queries. Inputs must be explicitly authorized, reviewed sanitized
`*.events.json` fixtures. The supplied results use only the root-reviewed Codex
and Claude recordings, never the initial private unsanitized capture.

## Reproduce

The tool uses Python standard libraries and pinned Rust avt 0.20.0, vt100 0.18.1
(default features disabled), serde_json 1.0.154 and sha2 0.10.9. Cargo.lock fixes
transitive versions. The latter two are already mature workspace dependencies;
this adds no runtime dependency. Offline commands require the packages cached.

```sh
python3 REPLAY_TOOL/reproduce.py \
  --fixtures REPO/docs/evidence/cli-observation-fixtures/codex \
  --output /tmp/new-private-codex-replay --compact
python3 REPLAY_TOOL/reproduce.py \
  --fixtures REPO/docs/evidence/cli-observation-fixtures/claude \
  --cases trust-resize --output /tmp/new-private-claude-replay --compact
python3 REPLAY_TOOL/reproduce.py \
  --fixtures REPO/docs/evidence/cli-observation-fixtures/claude \
  --cases main-resize-exit --output /tmp/new-owner-claude-replay --compact
python3 REPLAY_TOOL/reproduce.py \
  --fixtures REPO/docs/evidence/cli-observation-fixtures/codex \
  --cases brand-reply --output /tmp/new-private-brand-replay --compact
python3 -m unittest discover -s REPLAY_TOOL -p test_prepare.py
cargo test --offline --locked --manifest-path REPLAY_TOOL/Cargo.toml
cargo clippy --offline --locked --all-targets \
  --manifest-path REPLAY_TOOL/Cargo.toml -- -D warnings
```

Replace REPLAY_TOOL/REPO with actual paths; output directories must be new.
`--cases NAME...` permits other explicit simple filename stems. `--compact`
retains original.json, manifest.json and summary.json; fragment reports and
binary plans are generated, compared, then removed. Omit it to inspect every
variant privately. The tool never prints predicted screen text; console output
contains structural counts/booleans only. Reports default to 0600 in 0700 dirs,
use exclusive creation and cannot overwrite prior results.

## Exact observation and prediction boundary

Observed: application output bytes, source read boundaries, resize events, and
root-scripted action timestamps in the reviewed input recording. The first three Codex PTY captures
used synthetic terminal replies; the headless Claude trust capture had no
responder. The owner-run Claude and Codex main-interface captures forward real Ghostty
replies without recording them. None includes a screenshot or pixel-level oracle.

Predicted: two headless text/cell-width grids, cursors, alternate-screen kind and
avt dirty rows. The report explicitly sets screen_present_verified=false,
region_authorized=false, library_selected=false and initial_cells_known=false.
Equality is not proof of correct pixels, styles, input behavior, safe regions,
query ownership, complete terminal state or terminal-library selection.

Only `kind=output` bytes feed models. Resize events call each library's resize.
Synthetic replies, input/actions, stop events and notes never become output.
Scripted actions contribute numeric checkpoint markers only; their text is not
fed or copied. Timings remain in the source fixture but do not run a model clock.
A before_scripted_action checkpoint contains all preceding captured output; it
is a useful intervening screen, not proof that the real terminal was stable.

Python `codecs` performs strict incremental UTF-8 decoding across arbitrary byte
fragments for avt (which accepts str/char). vt100 receives the original bytes.
Invalid or trailing incomplete UTF-8 publishes only a failed manifest and **no
model plan**. There is no lossy replacement. C1 handling and unknown control
semantics are still independent trust questions.

## Comparison granularity and size

Each original output event is checked after all its internal fragments complete.
Refragmentation changes only those internal chunks (1 or 7 bytes); original event
boundaries and resize/action order remain intact. Every such event stores both
cell-grid SHA-256 values, cursor, screen kind, intermediate dirty-row union,
model-pair difference count and first differing cell coordinate. This detects
transient states even when the final screen returns to an earlier state.

Cell SHA-256 covers JSON-encoded per-cell text and width, including wide tails
(normalized to empty text/width zero) and blank cells. It does not cover style,
scrollback, hidden modes, soft-wrap flags or terminal presentation. These are
research fingerprints, not public cache identities or a trusted observation API.

Resize before/after, before each scripted action, and final checkpoints additionally
retain text rows. Full/repeated cell arrays are not stored; the tool can rebuild
them from the recording. Stored text strips only trailing ordinary spaces.
Dirty union comes from avt's action-time callbacks, not final grid differences;
vt100 explicitly reports damage_available=false. Cursor-only motion is not dirty.

Control summaries contain numeric CSI descriptors, selector/count-only OSC
metadata and supported avt action categories, never title/OSC payload text.
Known query candidates include DA/DSR, queried XTWINOPS, DECRQM-like p, kitty-u
and OSC question-mark payloads. Unsupported APC/DCS/filtered controls are not
fully exposed by these two libraries: complete=false is intentional. Print-run
counts depend on fragmentation; print-character counts do not imply visual width.

Research limits: 8 MiB event input, 256 KiB decoded output, 20k source events,
20k viewport cells, bounded resize checkpoints, 16 MiB binary plans, 64 MiB
encoded reports. These are tool admission bounds, not PaneSkin resource promises.

## Frozen results

The archive includes source/lock/scripts and `results-codex` / `results-claude`.
Build output and regenerable binary plans are excluded. Reports retain compact checkpoints and event fingerprints; plans are regenerable.

| Reviewed fixture | Observed output | Output-event checks | Full text checkpoints | Two-model result |
|---|---:|---:|---:|---|
| Codex startup-resize | 5,434 B | 70 | 6 | All event/checkpoint text cells, cursor and screen kind equal |
| Codex menu-resize-exit | 8,623 B | 91 | 9 | All equal, including transient menu interval |
| Codex brand-reply | 13,662 B | 217 | 6 | All checked cells, cursor and screen kind equal; header leaves viewport while transcript retains brands |
| Codex main-menu-resize-exit (owner-run Ghostty) | 43,359 B | 181 | 16 | All checked cells, cursor and screen kind equal, including transient menu |
| Claude trust-resize | 3,607 B | 11 | 6 | Event 8 immediately after resize differs: 343 cells / 7 text rows; first col 1,row 0; cursor and screen kind equal |
| Claude main-resize-exit (owner-run Ghostty) | 10,271 B | 52 | 12 | Trust-dialog resize event 13 differs: 434 cells / 7 rows, persisting through output event 14; main-interface checkpoints agree |

For all six cases each model's original/1B/7B replay agrees at **every original
output event and full checkpoint**. avt dirty-row unions and vt100 callback counts
also agree across fragmentation. Claude's later output restores equality, but
that does not erase the immediate-resize negative case. Retain this mismatch as
evidence for revoking observation trust on resize until a validated redraw.

The menu case preserves before-action snapshots at source indices 59, 66 and 88;
consecutive model cell states differ, so a short-lived menu is not lost by only
checking the final screen. No model or image ledger was acknowledged by this tool.

Known query candidates: 7 in each headless Codex case, 3 in headless Claude trust-resize,
and 26 in owner-run Claude main-resize-exit. Codex emits
36/36, 40/40 or 177/177 sets/resets of mode 2026 according to vt100's unhandled CSI
callbacks; neither grid's agreement implements synchronized-display semantics.
The Session's separate trust/syntax monitor remains necessary.

The synthetic conversation also exposes a capture-fidelity concern: fixed-origin
CPR disagrees with both inferred cursors, and later incremental output leaves an
unintended-looking word in both grids. See the [event-level trace](../REPORT.md#capture-fidelity-limit-found-in-the-conversation-case).
Model agreement must not be promoted to positive target admission; faithful
terminal feedback and actual renderer comparison remain necessary.

## Verification

- Five Python tests: incremental split UTF-8, ignored reply/action bytes,
  private permissions, invalid/truncated UTF-8, missing/oversized geometry.
- Three Rust tests: known-good ASCII, known-bad combining mismatch, malformed
  plan/UTF-8 rejection, and X→Y→X transient event detection despite final equality.
- Rust Clippy -D warnings and Python Ruff check/format pass for the tool.
- No runtime/library choice, adapter target inventory, RegionLease, graphics
  activation or performance/visual acceptance follows from this replay.
