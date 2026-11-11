# Controlled recognition timing at Session I/O primitives

2026-11-12. Test-only replay uses real private UnixStream reads through
`read_queue` and actual socket writes through `TerminalWriter::write_once`.
Callbacks consume only successful received/written prefixes. This is not a live
Session/full-reactor, terminal-feedback or application-startup timing experiment.
No default-run code path, public ABI, graphics admission or output rewriting changes.

The fixed Claude/Codex profile recognizers live only in this private test module.
They borrow the existing mature `PredictionView` cells/text/width directly, with no
`text_rows` reconstruction or additional grid. Every candidate remains tentative;
initial-screen/parser/Unicode uncertainty is retained. An unfinished sequence or
synchronized update cannot produce a tentative positive. Menus, trust and departed
headers are negative fixtures. A title match does not establish its source range.

## Controlled schedules and counts

Each recorded output payload is deliberately re-fragmented into packets of at
most 1024 bytes. The source socket is read completely before supplying the next
packet. Recorded resize events update both observation models; original timestamps,
terminal replies, input and running TUI feedback are not replayed. Model clocks
are injected with zero elapsed time for deterministic semantic comparison, not
performance measurement. First-recognition positions below are successful-callback
byte counts under these particular packet/sink schedules.

| Profile | Sink schedule | First received tentative: original bytes received / application bytes written | Possible earlier brand range |
|---|---|---:|---|
| Claude main | Drain after each controlled read | 5561 / 4948 | [4081,4092), fully written |
| Claude main | Hold all output until recording end | 5561 / 0 | [4081,4092), not started |
| Codex main/menu | Drain after each controlled read | 2419 / 2315 | [1339,1351), fully written |
| Codex main/menu | Hold all output until recording end | 2419 / 0 | [1339,1351), not started |

These ranges come from the already-verified direct-ASCII history and are merely
possible occurrences received by that point. `header_attribution_proven=false`
and `source_binding=unknown` remain explicit. Immediate draining has already
written those particular ranges when the profile context becomes recognizable;
it does not prove either range belongs to the header or that every possible
mechanism has missed its opportunity.

The first committed-model tentative points in immediate mode are 5561/5561 and
2419/2419. Under the artificial fully held schedule, the committed model never
recognizes a candidate while draining: older queued screen commands are interpreted
at the recording's final geometry. This does not mean either real application
fails to initialize or cannot be recognized. It demonstrates why arbitrary delayed
replay cannot be mistaken for the original live feedback/resize causality.

Counters are independently maintained as `received_original_bytes` and
`written_application_bytes`, not model availability. The latter describes this
transparent application-only path; future replacements can change lengths and
graphics has a different ledger. It must not become a permanent definition of
original-source commitment. Final received/written bytes and actual socket sink
bytes equal the original fixtures (Claude 10271, Codex 43359) in both schedules.

## Verification

Final detached-worktree verification passed 154 workspace tests, all-target/all-feature
Clippy, formatting and a default build. The generated report matches `results.json`
byte for byte. Independent review passed. Five targeted tests cover both real fixtures and the two schedules,
the actual transient Codex menu, transcript-only brand words, trust, real one-byte
successful writes, WouldBlock/Interrupted/zero/hard write failures, empty source
reads, model disable with accurate counters, native wide/continuation/combining
cells and immediate resize invalidation. The initial committed model is not forced
to become unavailable before its first successful write. Clippy and formatting
checks pass. This is counter/order evidence, not latency, live source ownership,
first-frame replacement, a RegionLease or terminal-presentation acknowledgment.

Reproduce with a new private result destination:

```sh
timing_review_root="$(mktemp -d /tmp/ps-recognition-timing.XXXXXX)" &&
PANESKIN_RECOGNITION_TIMING_RESULT="$timing_review_root/results.json" \
cargo test --manifest-path /Users/ghot/repo/own/paneskin/Cargo.toml \
  -p paneskin-runtime --features graphics-lab --locked recognition_timing \
  -- --nocapture
```

`results.json` retains first-recognition points and candidate-state transitions;
all successful callbacks are sampled internally with bounded storage. `tests.txt`
contains actual results; `verification.json` identifies source and fixture-history
inputs. No user terminal, existing session or model request was used by these tests.
