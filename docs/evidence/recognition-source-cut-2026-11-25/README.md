# Source evidence at first recognition

The four first-recognition points come from the controlled Session I/O replay.
For each point, the tool uses the title rectangle known at that read and stops
at the received byte count, including a partial final payload when necessary.
It checks the geometry epoch, viewport bounds and predicted title cells. It
uses the existing sparse provenance model, including conservative invalidation.
A mapping requires contiguous current cell tags and matching source bytes.
The transparent write counter then classifies that range as not started,
partially written or fully written.

All four predicted titles match. The baseline mapped zero of four cuts.
The revision maps both Codex schedules to the same range, [1339, 1351).
Immediate draining had already written the entire range. The artificial hold
schedule had written none. Both Claude cuts remain unknown. Those four cuts
represent two distinct output prefixes.

Pinned vt100 0.18.1 caps positive character width at two. Its grid's
`col_wrap` returns when `column <= columns - width`. At exactly two remaining
columns a positive-width print stays on its row, as does zero-width append
or widening, whose wrap check uses width one. The existing row, cursor,
framing and callback checks still apply. A subsequent print at the margin
must independently pass admission.

The pinned DECSCUSR handler for `CSI Ps SP q` assigns cursor style only
for parameters 0 through 6. The classifier retains tags solely for that
exact intermediate, a single scalar in that range, and a clear parser ignore
flag. Other forms continue to clear tags. The original historical checkpoint
replay now maps 12 of 17, compared with 3 of 17 before this revision. See
`historical-replay.json` for the updated replay and the prior research directory
for the frozen older report.

This is retrospective replay of a prefix known at recognition time. The model
still processes canonical one-byte steps. The results establish no online
registration, equivalence with runtime parser chunking, display authorization
or benefit from holding output.

Run from any directory:

```sh
cut_dir="$(mktemp -d /tmp/ps-recognition-cut.XXXXXX)" &&
cargo run --offline --locked \
  --manifest-path /Users/ghot/repo/own/paneskin/docs/evidence/candidate-provenance-2026-11-12/Cargo.toml \
  -- --recognition-cuts /Users/ghot/repo/own/paneskin "$cut_dir/results.json" &&
cmp "$cut_dir/results.json" /Users/ghot/repo/own/paneskin/docs/evidence/recognition-source-cut-2026-11-25/results.json
```

The new regression covers a cut inside a payload and one exactly at its
end, excluding later resize and invalid UTF-8. A same-letter overwrite
does not retain the prior contiguous source. It exercises all three write
relations. All 28 tests and Clippy passed. The added boundary regressions cover wide
and combining/variation-selector prints at the partial-scroll bottom and
strict cursor-style parameter admission. SHA256SUMS identifies the
source, fixture and result files.
