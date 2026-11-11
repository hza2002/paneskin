# Worker prompt: minimal real CLI observation fixtures

## Owner authorization update

The owner explicitly authorized new-session collection and a small number of model
requests if necessary. Prefer startup/local-menu/resize without a request first.
This does not relax the restrictions on
existing sessions, secrets, user configuration or tool execution. Private-PTY output
is not a real Ghostty rendering observation and must be labeled accordingly.

The owner subsequently confirmed that manually accepting the fresh-directory trust
prompt in real Ghostty reaches Claude's main interface. This is owner-reported
startup success, not a captured main-interface fixture. The next capture must
forward actual terminal replies rather than synthesize cursor reports.

## Goal and boundary

Collect the smallest useful, explicitly owner-authorized fixture set for PaneSkin's
built-in Codex CLI and Claude Code CLI adapters. Do not implement an adapter or
choose a terminal-state library in this task. The current repository is
`/Users/ghot/repo/own/paneskin`; never modify the Agent Bloom repository.

Read AGENTS.md, docs/02-confirmed-decisions.md, docs/05-acceptance.md and
`docs/reference/terminal-safety-research.md` before working. The owner must explicitly
opt into recording real application output. This prompt does not itself authorize
capturing existing windows, sessions, conversations, credentials or arbitrary files.
Respect tool access restrictions. If access is denied, do not use another route to
bypass it; prepare a command for the owner to run in a new owned terminal.

Read-only version checks on 2026-11-11 found codex-cli 0.167.1 and Claude Code
2.1.311. Recheck versions rather than assuming they are still installed.

## Controlled collection

Use a new empty test working directory and new application sessions. Do not resume
an existing conversation or open a private repository. Do not read configuration
secrets or dump environment variables. Use only a small number of synthetic model
requests if necessary, as explicitly authorized by the owner; never submit private
content. Do not approve tool execution, change unrelated user configuration,
install/update software or change authentication.
If actual startup requires any of these actions, report the blocker instead.

Before any real capture, show the exact collection command, what it records, the
bounded size/duration and its destination for owner review. Record only explicitly
selected application output from the owned session; never keyboard input by default.
A terminal screenshot is useful only if the owner explicitly provides or authorizes
it. Do not describe a predicted parser screen as the actual terminal screen.

For each application, collect these minimal cases where available without a model
request:

1. Fresh interactive startup, header/icon and empty prompt, followed by normal exit.
2. Resize the same controlled screen from 100x30 to 70x24, then back to 100x30.
3. Open/close a harmless local menu or help surface that changes protected content.
   Discover the supported action from that installed app; do not guess keybindings
   that could submit a prompt, approve an operation or alter account settings.

Start with direct Ghostty. Do not multiply the matrix until these cases are useful.
If using tmux for later collection, preserve its actual configuration and record it;
`on` has a reproduced screen-entry passthrough loss in the measured local fork.
No recording requires PaneSkin graphics or injected control/query commands.

## Artifact contract

Write the reviewed, sanitized deliverable under
`docs/evidence/cli-observation-fixtures/`, with a concise `REPORT.md`.
Keep raw, unreviewed capture in a private temporary directory; never commit it.

For each case include:

- application name/version, terminal version, path (direct/tmux), terminal cell size,
  local locale/encoding and precise reproduction steps; no account identifiers;
- bounded output events with monotonic relative time, exact bytes encoded as base64,
  and ordered resize events with rows/columns; no input transcript;
- primary-agent-reviewed sanitization notes under owner-authorized collection;
  do not imply the owner visually inspected the artifacts. Replace private text only with equal-cell-width
  placeholders and document the exact affected ranges. Preserve ANSI/control bytes,
  split boundaries and geometry. If safe sanitization cannot preserve semantics,
  keep that case out of the public fixture set and describe the gap;
- the observed header/icon, prompt/menu/protected regions and screen transitions;
  mark each observation's evidence source, and do not invent exact geometry;
- SHA-256 for each approved fixture, total bytes and duration.

Keep each case below 1 MiB and 60 seconds. Stop on unexpected personal output,
authentication requests or unbounded output. No capture should silently become
ordinary runtime logging. The project explicitly excludes application input/output
from its default diagnostics.

## Required report

Separate facts, observations, inferences and unresolved questions. State which
cases could not be collected and why. Summarize actual use of alternate screen,
synchronized updates, cursor saves/restores, scroll/erase operations, wrapping and
non-ASCII/combining characters without claiming a VT model is correct merely
because it parses the bytes.

Recommend a minimal target inventory supported by these fixtures for each app:
header text, character icon and decorative region, plus explicit protected areas.
Recognition must use interface context rather than brand words appearing in normal
conversation text. Unsupported cases must preserve original output.

Do not edit runtime source, publish artifacts or commit automatically. Return the
report path and an inventory of sanitized files for primary-agent review. If owner
authorization is absent, return a ready-to-run collection plan; do not start recording.
