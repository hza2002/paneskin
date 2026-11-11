# Experimental terminal observation — 2026-11-12

This checkpoint adds private predictions to `graphics-lab`, not trusted cells,
application adapters, target modification, or live graphics admission. Default
builds do not include vt100/vte/vtparse. Received output and successfully written
output have independent models. Resize advances both epochs before the child
geometry update. Initial screen state, resize, unsupported semantics, non-ASCII
width and incomplete callbacks remain explicit uncertainty; damage is unknown.

## Resource boundary

Admission limits: 200 rows, 500 columns, 20,000 current cells, zero scrollback,
16 KiB per feed, and REP count at most 256. Each model processes 16-byte steps
with a soft two-millisecond whole-feed elapsed budget. Budget loss permanently
drops that prediction for this session; framing and original byte forwarding
continue. A later valid resize cannot reconstruct discarded stream state.

Independent review found that vtparse preflight could miss REP after malformed
UTF-8 (`A C2 ESC [ 65535 b`) while vt100 executes it. The regression failed on the
first implementation and passes with the corrected preflight using the same
pinned vte 0.15.0 parser, features and input chunks as vt100. A per-window REP
counter also failed to bound a whole read, including repeated clear/reset work.
Whole-feed elapsed checks replace that counter. Tests inject elapsed clocks for
repeatable cutoff assertions; semantic fixture tests use a zero clock.

The elapsed budget is not preemptive. One bounded step, model destruction,
remaining syntax framing and scheduler delays can exceed it. Two models each
have a budget; these measurements are not an end-to-end input-latency guarantee.
Resize and allocation remain separately bounded by admitted geometry, not the
feed timer. Current cell count is not a retained allocator-capacity guarantee.

## Reproduction

The standalone harness includes the exact runtime source files. It uses a counting
allocator to measure requested live/peak heap bytes; these are not RSS or total
session memory. Source hashes and platform/compiler are in `manifest.json`.
Inputs are allocated before measurement. Two models represent received/committed
streams; subsequent drop deltas show whether each grid remained allocated.

```sh
cargo run --release --offline --locked \
  --manifest-path /Users/ghot/repo/own/paneskin/docs/evidence/terminal-observation-2026-11-12/Cargo.toml
```

`results.jsonl` records the measured run on macOS/aarch64, Rust 1.98.0.
Construction cases are ordered 30×100 then 40×500. Each enters alternate screen,
then repeats legal 200×100 → 40×500 resizes twenty times.

| Observed case | Two-model result |
|---|---|
| 30×100 construction | 193,920 B retained; alternate screen adds 193,920 B |
| 40×500 construction | 1,282,560 B retained; alternate screen adds 1,282,560 B |
| After extreme legal resize sequence | 2,585,600 B retained (about 2.47 MiB), both starting geometries |
| 4 MiB unterminated OSC / APC / DCS | No additional requested heap; both grids retained |
| 16 KiB clear / reset / REP storm | 4.24 / 4.24 / 4.06 ms; both grids dropped |
| Malformed UTF-8 high REP | 2.42 µs; both grids dropped before repeat execution |
| Actual Claude fixture | 0.75 ms total replay; both grids retained, 861,184 B final |
| Actual Codex fixture | 2.05 ms total replay; both grids retained, 1,775,104 B final |

These are individual observations, not percentiles or universal guarantees. The
long-control-string durations cover all 4 MiB, across 256 feed calls per model.
Allocator capacities survive resize; retain this distinction in future budgets.
No title/string content is accumulated with the reviewed dependency feature set.

## Verification boundary

Six reviewed CLI fixtures compare every original output event and resize/action
checkpoint against archived vt100 fingerprints, with original, one-byte and
seven-byte fragmentation. They cover text/width, cursor and alternate screen,
not styles, exact intermediate damage or actual pixels. The different-library
resize disagreements in the original reports remain unresolved truth boundaries.

Dependency feature checks pin vtparse's no_std profile and disable vt100/vte
allocation-enabling default features. Tests reject version, feature, duplicate
and unresolved-node drift. The experimental model remains internal/test-readable;
no public adapter or theme format is introduced.

## Frozen-source validation

An independent detached worktree based on `109225c` received only the scoped
runtime, feature-gate and fixture files. Its final content snapshot is identified
in `verification.json`. All 142 Rust tests, Clippy (all targets/features), both
build profiles and 21 private-PTY scenarios per profile passed. Parser-feature
checks, three checker tests, Rust formatting and Python Ruff checks passed.
Initial formatting failures were corrected and affected checks rerun. No user's
terminal, existing sessions, or old repository was used by these checks.

Cargo-deny advisories/sources passed offline against the available advisory
cache; this is not a refreshed online vulnerability audit. New library metadata
uses permissive licenses (vt100 MIT, vte Apache-2.0 OR MIT). Default dependency
graph inspection confirms the observation libraries remain absent.

Independent adversarial review tested 20,736 malformed-input variants: all
15,192 high-REP cases were rejected, with no reproduced bypass. REP, clear, RIS
and alternate-screen-clear storms all stopped prediction under the soft budget.
The reviewer found no remaining blocker for this experimental, non-authorizing
slice. Linux execution, actual renderer agreement, long-lived multi-session cost
and D61 end-to-end latency remain separate acceptance gates.
