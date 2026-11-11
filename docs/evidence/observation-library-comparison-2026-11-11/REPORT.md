# avt / vt100 narrow observation comparison

Date: 2026-11-11, local macOS ARM64; exact environment in `environment.json`.
Scope: scratch-only synthetic replay and requested-allocation measurements.
No PaneSkin runtime/dependency changes, old repository access, real terminal,
application process, user session, credential or transcript access.

## Decision / inference

Do **not** select a new runtime grid library from these probes. avt 0.20.0 is a
stronger candidate for action-time dirty observation, but not a trusted drop-in:
ordinary combining text immediately changes its inferred columns. vt100 0.18.1
handles that simple example, but still lacks intermediate damage and the modes
already documented in the earlier bounded-framing research. Neither candidate
passed differential replay against actual Claude/Codex output and Ghostty.

The next useful unit is an explicit opt-in fixture capture followed by **offline
replay of those exact bytes and resize events** against both candidates. Retain
vt100 as the accepted architecture's baseline candidate, not as an enabled safety
authority. Do not patch either library into a custom emulator to make fixtures pass.
A library change should follow the actual mismatch/coverage report.

## Reproduction and provenance

`Cargo.toml`, `Cargo.lock`, `src/main.rs` and `results.txt` are self-contained.
Run `cargo run --locked --manifest-path PATH/Cargo.toml`; optionally use
`--offline` after fetch. No terminal output escapes are emitted: all sequences
are passed to headless libraries and Debug-escaped in stdout. Compare stdout to
`results.txt`. No network API or application is called by the executable.

Pinned experiment: avt 0.20.0, vt100 0.18.1 with default features disabled,
unicode-width 0.2.3. This differs from the previous research's unicode-width
version; preserve each lockfile rather than treating them as identical profiles.
The crates.io API reports avt 0.20.0 published on 2026-11-04; see
`release-metadata.json`. `source-sha256.json` names inspected published files.
The docs.rs `latest` page returned stale 0.19.0 during this research, so release
metadata and downloaded 0.20.0 source were checked directly.

Primary sources (tagged official source, not secondary summaries):

