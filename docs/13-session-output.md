# Session output and artwork preflight

The [product contract](02-confirmed-decisions.md) keeps the application in
control of input and functional content. Session owns the single terminal
writer. The following rules support [acceptance A, B, E and J](05-acceptance.md).

## Application batches

1. Observe the original PTY bytes on receipt. The adapter must still identify
   the decoration target. Check containment of every occupied and staged
   rectangle before speculative replay.
2. Replay the batch once from the committed boundary for the hero and its
   copy, which withdraw together. During tmux relayout this can cover four rectangles,
   including both old and new positions. Keep gaps available. A cursor visit
   or damage in any rectangle rejects the batch even if later output restores
   the cells. Title and badge each keep separate authorization and backups.
3. Require a stable end boundary. Direct copy also needs a restorable REP
   source. tmux needs an exact cursor anchor and known colors. Missing proof
   triggers withdrawal. Only successful application writes update live trust.
4. `AdmittedBatch` tracks the remaining bytes. Zero progress leaves a batch
   unstarted. Direct revocation can cancel unsent admission while retaining
   the queued bytes. After any successful prefix, finish the application
   suffix before a graphics write. tmux retains its cleanup ordering.

The queues remain 256 KiB per direction. A synchronized redraw may join for
up to 12 ms and 16 KiB. Parser limits, chunking and dispatch are unchanged.

## Graphics writes

Only the KGP encoder can mark a transaction as image-only. Its inline payloads
and file names use base64, and the control fields must be printable ASCII
without spaces. These envelopes cannot contain a grid introducer or an HVP
checkpoint. Concatenation preserves the proof only when both parts have it.
Mutable access, owned text, cursor-bearing placement and unclassified bytes
require full scanning. The writer uses the same proof for revocation.

Every attempt remains bounded by 16 KiB and every transaction by 1 MiB.
Interrupted and blocked attempts consume no bytes. Started image transfers
finish their envelopes. Mixed transfers yield before grid edits and at
cursor checkpoints. Protected tmux draws require a valid
[grid transaction](../contrib/tmux/README.md). Failed protection drops the
edit. Cleanup may still delete owned IDs.

## Verification

Use a private `TMPDIR`. The installer builds with `graphics-lab`. Only unit
tests compile the per-region reference. The grouped test compares the
installed algorithm against that reference in the same process.
The prefix test checks 27,710 decisions, including
split UTF-8, wide glyphs, synchronized output and the 16 KiB boundary. The
batch test covers 16,405 prefix lengths. Writer tests compare bytes, offered
slices, accepted prefixes and stale completion against an unclassified copy.

```sh
cargo test --locked -p paneskin-runtime --lib --features graphics-lab -- \
  grouped_matches artwork admitted_batch only_a_successful_prefix \
  partial_relayout_protects protected_copy_without session::output::properties
```

See the [isolated test commands](../tests/README.md#isolated-workspace-checks)
and [current raster and encoding checks](12-raster-rollout.md#stable-build-checks).

## Earlier observations on 2026-12-25

These Linux x86_64 measurements predate the stable defaults. They used
Rust 1.98.0 release. For the preflight comparison
a private test probe replayed 4,096 bytes of cursor moves and text outside the
rectangles on a 24×80 grid. Each entry is the median of five alternating runs
on CPU 2. Each run used the median of 11 groups of 150 batches.

| Route and rectangles | Per-region reference, µs/batch | Single replay, µs/batch |
|---|---:|---:|
| Direct, one | 35.04 | 35.27 |
| Direct, two | 70.23 | 40.05 |
| tmux, one | 34.95 | 34.81 |
| tmux, two | 70.77 | 40.14 |
| tmux, four | 139.20 | 42.65 |

A separate direct-output probe compared `bcf4b85` with the integrated reader
and writer. It read verified Retina intro frames, encoded edits with a query
barrier, constructed selects and sent only the fenced edits through a private
nonblocking raw PTY. A receiving thread compared every byte. Sender and reader
ran on CPUs 2 and 3. Each theme had 24 alternating pairs after warm-up.
Values are median ± median absolute deviation in µs/frame.

| Theme and frames per run | Sender CPU before | Sender CPU after | Wall before | Wall after |
|---|---:|---:|---:|---:|
| Huawei dark_full, 2 × 178 | 51.71 ± 0.23 | 48.48 ± 0.40 | 127.88 ± 2.17 | 127.14 ± 2.06 |
| DeepSeek transparent, 136 | 603.65 ± 2.61 | 554.74 ± 1.25 | 1620.53 ± 13.24 | 1606.84 ± 13.40 |

Sender CPU fell in both samples. The faster sender encountered more blocked
attempts. Paired wall-time changes were +0.20 ± 4.94 and −7.43 ± 26.77 µs/frame,
respectively. An earlier Huawei run had regressed by about 2.5%. The data do
not establish a repeatable wall-time change. The probe bypassed scheduling,
worker notifications, monitor IPC, input and terminal rendering. Visible
pacing, input latency and macOS Ghostty behavior require separate checks.
