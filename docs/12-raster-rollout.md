# Reducing work in the display path

The [product contract](02-confirmed-decisions.md) and
[architecture](07-v2-architecture.md) govern these implementation choices.
The local installer builds the CLI with `graphics-lab`. That build has one
implementation for each operation. The default Cargo workspace build keeps
the existing transparent PTY and asset checks. Graphics support and platform
requirements are unchanged.

## Ownership

Session selects samples from immutable clips. After first admission, raster
fit checks and frame map storage depend on the candidate rasters and actions.
Changing pane size no longer requires scanning or copying every frame index.

| Owner | Responsibility and boundary |
|---|---|
| CLI and adapters | Choose an eligible theme once. Recognize Claude and Codex targets from original output. Explicit bindings can replace only authorized cells. Uncertain matches preserve the original. |
| Session | Forward input, own PTY lifecycle, received and committed observations, authorization and the single writer. Parser completion alone cannot authorize drawing. Preserve ambiguous replies, protected cells, terminal restoration and application status. |
| Assets | Python prepares finite lossless variants and publishes the selection. Rust pins one validated snapshot, shares immutable metadata, and checks the exact frame descriptor, bytes and PNG header on each read. File operations, leases and indexing stay on the worker during playback. No schema or cache migration. |
| Presentation and playback | Validate each complete contain box including letterboxing, reject clipping into protected cells and sort by (z, layer ID). Select existing variants under current geometry and transport limits. Keep independent binding clocks and a common time for composed members. Resume a paused intro at its previous position. |
| Graphics and writer | Write the non-current slot, then select it. Retain at most two terminal frames per animated layer and one per static layer. Keep the existing 16 MiB worker payload budget, 1 MiB transaction limit and 16 KiB write slices. Those limits exclude metadata and terminal overhead. |

Resize invalidates authority. Withdraw, wait for trusted settled geometry, then
commit the newly checked scene together. A started envelope must drain safely.
A smaller optional action set can survive loss of its companion pack. Hide a
failed optional layer independently, or hide the composition if a required part
cannot fit. Use only a verified prebuilt fallback. Diagnostics wait until exit.

Use the minimum of requested, native, display and host/transport rates. Drop
obsolete work under transient congestion. Sustained local shortfall latches a
pause with a notice. The local animation trial still needs measured ceilings.
Require a verified local route for file transfer, and check inline fit again
when it changes. Preserve tmux settings. Without verified passthrough, use a
proven static path or hide. SSH stays conservative with a notice.

## Stable implementation

| Operation | Decision | Regression check |
|---|---|---|
| Raster admission | Index the shortest and longest referenced blobs after manifest validation in graphics builds. Recheck the route and reserve for each selection. | Compare with every frame across direct and tmux routes, file availability, short and oversized blobs, and transaction reserves. |
| Playback | Retain one span per selected clip. Bind only the requested sample to its source. | Match flattened sample order, tier changes, prefetch, action boundaries and loss of the optional source. |
| Inline KGP | Write fixed ASCII continuation fields into the preallocated transaction. Preserve escaped controls, frame action and final-chunk markers. | Compare direct and tmux bytes and exact size limits. Count allocations as chunk count increases. |
| tmux placement | Emit literal Unicode placeholders with explicit marks on each row. Preserve cursor checkpoints, cancellation and grid protection. | Check every supported width, a 1,024-column stress case and relayout with and without copy. The earlier REP experiment lacks matching visual evidence across supported servers. |

[Session preflight](13-session-output.md) replays each set of regions that
withdraw together once. These changes leave reply ownership, image-only
classification, terminal write limits and exit backpressure handling intact.

**Why the index works.** A validated manifest has nonempty variants and a pack
of at most 1 GiB, so every offset fits the file route. The path is shared by
the pack. Both routes reject lengths below 33 bytes. Inline wire length is
monotone, including base64 padding and chunk boundaries. File lookup can extend
the upper bound. Thus the shortest and longest referenced blobs suffice. The
index stores two u32 indices per variant, at most 64 KiB per manifest plus
slice descriptors and allocation overhead. Never cache a previous fit decision.
Revisit the proof if any route gains non-monotone or offset-dependent limits.

