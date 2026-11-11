# Direct print source-provenance experiment

2026-11-12. Standalone, offline research over six already sanitized CLI fixtures.
No Session integration, output rewriting, terminal emulator, new public API or
live application/model invocation is included.

## What this establishes

Pinned `vte 0.15.0`, with default features disabled, consumes output bytes in
canonical one-byte calls. A fixed four-action trace records each call's callbacks.
Only one ASCII print callback equal to the current source byte can extend a direct
run. Other input ends that run. Overflow of the fixed trace makes the entire byte
unavailable, rather than accepting a partial trace.

The probe emits only literal `OpenAI Codex` / `Claude Code` substring occurrences
inside these proven direct ASCII runs, plus structural counts, source ranges and
unavailable-run diagnostics. It does not search the raw stream for brand strings
or dump unrelated text. OSC/title, DCS and APC payloads do not become printable
source. REP is a control command; its generated glyphs do not gain direct source
bytes merely because a terminal could display them.

Every retained run stores at most 256 text bytes and their original event/output-
revision identities. Candidate start/end events are computed from the candidate's
own bytes, separately from the containing run's broader event coverage. A run can
cross output read boundaries. Every non-output event, including resize, stop,
action/reply markers and unknown event kinds, closes it. Non-output bytes never
reach the parser or advance the source offset.

Runs over 256 bytes are wholly unavailable: no candidate is emitted from their
stored prefix. Finding limits are explicit. At most 128 matches and 128 unavailable
runs are retained per case; exceeding either marks `finding_limit_exceeded`.
Input files are read through a 1 MiB + 1 byte limit and rejected if oversized.
Each case admits at most 256 KiB of output and 20,000 events; the final report is
limited to 4 MiB. These are research limits, not product resource guarantees.

## Profile and interpretation boundaries

Canonical one-byte `vte` calls make this probe invariant under caller chunking.
They differ from runtime's sixteen-byte model/preflight calls. In particular,
invalid UTF-8 recovery can depend on parser call boundaries. A separate fixed
four-byte buffer uses `std::str::from_utf8` to detect invalid input; from the failing
sequence onward, direct source provenance is unavailable for the remainder of the
stream. There is no recovery attempt or repaired output. Incomplete UTF-8 at EOF
also records an unavailable tail without retracting previously established ASCII.
Valid Unicode ends an ASCII run; later direct ASCII can still be recorded.

ASCII is only this experiment's scope. It does not restrict D64's public title,
logo or replacement-content support. Unicode/grapheme provenance requires its own
verification before a future source-binding implementation uses it.

A same-name print run is not a recognized header or an authorized target. All
matches explicitly say `header_recognized=false` and `target_authorized=false`.
The probe has no cursor/cell grid, no screen context, no recognition confirmation
point and no actual writer-commit event. `output_revision` is merely the one-based
ordinal of the original output event; source event indices are zero-based. Source
read timestamps are not interpreted as writer commit times, and no commit latency
was measured. Later experiments must align source, recognition confirmation and
actual commit separately, including sparse cell provenance where needed.

## Reproduce

These complete commands run in the current project checkout. The output directory
is new, and the report is created exclusively with mode 0600:

```sh
cd /Users/ghot/repo/own/paneskin
provenance_dir="$(mktemp -d /tmp/ps-source-provenance.XXXXXX)"
cargo run --manifest-path docs/evidence/source-provenance-2026-11-12/Cargo.toml \
  --locked --offline -- \
  docs/evidence/cli-observation-fixtures "$provenance_dir/report.json"
```

The console prints only case identifiers, byte counts and match counts. The
archived `results.json` includes each input event file's SHA-256 and explicit
original/one-byte/seven-byte caller-fragment equality. No input, reply payload or
existing terminal is captured by this tool.

```sh
cd /Users/ghot/repo/own/paneskin
cargo test --manifest-path docs/evidence/source-provenance-2026-11-12/Cargo.toml \
  --locked --offline
cargo clippy --manifest-path docs/evidence/source-provenance-2026-11-12/Cargo.toml \
  --all-targets --locked --offline -- -D warnings
cargo fmt --manifest-path docs/evidence/source-provenance-2026-11-12/Cargo.toml \
  -- --check
```

## Observed results

| Reviewed fixture | Output bytes | Direct brand occurrences |
|---|---:|---:|
| Codex startup-resize | 5,434 | 3 |
| Codex menu-resize-exit | 8,623 | 5 |
| Codex brand-reply | 13,662 | 10 |
| Codex main-menu-resize-exit | 43,359 | 8 |
| Claude trust-resize | 3,607 | 0 |
| Claude main-resize-exit | 10,271 | 3 |

All six cases agree under original, one-byte and seven-byte caller fragments.
None hits run/trace/finding limits or invalid UTF-8. These are 29 source occurrences,
not 29 header targets. A trust-dialog name assembled with cursor operations or
other controls is not necessarily one contiguous direct run; zero occurrences is
not proof that a screen lacks the name. The synthetic conversation's names can
have source provenance while still being protected conversation content.

Eight tests pass: exact source/event ranges, controls/string payload exclusion,
REP distinction, valid/invalid/incomplete UTF-8, non-output event boundaries,
whole-run overflow rejection, fixed-trace overflow and explicit finding bounds.
Clippy with `-D warnings` and formatting checks pass. No runtime behavior changes
or target-admission claim follows from these results.
