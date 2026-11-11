# Real CLI output fixtures

2026-11-11. Owner-authorized, new empty workspaces and new sessions only.
The primary agent reviewed sanitization; the owner has not visually reviewed these
fixtures. These are application output bytes captured through private PTYs, not
Ghostty screenshots or evidence that decoration is safe.

## Facts and collection boundary

Codex CLI 0.167.1 ran with `--no-daemon --sandbox read-only
--ask-for-approval never --disable hooks --disable plugins --disable apps
--disable shell_snapshot -c mcp_servers={} --cd <fresh-empty-workspace>`.
No existing conversations were resumed. Startup/menu cases made no model requests.
The invocation profile is deliberately restricted and is not the default profile.

The host advertised `TERM=xterm-256color` and `COLORTERM=truecolor`. It answered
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

All four cases resize from 100 columns × 30 rows to 70 × 24 and back. The menu case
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