- [avt 0.20.0 manifest](https://github.com/asciinema/avt/blob/v0.20.0/Cargo.toml): Apache-2.0, Rust 1.86, only unicode-width as a normal dependency; no native/TUI stack.
- [Observer](https://github.com/asciinema/avt/blob/v0.20.0/src/observer.rs): before/after per operation, dirty ranges, cursor-only changes excluded, and eviction only at call end.
- [Terminal](https://github.com/asciinema/avt/blob/v0.20.0/src/lib.rs): str/char input, no byte input; default no history; primary reflow/alternate clipping on resize.
- [Line](https://github.com/asciinema/avt/blob/v0.20.0/src/line.rs) and [Cell](https://github.com/asciinema/avt/blob/v0.20.0/src/cell.rs): one char per cell; characters not classified as width 2 use width 1.
- [Parser](https://github.com/asciinema/avt/blob/v0.20.0/src/parser.rs): recognized DEC modes, fixed 32 parameters, 1024-byte OSC limit, ignored unsupported strings/modes.
- [Engine](https://github.com/asciinema/avt/blob/v0.20.0/src/engine.rs): both primary/alternate buffers allocated at construction.
- [vt100 0.18.1](https://docs.rs/vt100/0.18.1/vt100/): MIT; this experiment's full vt100 mode/combining limits are cross-referenced against the earlier repository evidence.

## Observations from executable probes

| Case | avt 0.20.0 | vt100 0.18.1 / consequence |
|---|---|---|
| X → Y → X at the same cell, final screen equal | Two dirty row notifications and intermediate Y visible to Observer.after | Final diff alone misses the touched region; vt100 exposes no equivalent write-damage callback |
| Cursor-only operation | Observer action hook sees it; dirty excludes it | A damage bitset alone cannot protect cursor/functional state |
| 1047 | Switches alternate/primary | vt100 ignores mode |
| 1048 save, move, restore | Restores original (2,1) zero-based cursor | vt100 leaves moved cursor (5,3) |
| 1049 entry from nonhome cursor | Keeps (2,1), then restores it on return | vt100 entry homes to (0,0); the candidates disagree, not a terminal equivalence result |
| DECAWM off at four columns | ABCDE becomes ABCE on row 0 | vt100 still wraps under the prior probe |
| 2026 start | Observer sees an empty Decset; text changes immediately in model | Actual mode number is filtered away; an independent monitor is required |
| Unknown DEC mode / APC graphics | Empty Decset / no APC action | Observer alone cannot declare all effects supported or safe |
| A + U+0301 + B | Combining mark occupies its own cell; cursor col 3 | vt100 cursor col 2 and combined cell; avt geometry differs on ordinary combining input |
| A中B | Wide head/tail, cursor col 4 | Both agree on this simple example, not a general grapheme guarantee |
| Woman + ZWJ + laptop + X | Cursor col 6, ZWJ consumes one cell | vt100 col 5; neither result establishes Ghostty grapheme fidelity |
| Primary 8→4→8 columns | Reflows, but no-history eviction loses ABCD in this concrete case | vt100 truncates to ABCD + 1234 and never restores EFGH |
| Alternate 8→4→8 | Clips, no reflow, clipped characters do not return | Similar vt100 output in this case |

The short string cases agree at every **valid UTF-8 character boundary**. This
is deliberately not an arbitrary-byte-split test: avt only accepts str/char.
A future adapter must use a mature incremental UTF-8 decoder and define invalid
UTF-8/C1 trust behavior; no unsafe lossy conversion or per-read String conversion.
No replay here proved that either parser agrees with the actual Ghostty codec.

## Bounded-memory observations

Counters wrap System and count requested live/peak heap bytes, not RSS,
allocator physical retention, terminal footprint or accepted budgets. Inputs are
allocated before each measurement; the memory cases use no snapshot observer.

- avt Cell is 16 bytes; vt100 Cell is 32 bytes. avt allocates both grids eagerly.
- Two avt models of 500×400 cells each retain 12,890,624 bytes. Sequential 1049h
  resets peak at 16,113,024 bytes. This is not a whole Session memory guarantee.
- At zero scrollback, 16 KiB of CRLF in a single feed at 500 columns adds
  **63,038,400 peak bytes**, retaining 694,400 after eviction. History retention
  zero does not bound per-feed peak to viewport size.
- The same 16 KiB input in separate 256-byte feed calls adds 1,046,400 peak and
  retains 22,400 bytes. Supplying fragments as one iterable feed would still
  evict only once at the end; it is not this mitigation.
- Four MiB of unfinished OSC retains 1,016 extra bytes after its prefix; APC/DCS
  payload probes add zero. The OSC truncation does not establish semantic trust.
- 100k combining marks also print/scroll in avt; fixed-size cells bound their
  stored content but do not preserve combining semantics.

If avt advances to a fixture observer, impose checked viewport cell limits and
**separate bounded feed calls**, use a row bitset/custom Observer rather than
copying action text, do not allocate anchors for every cell, and measure CPU/
resize peaks. Do not turn these scratch numbers into public resource guarantees.

## Minimal route to adapter fixture observation

1. Collect only explicit, sanitized test sessions, with exact application version,
   argv/mode, terminal/transport versions, dimensions, timed raw PTY output and
   resize events. Keep ordinary logs metadata-only. Screenshots alone do not
   reproduce erased text, mode changes, intermediate damage or partial parsing.
2. Replay each recording identically into vt100 and avt offline. A private view
   exports bounded cells/cursor/screen kind and observation epoch; it does not
   leak library types to adapters or feed transformed/theme bytes back as original.
3. Mark unknown initial cells, unsupported control/mode/graphics, oversized strings,
   invalid UTF-8/C1 ambiguity, unsupported grapheme behavior and unverified resize
   as Untrusted. Independent 2026 tracking blocks new authorization while open.
   A known redraw may recover trust; elapsed time alone cannot.
4. Start recognizers as fixture-only target candidates: multiple header/logo/layout
   anchors, protected input/status/menu regions, source revision and exact absence.
   A brand word in ordinary conversation is a negative case. No RegionLease or
   actual replacement/graphics until action-time damage and target replay pass.
5. For vt100, initially conservative viewport invalidation on unclassified display
   actions avoids inventing a damage engine. This can validate recognition but
   **does not satisfy concurrent animation D48**. For avt, use action callbacks
   and row-union damage, but reject unsupported graphemes; do not silently “repair”
   cell widths. Actual workload coverage determines whether either path is viable.

## Owner evidence still required / open

Repository policy requires explicit opt-in before user recordings (terminal-safety
research section 6). Do not read current sessions/history to fill this gap.
Review the root agent's `docs/tasks/cli-observation-fixtures.md` rather than asking
for arbitrary existing conversation dumps.

Minimum per Claude and Codex: fresh empty/synthetic workspace; initial header and
empty prompt; harmless synthetic text including CJK/combining; a short synthetic
response/redraw; input/menu open-close; wide→narrow→wide resize; normal exit.
Record raw output/resize timing plus a few owner-reviewed visual checkpoints and
app/terminal/tmux versions. Prioritize the user's Ghostty + private tmux all path;
direct is a distinct follow-up case. No secrets, real repository contents,
account tokens, .env, input keystroke log or preexisting transcript are needed.

Open questions are library fidelity on these actual modes/graphemes, resize and
recovery boundaries, recognition stability across versions, and CPU/resource
coverage. Current tmux on first-passthrough failure is a separate transport gate:
no retry or observer-library change can reclassify that run as passed. The stable
all observation remains path/version/config specific.