**Why spans work.** Playback already numbers samples across the base loop and
ordered actions. Resolve a sample against the first exclusive end greater than
its index, then look up its local offset in that source's pinned manifest.
Truncation removes whole optional actions. First admission still constructs
the playback timelines and scales with sample count.

## Stable build checks

On 2026-12-25 the installer ran on Linux x86_64 with Rust 1.98.0. It built and
verified all four Huawei profiles under a private home. Rust `doctor`
also passed without Python on PATH. The installed feature set and
`--all-features` resolved the same dependency graph on Linux x86_64 and
both macOS architectures. The initial run covered Linux builds only.

- The raster admission test matched all 120 exhaustive comparisons. Two
  synthetic timelines with unequal actions and reordered clips matched
  32,796 frame lookups across two tiers. Span counts and capacities stayed
  constant as the intro grew from 1 to 8,192 samples.
- The [work budgets](../crates/paneskin-runtime/tests/work_budgets.rs) passed
  in debug and release. Direct and tmux edits each made two allocations at
  1, 2 and 64 chunks. Input routing made none.
- A private release probe compared the installer feature set at `46cbc07`
  and the stable code using the same Huawei `dark_full` manifest. It checked
  all 239 intro and idle references for each of ten boxes on each route.
  All 4,780 references matched. All 20 selections agreed on the tier and
  whether the transport limited resolution.
  Boxes started at 32×16 cells and grew by 12×6 per step with 10×20 px cells.
  Twelve alternating pairs on CPU 2 measured 5,000 warm selections per run.
  The table reports median elapsed time per selection and requested heap bytes
  on the test thread, including reallocations. It excludes manifest parsing,
  initial timeline construction, file I/O, scheduling and display.

| Route | Time before → after | Heap bytes before → after |
|---|---:|---:|
| Direct inline | 1.432 → 0.327 µs | 1,993 → 337 |
| tmux inline | 1.434 → 0.327 µs | 1,993 → 337 |

A separate probe encoded an edit and a select for each of the 1,773 verified
Huawei blobs. A private raw PTY carried the new streams. The receiver compared
every byte with the `46cbc07` encoder, matching 72,741,425 direct bytes and
72,814,083 tmux-wrapped bytes. This checks the encoded stream without a live
tmux parser, application monitor, terminal renderer or display measurement.

For tmux grids, a release probe checked placement and two relayouts per
width (with and without a copy edit) at widths 1–500 and 1,024. All 1,503
literal streams matched `46cbc07` byte for byte. The corresponding test-only
REP fixtures matched the earlier experimental encoder in all 1,503 cases.

