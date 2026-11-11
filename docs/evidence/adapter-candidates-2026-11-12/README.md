# Fixture-only title and character-mark candidates

2026-11-12. Independent semantic-recognition experiment after bounded observation.
No runtime, Session, presentation, theme format or existing replay tool is changed.
The tool has two pure functions, `recognize_claude` and `recognize_codex`. They
return tentative candidates, absent, ambiguous or unavailable. Candidate roles in
this report are private research labels, not published target names or a theme
schema. No result grants display, source suppression, content relocation or
`decoration` authority.

## Inputs and geometry

Input is the six reviewed, sanitized output fixtures' archived full-text
checkpoints. The source recording SHA-256 is checked against the replay manifest;
each result retains recording/report hashes, checkpoint/source-event identity and
a fixture geometry revision derived from resize count. This identity is not a
runtime lease or proof that a target remains live.

The archives contain text rows plus cell/width fingerprints, not exported cell
arrays. The loader reconstructs only ASCII and the small one-cell glyph subset
present in these recordings, pads the model's ordinary blank cells, and requires
SHA-256 equality with the complete archived cell/width grid. A mismatch or unknown
wide/combining character returns unavailable. This is not a Unicode width model.
Only after this check do pattern offsets equal predicted cell columns. Tests
explicitly reject CJK and combining inputs rather than treating Python string
indices as their terminal geometry. No reconstructed grid is certified against
rendered pixels or real terminal state.

Research limits: at most 8 MiB per JSON input; 200 rows, 500 columns and 20,000
cells per snapshot; at most 1 MiB result output. Inputs are the fixed six-case
inventory, not arbitrary directories or a default application-output logger.

## Recorded profiles and negative cases

The experiment supports only the measured profile shapes: Codex v0.167.1 and
Claude Code v2.1.311, with the exact captured character marks. It does not declare
version-range support or make a theme author match application versions.

- Codex requires the complete mark/title/version header in the recorded upper
  band, directory context, empty-prompt context and shortcuts footer. A shortcuts
  surface rejects candidates even when header/prompt/footer remnants are present.
- Claude requires the title/version, all three logo rows, directory, input
  separators/empty prompt and footer. Trust prompts reject candidates. Warnings,
  model/billing information, input and mode controls are not candidate content.
- Repeated matching headers are ambiguous. A departed header is not recreated
  from ordinary brand words in the transcript. Missing anchors return absent.
- Every explicit `after_resize` checkpoint is unavailable. Later agreement or
  merely waiting does not authorize its intermediate positions.

The whole viewport participates in a few conservative protected-surface checks.
This can reject additional legitimate states. It is a fixture-only experiment,
not a claim that screen text authenticates component ownership or resists every
possible transcript spoof. No exact intermediate damage, raw-byte provenance or
lossless original-content source is exported.

## Coverage and observed results

`results.json` contains 57 compact records: all 55 existing full-text checkpoints,
plus two real Codex output-prefix snapshots. Source prefix 126 contains the
shortcuts surface; prefix 136 contains the closed/redrawn main interface. The
prefixes are derived using the unchanged locked replay tool. Their exact recording
hash, prefix JSON hash, derived prediction hash and last source-event index/time
are recorded. These are output observations, not invented keyboard-action times.
No per-event subprocess loop or new capture/model request is used.

| Recognizer | Tentative | Absent | Ambiguous | Unavailable |
|---|---:|---:|---:|---:|
| Claude | 2 | 29 | 0 | 26 |
| Codex | 15 | 16 | 0 | 26 |

The actual Codex prefix 126 returns absent (`protected_shortcuts_menu`), and
prefix 136 returns tentative. The two actual Claude main-interface checkpoints
at different widths return tentative title/mark geometry. The recorded trust and
transcript-only brand states do not become candidates. Eight tests include these
positive and negative behaviors, duplicate headers, missing context, unchanged
source-fingerprint rejection, resize and unsupported widths.

Coverage is selected checkpoints and two menu prefixes, not every original output
event. All six recordings already have separate per-output-event grid regression;
this experiment does not equate that with per-event semantic-recognition coverage.
The old headless startup terminated with SIGTERM can retain a recognizable header
in its final predicted grid, so its final candidate remains tentative. Candidate
presence does not establish that the application is still running, that its cells
are trusted, or that a display plan may be committed. Session lifecycle/trust must
supply those independent gates before any future integration.

## Reproduce

This command uses only Python's standard library and the existing offline-locked
Rust replay tool; it does not run either TUI or open a terminal. The output path
must be new. All result files use private scratch directories during execution.

```sh
adapter_review_root="$(mktemp -d /tmp/ps-adapter-candidates.XXXXXX)" &&
python3 /Users/ghot/repo/own/paneskin/docs/evidence/adapter-candidates-2026-11-12/candidates.py \
  --repo /Users/ghot/repo/own/paneskin \
  --output "$adapter_review_root/results" &&
python3 -m unittest discover \
  -s /Users/ghot/repo/own/paneskin/docs/evidence/adapter-candidates-2026-11-12 \
  -p test_candidates.py -v
```

Observed run: 57 snapshots, counts above, eight tests passed. Ruff check/format and
diff checks passed. `verification.json` records source/result identities. Results
are deterministic from the reviewed inputs and locked model tool. No new
production dependency or public adapter interface follows from this experiment.

Primary-agent verification in a detached worktree passed all eight tests and
reproduced the complete archived result exactly. Independent review found no
blocker within the stated fixture-only scope.
