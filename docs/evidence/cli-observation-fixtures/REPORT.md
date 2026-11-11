# Real CLI output fixtures

2026-11-11. Owner-authorized, new empty workspaces and new sessions only.
The primary agent reviewed sanitization. The first four cases use headless private
PTYs; the fifth and sixth are owner-run in real Ghostty through the bounded collector. No
screenshots or pixel-level visual oracle are included. Output capture and matching
model predictions do not establish that decoration is safe.

## Facts and collection boundary

Codex CLI 0.167.1 ran with `--no-daemon --sandbox read-only
--ask-for-approval never --disable hooks --disable plugins --disable apps
--disable shell_snapshot -c mcp_servers={} --cd <fresh-empty-workspace>`.
No existing conversations were resumed. Startup/menu cases made no model requests.
The invocation profile is deliberately restricted and is not the default profile.

For the headless Codex cases, the host advertised `TERM=xterm-256color` and
`COLORTERM=truecolor`. It answered
CPR queries with a fixed origin report, `ESC[1;1R`; this is synthetic host behavior,
not measured cursor position. Other terminal queries were unanswered. Reply events
are labeled separately and must not be fed into an output observer. No actual
terminal renderer, tmux, or PaneSkin graphics was involved.

| Case | Output bytes | Outcome | Literal 2026 begin/end | Literal 1049 enter/leave |
|---|---:|---|---|---|
| Codex startup/resize | 5434 | Test SIGTERM, -15 | 36 / 36 | 1 / 0 |
| Codex shortcuts/resize/exit | 8623 | Normal exit, 0 | 40 / 40 | 1 / 1 |
| Claude trust/resize | 3607 | Exit tail incomplete; code unknown | 0 / 0 | 0 / 0 |
| Codex synthetic brand reply | 13662 | Normal exit, 0 | 177 / 177 | 1 / 1 |
| Claude owner-run main/resize/exit | 10271 | Normal exit, 0; all captured bytes forwarded | 15 / 15 | 1 / 1 |
| Codex owner-run main/menu/resize/exit | 43359 | Normal exit, 0; all captured bytes forwarded | 72 / 72 | 1 / 1 |

The four headless cases resize from 100 columns × 30 rows to 70 × 24 and back. The menu case
opens the advertised `?` shortcuts surface and closes it with Escape before
resizing. Its final Ctrl-C actions produce the shutdown output. The terminated
startup sample is not evidence of normal exit restoration. Counts above are
literal sequence counts, not a general VT parser or capability measurement.

Claude Code 2.1.311 used `claude --safe-mode --strict-mcp-config --tools ''`.
Its private PTY had no query responder. The captured new-directory trust dialog
redrew at all three sizes, with cursor save/restore and line erases, but no main
header or input screen was reached. Later controlled selection attempts still
returned to the dialog; no additional attempts or model requests were made.
This is a protected-dialog negative fixture only. Original cleanup timed out
before the master was closed, so its exit code and terminal-restoration tail are
unknown. A later check found no surviving owned process group; that check does
not retroactively establish normal exit. Locale was not recorded.

The additional Codex conversation case submits exactly one synthetic user turn:
`Do not use tools or read files. Reply with exactly these two lines:`, followed by
`OpenAI Codex` and `Claude Code` on separate lines. The response contains those
two lines and a completion footer. No model override, manual retry or tool
execution was observed. Extra invocation overrides requested disabling
`shell_tool` and `unified_exec`; local feature inspection showed the former false
but the latter still true. This is not a claim that all tools were disabled.
The capture lasted 35.14 seconds and reached PTY EOF with exit code zero.

## Sanitization and replay contract

Each `*.events.json` preserves output chunks, relative monotonic timestamps and
ordered resize events. Scripted action labels describe synthetic test actions;
there is no user keyboard transcript. Metadata records exact byte ranges replaced,
output SHA-256 and event-file SHA-256. Offsets address concatenated output only.

Fresh temporary paths, session identifiers and nonempty OSC title payloads are
replaced with equal-length ASCII placeholders. Their cell widths and all control
bytes remain unchanged. Replacements are scattered back into original chunks.
Raw recordings remain private and are not part of this repository. Pattern checks
supplement manual review; they are not proof that arbitrary future recordings are
safe to publish.

## Candidate targets and protected content

**Observed in decoded output:** Codex writes `>_` and `OpenAI Codex` in its startup
header, with a version, loading/model information, working directory, input prompt
and shortcuts footer. The shortcuts surface contains functional session/input
commands. The stream also includes terminal queries, alternate-screen transitions,
cursor operations and synchronized-update delimiters.

**Inference, not modification authority:** the startup character mark and product
name are candidates for `logo` and `title`. Version/model/directory information,
prompt, shortcuts/menu and shutdown output remain protected. Matching the brand
string alone is insufficient. Empty-looking space is not an approved `decoration`
target; its semantic ownership and redraw lifetime still need evidence.

**Open:** actual Ghostty agreement; broader conversation redraw and transcript
false-positive coverage; main-screen versus alternate-screen behavior; original-content range
tracking; Unicode and resize trust recovery. Two libraries predicting the same
screen does not establish terminal truth. No adapter, trusted screen model or live
graphics admission is enabled by these fixtures.

## Offline model comparison

The [standalone replay tool](replay/README.md) compares avt 0.20.0 and vt100
0.18.1 after every original output event, before/after resize, before scripted
actions and at EOF. It feeds output only, preserving incremental UTF-8, and repeats
each case with 1-byte and 7-byte fragmentation. Fingerprints cover cell text/width,
not styles, hidden terminal modes or pixels.