In the initial Linux sandbox, Unix socket operations returned `EPERM`. Each workspace
suite had the same failures as its matching baseline build (7 default, 24
with graphics, 24 with all features). The PTY suite also matched the baseline
with 2 passes, 34 failures and 3 Darwin skips. Playback smoke failed at exit
status and neither private tmux server could start. Unfiltered Cargo metadata
could not fetch the locked Windows dependency `anstyle-wincon 3.0.11`. See the
[isolated retest commands](../tests/README.md#isolated-workspace-checks).

### Integration retest on 2026-12-25

With the cache maintenance changes from `33d2cba`, the macOS arm64 workspace
passed 118 default tests and 518 tests each with `graphics-lab` and all
features. The parser feature check, 39 release PTY checks and 14 scripted
playback cases passed. Isolated region recovery passed with stock tmux
3.8a and the local receiver build using the Huawei fixture. The combined
Linux build passed 485 installer-configuration tests and 36 PTY checks
with three Darwin-only skips. These checks do not measure visible Ghostty
output, input latency or long-running memory use.

## Historical host observations

The remaining measurements are from the December 20 development builds.
The former alternatives can be inspected at `46cbc07`. Historical comparisons
describe their original test environments.

On macOS arm64 with Rust 1.98, four alternating release rounds compared
`4de93f7`, the reference path and the first three host optimizations. Each
real opening used 2,000 warm selections per route over ten cell boxes.
Probes timed tier selection alone, outside disk reads and terminal output.
Reported bytes are allocation requests per selection, including reallocations.

| tmux inline | Original p50 | Reference | Index | Index + spans | Index + spans + headers | Original → combined bytes |
|---|---:|---:|---:|---:|---:|---:|
| Huawei intro | 29.08 µs | 29.50 µs | 1.33 µs | 1.29 µs | 1.25 µs | 1,993 → 337 |
| DeepSeek intro | 69.54 µs | 70.25 µs | 3.17 µs | 2.71 µs | 2.79 µs | 7,697 → 401 |
| DeepSeek wave | 72.13 µs | 72.71 µs | 3.25 µs | 2.75 µs | 2.79 µs | 7,825 → 401 |

The probes agreed on tier choices, wire digests and rejection counts.
Separate enumeration verified 13,487 source and frame mappings on the
two real themes. All 136 original-size DeepSeek intro edits exceeded the
inline transaction budget. The verified file route admitted that tier.

The first measurements showed a cost on the reference path. In ten separate CPU batches with
the system allocator, file-capable Huawei selection took 24.98 µs originally,
26.63 µs on the reference path and 1.35 µs with all three changes. DeepSeek also showed
higher reference selection times on the file route. Inline headers cut mean
allocation calls per Huawei retina edit from 17.54 to 2. CPU time varied
by tier, including a regression on the large tmux tier. DeepSeek retina
edit p95 rose from 0.77 to 1.12 ms under concurrent load.

Private PTYs exposed a release blocker. A 460 ms edit reply delay put 37
extra protocol bytes into child input on both original and optimized builds.
The 400 ms deadline expired and the ledger preserved ambiguous input.
The compared builds shared the same reply handling. See the December 20 checks
below for the subsequent cleanup fix.

## Follow-up on the reference path, 2026-12-20

The follow-up changed the exhaustive scan to read blob lengths directly from validated metadata.
It previously decoded each frame digest again for a size check. Building the
selected frame descriptor and verifying the payload still check the digest.

Ten alternating release batches per build and route measured process CPU
time for 1,000 warm selections over ten boxes. Medians below compare
`d806725` and `e9ed7ac` on the exhaustive path. Compare columns within
this run only. These numbers exclude disk reads, rendering and scheduling.

| Opening | tmux inline before → after | Direct inline before → after | File before → after |
|---|---:|---:|---:|
| Huawei intro | 29.01 → 2.45 µs | 28.93 → 2.49 µs | 29.24 → 2.59 µs |
| DeepSeek intro | 69.57 → 5.66 µs | 69.57 → 5.70 µs | 86.87 → 9.62 µs |
| DeepSeek wave | 72.19 → 5.88 µs | 72.06 → 5.95 µs | 90.23 → 10.04 µs |

The selected source, dimensions, transport limitation flag and frame digest
matched across 90 cases, including a third build with the three host optimizations.

## Historical placeholder compression experiment

The experimental encoder emitted CSI REP only after a fresh, unmarked placeholder.
The first cell retained its explicit image and row marks. Groups split at
the same expanded boundaries as the literal encoder. The current
[placement tests](../crates/paneskin-runtime/src/session/owned/tmux_output/properties.rs)
check literal output and use test-only REP streams to exercise cancellation.
Revocation inside a repeat must leave the parser
at ground and the synchronized update closed, without dispatching that repeat.

Four alternating pairs of release measurements compared encoder medians
on macOS arm64. A separate raw PTY replay timed the same write groups in
alternating order, 512 samples per build and size. Each replay checked all
bytes at the reader. The PTY timings exclude tmux parsing and display.

| Grid | Literal → REP bytes | Encoding time | Raw PTY median |
|---|---:|---:|---:|
| 36×12 | 1,949 → 377 | 1.01 → 0.87 µs | 9.0 → 6.2 µs |
| 102×42 | 18,128 → 1,580 | 6.74 → 3.57 µs | 103.4 → 61.1 µs |
| 236×3 | 2,983 → 220 | 1.09 → 0.60 µs | 16.1 → 10.0 µs |
| 498×40 | 82,050 → 3,730 | 23.88 → 10.00 µs | 315.0 → 168.2 µs |

The 8×3 case stayed at 178 bytes and about 0.26 µs of encoder time.
The experiment affected placement only. It did not accelerate frame selection
inside an existing grid. The [re-entry and delivery limits](11-implementation-status.md#pane-graphics)
still apply.

## Direct terminal and input checks

On December 20 a private PTY held an application query reply across a frame
edit. At 0 and 300 ms, both `416bdfa` and `b8add8c` preserved all 40 input
markers and the application's reply without extra bytes. At 460 ms, extra
bytes fell from 37 to 0. A second peer stopped reading terminal output for
950 or 1,850 ms while continuing to send input. Both baseline runs forwarded
37 extra bytes. The final 12 runs forwarded none, retained all 3,120 markers
and issued 36 image deletions. The timeout still disabled graphics. See the
[ownership and scope rules](11-implementation-status.md#reply-ownership-and-job-control-review--2026-12-20).

A separate release benchmark replayed Claude startup with Huawei. Twelve
triplets used all six process orders twice and sent 200 markers per process.
The control used the same wrapper with a missing cache. The times below are
from PTY peer write to child read, including scheduling, in microseconds.
Each row pools 2,400 markers.

| Build | p50 | p95 | p99 | Maximum |
|---|---:|---:|---:|---:|
| `416bdfa` | 61.9 | 581.8 | 3,063.2 | 33,241.5 |
| `b8add8c` | 57.5 | 548.9 | 2,929.3 | 40,599.7 |
| `b8add8c` missing cache | 62.7 | 485.0 | 2,389.8 | 10,520.8 |

Pairing per-process percentiles against the control gave median differences
of +9.23 µs for p95 and −6.58 µs for p99. In 5/12 triplets the themed p99
was higher. The load varied and occasional long stalls remain unexplained.
These are observations for D61, without a guarantee on added latency.

Two earlier 300-second direct Ghostty runs lost animation at a frame timeout
near 254 s and a selection timeout near 61 s. In the first, the removal
could not be written. In the second, a cleanup barrier completed but the
child received a 20-byte graphics envelope. Its ownership was not established.
Both exited with status 0 and retained 24 host descriptors. The bounded
pair rule cannot establish ownership of an isolated reply. On `b8add8c`,
a 155-second direct Claude fixture acknowledged 819 frame updates, completed
the removal barrier and exited with no extra input. Its workload and duration
differ from both 300-second Codex runs. A separate 300-second private tmux
run submitted 1,613 frame changes and one removal.
In two concurrent private panes on `b8add8c`, 110 seconds produced 643 and
642 updates, one removal each and two zero exit statuses. Median host
descriptor counts stayed at 30 in both panes. The harness eventually closed
the dedicated Ghostty process. These samples do not bound GPU memory or
establish long-running cleanup under terminal backpressure.

## Backpressure and motion follow-up

December 20, macOS arm64. Replays used private PTYs and the existing
graphics trial. These runs used the reference implementation.

| Stimulus | Before | After |
|---|---|---|
| Negative third frame, pause reads for 180, 640, 1,660 or 2,200 ms | 0, 1, 3, 3 IDs without a delete | 0 in each run. Last three used reply-free deletion. |
| Hold a frame and query reply for 640, 1,050 or 1,870 ms, inject 15 ms before or after draining output | 37 extra bytes in four of six runs with quiet deletion alone | No extra bytes across six runs, all 1,680 input markers received in order. |
| Four 1.5 s motion intervals with 35–60 ms upload delays | 93 uploads, 0 selections | 81 uploads, 61 selections. All selections still require the live sample. |

When measured upload time exceeds one frame interval, prefetch the sample
expected at transfer completion, including the wait for the next upload.
Keep the live clock check before selecting. The zero-delay pairs varied.
These counts do not establish a general speedup. A peer receiving all
deletes cannot prove pixel removal. If the terminal never accepts output,
deletion can fail and a diagnostic on blocked stderr can delay exit.

Three independent 300 s direct Codex startup replays in 157×76 Ghostty
windows exited successfully with 24 host descriptors. The baseline stopped
updating at 228 s, left an unsent removal and passed 55 bytes of graphics
replies to the child. Both follow-ups reached 300 s with 1,515 and 1,574
acknowledged changes, a completed removal fence and zero graphics replies
at the child. The first follow-up predates the quiet frame-pair fix. These
workloads had different contention and cannot establish causation. In
two more PTY trials of 7,200 input markers each, pooled themed p99 changed
from 1.790 to 3.002 ms and from 0.239 to 0.145 ms respectively. Keep the
D61 latency gate open.

The Huawei retina intro already has identical pixels in zero-based samples
124–133 (2.067–2.233 s). All 534 re-rendered samples across three tiers
matched the cache. The previously reported long gaps overlap this hold.
To avoid counting it as a stall, compare only seconds 0.5–2.0 after the
Codex replay starts writing. Each cell below compares one earlier and
one new 157×76 Ghostty window. The metric is changes to the central
red-channel hash. It includes text and depends on compositor sampling.

| Route | Changes | Longest gap between changes | Longest sampler gap |
|---|---:|---:|---:|
| Direct | 67 → 75 | 117.1 → 34.0 ms | 69.9 → 18.1 ms |
| tmux `on` | 70 → 83 | 64.4 → 44.4 ms | 35.0 → 44.4 ms |
| tmux `all` | 68 → 85 | 46.5 → 34.6 ms | 35.3 → 34.6 ms |

A repeat after the short relayout correction yielded 56, 82 and 83 changes
on direct, `on` and `all`, respectively. Across both new sets, red pixels
remained present in 1,033/1,033 samples over seconds 0.5–6.4. The direct
result varied substantially under different loads.
Short flashes between samples remain possible. The tmux `on` immediate
query still fails in the earlier protocol probe. The same binary previously
[lost the first forwarded packet during redraw](evidence/ghostty-on-2026-11-11/README.md).
Visible motion in a normal pane cannot certify startup delivery. Do not
alter passthrough settings or relax the probe to make this matrix pass.

## Verification and remaining gates

The macOS and Linux CI jobs run [work budgets](../crates/paneskin-runtime/tests/work_budgets.rs)
in both graphics workspace suites. Run them alone with
`cargo test --locked -p paneskin-runtime --features graphics-lab --test work_budgets -- --nocapture`.
The test binary counts heap allocation and reallocation requests on its
own test thread. Setup and logging are outside the measured sections.

- Routing 32 KiB of ASCII or bracketed paste at fragment widths of 1, 257
  and 16,384 bytes must allocate nothing. Forwarding may call the sink once
  per fragment plus one extra call for the paste prefix. Every byte must
  reach the sink in order.
- A direct or tmux frame edit of 1, 2 or 64 chunks may allocate at most
  twice for the control string and wire buffer.
  This check uses synthetic payloads and performs no terminal I/O.

These checks detect extra allocation and fragmentation. Input latency and
visible presentation still require separate measurements.

Run the [workspace matrix](../tests/README.md#isolated-workspace-checks).
Check the exported asset schema and Python round trip.
Replay both applications over private PTYs, including
resize, interrupted and rejected frames, cleanup and status. These tests
cover [acceptance](05-acceptance.md) A, C–G and I in part.

Before release, repeat same-path input latency measurements under
controlled load, verify visible motion, cursor restoration and atomic resize on
the supported Ghostty and tmux matrix, and measure long-lived memory with
multiple panes. The D61 latency candidates and sustained-failure thresholds
remain open. Any new renderer, process boundary, theme schema or resource
guarantee requires separate review.
