# Sparse title-cell provenance experiment

2026-11-12. Independent research against the frozen adapter-candidate and
direct-ASCII provenance results. No runtime or previous research tool is changed;
there is no terminal writer, query, live TUI invocation or output replacement.

## Question and result

Can the current predicted title cells be tied to one exact already-verified
ASCII source range, rather than guessed from the nearest matching brand string?
The inputs contain 17 tentative title snapshots and 29 direct brand ranges.

**Final result: 0 mapped, 17 unknown, 0 unavailable.** The narrow conservative
profile does not retain enough information through the actual output sequences
to establish those origins. Unknown does not mean that a title has no source or
that it cannot eventually be supported. It means this tool has not proved which
source range currently owns every predicted title cell.

An initial less-conservative version mapped three snapshots. Independent review
found partial-scroll cases that made its retained tags wrong even though the
final title text was unchanged. Those initial counts are not accepted evidence;
`results.json` contains only the corrected conservative run. Rules were not
broadened to manufacture positive matches.

## Algorithm and exact scope

The title rectangle is known in hindsight from an already-recognized checkpoint.
Replay starts at the beginning with that future rectangle already selected. Even
a positive model-cell/source match would not show that a live candidate could be
registered in time, that its source bytes remained uncommitted when context became
known, or that its first frame could be replaced. No live adapter/source binding
is implemented. A later Session event-order experiment must measure those facts.

Each candidate is replayed independently with pinned vt100 0.18.1 and vte 0.15.0,
both with default features disabled. The only provenance ledger is 11 or 12
`Option<source-byte-offset>` tags for that candidate's one-row title rectangle.
There is no second grid or tag-moving reflow implementation. vt100 owns all
screen/cursor semantics.

The source and independent classifier receive the same individual bytes as the
model. Only a single direct printable-ASCII action, same-row cursor increment by
one, matching model destination text and no detected scrolling/screen switch can
assign a tag. Writing the same letter again updates its tag even when a final
cell diff would be empty. Wide-cell cleanup invalidates retained row tags before
such a write; the tool does not assign tags to Unicode output.

Final mapping requires all of the following:

1. Current model text exactly equals the candidate title, with single-width cells.
2. Every title tag exists and the current offsets are strictly consecutive.
3. That exact range and needle equal one of the frozen direct-ASCII findings.
4. The original output bytes in the range still equal the title.
5. The reused framing observer does not report an incomplete sequence.

The framer is included unchanged from runtime with vtparse 0.7.0's no_std profile.
Its source hash is bound at compile time and checked against the repository path.
It is only an additional veto, never work preflight or terminal-write authority.
A complete UTF-8 validation covers both the whole bounded source case and the
selected output prefix; no lossy/incremental replacement decoder is duplicated.

## Retention and invalidation profile

The following operations can retain tags because their pinned-model effects do
not move or overwrite existing model text. This is not a claim about terminal
pixels, style visibility, harmlessness on arbitrary terminals or application input.

| Retained operation | Exact profile |
|---|---|
| C0 | BEL, BS, TAB, CR; detected model scrolling still vetoes |
| ESC | No intermediate/ignore: `7`, `8`, `=`, `>` |
| CSI cursor/style | No intermediates/ignore: `A B C D E F G H f d` and backtick; SGR `m` |
| CSI query/input protocol | No intermediates: `n c`; `?`/`>` with `n c`; `?`/`>`/`<` with `u`; `?$`/`$` with `p`; `>` with `m` and first parameter 4 |
| Private mode h/l | `?` and only singleton parameters from 1, 9, 25, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1015, 2004, 2026 |

Simple EL modes 0/1/2 invalidate only tagged cells in the affected interval on the
current row. All other erases, unknown operations, OSC (every selector, including
7501), DCS/APC, REP, resize, screen switches, non-simple ASCII printing and every
non-ASCII print clear all tags. LF/VT/FF also clear all tags: cursor rows and the
`on_scroll` callback are not a complete scrolling oracle. No tags are transported
through scrolls, resizes or other complex effects. An opaque control ending
without a vte callback still clears tags when the independent framer returns to
ground; an unfinished control vetoes final mapping.

Before the model executes REP, work admission independently canonicalizes its
first parameter/default and ignores vte's `ignore` flag exactly as vt100 does.
Counts above 256 reject the prefix. Semantic uncertainty can still classify the
operation as unknown; it cannot bypass work admission.

## Input identity and prefix boundaries

The tool verifies the frozen candidate results hash, candidate/source-provenance
recording hashes and ordinary archived prediction hashes/checkpoint identities.
Normal `before_resize` and `before_scripted_action` snapshots exclude that source
event; `prefix_final` includes the indicated event. Recorded geometry revisions
and resulting model dimensions must agree. Original keyboard-action dispatch,
actual writer commit and terminal presentation were not collected here.

The two candidate-menu prefixes retain their source-event lineage. Their prefix
JSON SHA-256 is reproduced from original raw JSON values while preserving numeric
spelling/object order and the producer's Python-default separators. A test checks
this without reparsing floating-point values. The prefix prediction reference is
bound through the frozen candidate report; the new tool independently replays its
source and verifies the current target text, not the older full-grid fingerprint.

Bounds: 1 MiB per JSON input/result, 20,000 source events, 256 KiB output bytes,
200 rows/500 columns/20,000 model cells, zero scrollback and at most 32 ASCII title
cells. These are offline research admissions, not runtime latency guarantees.

## Reproductions and regressions

Use this complete command; it writes only a new private scratch result and prints
structural counts:

```sh
candidate_review_root="$(mktemp -d /tmp/ps-candidate-provenance.XXXXXX)" &&
cargo run --offline --locked \
  --manifest-path /Users/ghot/repo/own/paneskin/docs/evidence/candidate-provenance-2026-11-12/Cargo.toml \
  -- /Users/ghot/repo/own/paneskin "$candidate_review_root/results.json" &&
cargo test --offline --locked \
  --manifest-path /Users/ghot/repo/own/paneskin/docs/evidence/candidate-provenance-2026-11-12/Cargo.toml &&
cargo clippy --offline --locked --all-targets \
  --manifest-path /Users/ghot/repo/own/paneskin/docs/evidence/candidate-provenance-2026-11-12/Cargo.toml \
  -- -D warnings
```

Twenty-three tests pass: 15 research tests and eight reused framing tests. Tests
cover a same-named transcript occurrence, same-letter overwrite, erase/restore,
changed/restored text, row-local EL, SGR/cursor retention, source fragmentation,
scroll/resize/REP/unknown controls, unfinished control/UTF-8 prefixes and exact
prefix serialization. `tests-green.txt` records the passing run.

Two independent-review findings were reproduced red and corrected:

- `rep-overflow-red.txt`: `A ESC [ 65535` followed by forty `;1` parameters and `b`
  sets the parser ignore flag. The model still executes REP; semantic `Other`
  previously bypassed work admission. A separate same-parser count now rejects it.
- `partial-scroll-red.txt`: two same-named titles in rows 2/3 inside `CSI 2;4r`,
  followed by LF or a wide Unicode wrap on row 4, shifted the newer title into
  the tracked row. vt100 did not call `on_scroll` for this partial region, so old
  offsets 12..24 wrongly survived. Vertical controls and Unicode now clear all
  tags. The corresponding ASCII-wrap regression also passes.

Pinned parser agreement is needed for work admission, but callback availability
and cursor changes do not prove complete mutation/damage coverage. The outcome
establishes a current provenance limitation, not target ownership, frame commitment,
source suppression, presentation safety or a reason to change the product contract.