Codex startup and menu samples agree at all checked points. Claude's first
resize produces a 343-cell / 7-row disagreement between libraries; later actual
redraw restores agreement. Both models are individually invariant under the tested
fragmentation. This supports revoking trust immediately on resize, rather than
treating eventual agreement as evidence that intermediate blank cells are safe.

The synthetic reply adds 217 output-event comparisons, all equal across models
and tested fragmentations. Before the first resize the predicted screen contains
the startup header and synthetic user text. Before the second resize the header
has left the viewport, while both user and assistant text still contain the brand
words. This is a concrete false-positive fixture for global brand matching, not
an adapter implementation. The remaining empty-looking space is still unauthorized.

### Capture-fidelity limit found in the conversation case

At source output event 206 (8.202888 seconds), both models infer `desbribe` in the
introductory help line. The application did not emit that complete misspelling:
its incremental update writes through column 20, then `ESC[1;23H` resumes at
zero-based column 22, retaining the preceding model's `b` in column 21. The
earlier synthetic CPR reply at event 193 reports origin, although both models
after output event 192 infer cursor column 2, row 23. Fixed-origin feedback is
therefore a concrete capture-fidelity concern. Without real terminal comparison,
this does not establish an application bug or prove that CPR caused the mismatch.

This is also a counterexample to treating two matching model predictions as
correctness evidence. These fixtures support bounded replay and negative matching
tests; incremental geometry and positive target admission still require capture
with faithful terminal replies and a real-terminal comparison. No second request
was sent to retry or conceal this limitation.

Primary-agent replay independently reproduced the first three archived reports
byte for byte and ran the fourth case. The replay tool's 3 Rust and 5 Python tests
passed, including a known combining-character mismatch and transient X→Y→X state.
Independent artifact review verified hashes, ordered events and replacement
ranges for all four cases. No runtime dependencies changed.

## Owner-run Claude main interface

The owner ran the collector from `7c7d5a1` in a new Ghostty instance with default
config files and shell integration disabled, outside tmux. The collector created
an empty workspace and invoked the same restricted Claude flags. Output identifies
Claude Code v2.1.311; terminal environment identifies Ghostty
1.4.0-HEAD+422e5221a and `TERM=xterm-ghostty`. Real terminal input/replies were
forwarded unchanged, not logged; the collector generated no terminal replies or
model prompt. This removes the earlier synthetic-CPR feedback limitation for this
case, without certifying a predicted grid against rendered pixels.

Capture lasted 25.67 seconds: 52 output chunks, 58 total events, 10,271 bytes
received and successfully written, PTY EOF, exit code zero and no cleanup errors.
Actual dimensions (columns × rows) were 49×17 → 99×35 → 238×58 → 118×28 →
238×58 → 118×28. Initial window changes are preserved, not rewritten to the
previous fixture's requested dimensions. Keyboard actions were not logged; their
exact dispatch times cannot be recovered from this output-only recording.

The output moves from the new-directory trust dialog into an alternate-screen
main interface containing a three-line block-character logo, `Claude Code` and
version, model/billing/directory information, safe-mode warning, input separators,
empty prompt and mode footer. The logo and product name are candidate targets;
adjacent information, warnings, prompt and mode controls are protected. A brand
mention inside the earlier trust dialog must not activate either candidate.
The central empty space still requires adapter authorization and live invalidation;
it is not an automatically approved decorative region.

Sanitization replaces five temporary-path spans and three custom-model-name spans
with equal-length ASCII, retaining `[1M]`, all terminal controls, non-ASCII glyphs,
event boundaries and timing. The primary agent independently compared every
declared replacement against raw bytes. Raw evidence remains private.

Original-chunk, 1-byte and 7-byte replay agree for each model across all 52 output
events and 12 checkpoints. The trust-dialog resize at event 13 creates a 434-cell /
7-row difference between models; it persists through output event 14 before redraw
restores agreement. Main-interface checkpoints agree. The primary replay exactly
matches the sanitizing agent's separately generated final reports. These results
retain the resize uncertainty rather than hiding it behind later convergence.

## Owner-run Codex main interface — 2026-11-12

Codex v0.167.1 ran through the bounded collector in a fresh Ghostty window
(1.4.0-HEAD+422e5221a, TERM=xterm-ghostty). Real terminal replies were forwarded
unchanged and unrecorded; the collector sent no model prompt. Capture reached
PTY EOF and exit zero after 31.49 seconds: 43,359 bytes received and forwarded,
181 output events, eight resize events, and no cleanup errors.

Recorded dimensions (columns × rows): 99×35 → 238×58 → 118×58 → 238×58 →
118×58 → 119×58 → 238×58 → 118×58. The recording includes the main header,
empty input prompt and a transient shortcuts menu. Output prefixes through event
126 show the menu; through event 136 show it closed. Input was not logged, so
these observations do not establish exact key-dispatch timestamps.

Seventeen equal-length ASCII substitutions cover eight temporary paths, seven
selected-model labels, one truncated title identifier and one full identifier.
The primary agent independently compared raw and sanitized bytes: only declared
ranges changed, with controls, non-ASCII bytes, event chunks and times preserved.
Raw evidence remains private. Independent replay reproduced all three archived
reports byte for byte. Both libraries agree across 181 output events and 16
checkpoints; original, one-byte and seven-byte fragmentations agree per model.

This supplies faithful terminal feedback for the Codex fixture. It is still not
a screenshot oracle, safe-region proof, or permission to replace menu/prompt text.
