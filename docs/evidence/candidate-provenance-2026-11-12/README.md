# Sparse title-cell provenance experiment

2026-11-12. Independent research against the frozen adapter-candidate and
direct-ASCII provenance results. No runtime or previous research tool is changed;
there is no terminal writer, query, live TUI invocation or output replacement.

## Question and result

Can the current predicted title cells be tied to one exact already-verified
ASCII source range, rather than guessed from the nearest matching brand string?
The inputs contain 17 tentative title snapshots and 29 direct brand ranges.

**Baseline: 0 mapped, 17 unknown, 0 unavailable.** Preserved unchanged in
`baseline-results.json`, `baseline-verification.json` and `baseline-tests-green.txt`.
Baseline source is `src/main.rs` at commit
`eed43cb65c7ae7d7e2b49fc5325d4b13e9fe7216`, verified by its archived source hash.

**Limited locality revision: 3 mapped, 14 unknown, 0 unavailable.** `results.json`
contains this revision. Unknown means this tool has not proved the source range
currently owning every predicted title cell; it does not prove absence of origin.
The three positive mappings remain hindsight, pinned-model observations only.

An initial less-conservative version also mapped three snapshots, but independent
review found incorrect tags through partial scrolls despite unchanged title text.
That version remains rejected. This revision adds only the separately justified
interior-other-row Print condition below, retains all partial-scroll/REP negatives,
and does not validate or revive the earlier unsafe algorithm.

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
7501), DCS/APC, REP, resize, screen switches, non-simple ASCII printing clear all tags. Unicode printing clears all tags
unless the exact interior-other-row condition below holds. LF/VT/FF also clear all tags: cursor rows and the
`on_scroll` callback are not a complete scrolling oracle. No tags are transported
through scrolls, resizes or other complex effects. An opaque control ending
without a vte callback still clears tags when the independent framer returns to
ground; an unfinished control vetoes final mapping.

### Limited Unicode locality condition

A single classified Print may retain existing tags, never assign Unicode tags,
when its pre-operation row differs from the title row, checked `col + 2 < columns`,
post-operation row is unchanged, post column minus pre column is in 0..=2, framing
is ground, and the existing outer checks detect no multiple callback, scrolling
or active-screen switch. Geometry is fixed during this one-byte model step.
This also covers an interior combining mark; no independent width table is added.
Invalid/incomplete UTF-8 source prefixes retain the existing fail-closed admission.

Proof is restricted to the exact local dependency vt100 0.18.1 (Cargo.lock):
`src/screen.rs` `calculate_width` (849–879) caps effective positive width at two;
`text` (1068–1151) calls `col_wrap(width)` before positive printing; `grid.rs`
`col_wrap` (855–885) returns without scrolling inside that margin. Zero-width
append can widen its previous base cell, but its `col_wrap(1)` also returns and
`wrap_widened_cell` (922–947) cannot cross rows. `text_cleanup` (951–1024) modifies
only neighboring columns on the same base row. Therefore no title-row cell is
written by this operation. Pre/post equal title text alone is not sufficient:
same-character overwrite and duplicate-title scrolls are existing counterexamples.
The source-file hashes used for this proof are recorded in `verification.json`;
this proof says nothing about Ghostty or another emulator's Unicode behavior.

Tests cover interior box/alert/wide/combining/VS16 output; wide-start,
wide-continuation and neighboring wide cleanup; the strict margin's accepted and
rejected sides; same-row rejection; right-margin VS16 and wide wrap; caller
fragmentation 1/2/7/16; and all prior partial-scroll, ASCII-wrap, REP and opaque
control negatives. These caller-chunk tests still feed the classifier and model
canonical one-byte steps inside each chunk. They do not prove equivalence to the
current runtime observer's 16-byte parser processing. No LF/VT/FF, OSC or unknown-control whitelist was expanded.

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

Twenty-five tests pass: 17 research tests and eight reused framing tests. Tests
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
  offsets 12..24 wrongly survived. The baseline correction cleared tags on all
  vertical controls and Unicode. The limited locality revision still clears tags
  for these scroll/wrap cases. The ASCII-wrap regression also passes.

Pinned parser agreement is needed for work admission, but callback availability
and cursor changes do not prove complete mutation/damage coverage. The outcome
establishes a current provenance limitation, not target ownership, frame commitment,
source suppression, presentation safety or a reason to change the product contract.

## Recognition-cut extension (2026-11-25)

The current source also provides `--recognition-cuts`; see the [new evidence](../recognition-source-cut-2026-11-25/README.md).
This directory's `verification.json` describes the historical source at c2ce7f0;
its source hash is not the current extended program hash. The new directory's
SHA256SUMS identifies the extended source. Reproducing this directory's older
report requires its frozen source; the extended source produces the updated
`historical-replay.json` in the new evidence directory.

The 2026-11-25 follow-up extends the pinned-model locality proof to the exact
two-column boundary and the narrow DECSCUSR profile. Its new historical
checkpoint replay maps 12/17. The 3/17 report above remains archived against
its own frozen source. See [first-recognition follow-up](../recognition-source-cut-2026-11-25/README.md).
