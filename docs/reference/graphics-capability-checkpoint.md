# Graphics capability checkpoint

2026-11-11. Targeted research, local binary inspection and a later isolated-launch
attempt by the primary agent. No active user terminal or user tmux configuration
was changed, and no old repository was read. This is a validation route and failed
evidence-collection attempt, not a claim that live graphics has passed.

## Observed environment

- `/Applications/Ghostty.app/Contents/MacOS/ghostty --version` reports
  `1.4.0-HEAD+422e5221a`, tip channel, macOS/CoreText/Metal/kqueue.
- `/Users/ghot/.local/bin/tmux -V` reports `3.8-fork+392782ae02ac`.
- The execution environment reports `TERM=dumb`; it is not an attached Ghostty
  surface and cannot establish image or screen-presentation support.
- Installed Ghostty help explicitly directs macOS GUI launches through
  `open -na Ghostty.app --args ...`; `+new-window --help` reports unsupported on
  this platform. `+show-config --default --docs` reads defaults, not user settings.
- A temporary probe-only config containing `shell-integration=none`,
  `window-save-state=never`, `quit-after-last-window-closed=true`,
  `confirm-close-surface=false`, `wait-after-command=false`, fixed 80x24 geometry
  and an explicit probe title passed `+validate-config --config-file=...`.
- `abnormal-command-exit-runtime=0` also passed validation; it avoids treating a
  fast probe exit as an abnormal shell exit that could leave an error surface open.
  The validation action accepts `--config-file`, but adding
  `--config-default-files=false` to that action returned exit1 without output.
  Keep that flag on GUI launch, not on the validation action.
- The installed app also exposes a scripting dictionary with per-surface command,
  working directory, environment and new-window operations. No Apple Event was sent.

The installed build's hash did not resolve at the official upstream raw-source URL.
Current upstream source is reference evidence, not an identity match to that binary.

## Cursor preservation: narrow useful gate

The [KGP specification](https://sw.kovidgoyal.net/kitty/graphics-protocol/)
places an image at the current cursor and defines `C=1` as no cursor movement.
For a chunked transmit-and-display command the final chunk's cursor position is
used. Current upstream Ghostty's
[display implementation](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/kitty/graphics_exec.zig)
does no cursor-state mutation in the no-movement branch; its ordinary movement
branch explicitly clears pending wrap.

**Inference:** placing at an already known cursor with `C=1` is a suitable small
live fixture. It does not prove arbitrary overlay positioning safe. Moving there
with CUP and back can lose pending-wrap or origin/margin semantics, while DECSC/
DECRC would overwrite the application's saved cursor slot. Do not use that shortcut
as a generally authorized transaction.

The fixture owns its entire new terminal and can initialize an alternate screen,
origin mode and margins. It should compare:

1. Cursor report before/after current-cursor `C=1` placement.
2. An application-like saved cursor before graphics, then restore afterward;
   the backend must issue no save/restore sequence of its own.
3. Print at the last column to establish pending wrap, place with `C=1`, then
   print the next character and compare the resulting cursor with a no-image control.
4. Nondefault origin/margins under the same controlled fixture.

These untagged cursor reports are safe only because the fixture owns the terminal;
they are not permission to consume ambiguous replies during a real wrapped TUI.

## Isolated live validation route

The parent can create one independent Ghostty instance using the installed help's
supported macOS route:

```text
open -n -g -a /Applications/Ghostty.app --args
  --config-default-files=false
  --config-file=/absolute/probe.ghostty
  -e /usr/bin/env PANESKIN_OWNED_TERMINAL_PROBE=1
    /absolute/python3 /absolute/graphics_terminal_probe.py
    --fixture /absolute/fixture.json --result /absolute/new-result.json
```

The probe must have a deadline, emit bounded results to its own file, use only its
allocated image IDs, delete its own resources, restore its private terminal modes
and exit. Command completion closes the owned window and `quit-after-last-window-
closed` exits this instance. Do not terminate all Ghostty processes or send text to
an existing window. GUI launch/session access and actual action support are still
unverified. A launch failure is not a negative KGP capability result.

**Later execution attempt:** the primary agent invoked the independent macOS
`open` route but obtained no probe result file. It identified a newly launched
instance separately from the existing user instance. CUA application access was
then rejected by a safety restriction, so GUI access was not retried or routed
through another mechanism. Cleanup of the newly launched process belongs to the
primary agent; the existing user process must remain untouched. No cursor, KGP
action, image appearance or display-rate result can be inferred from this attempt.

For tmux, use a uniquely named private socket/server and `-f` pointing to a probe
config; never reuse the user's server. Test passthrough `on` and `all` separately.
The [tmux manual](https://github.com/tmux/tmux/blob/master/tmux.1) distinguishes
visible-only `on` from invisible-pane-capable `all`. A detached server without an
attached real terminal cannot prove outer-terminal rendering or cleanup.

The developer probe is `tests/graphics_terminal_probe.py`. It requires the explicit
owned-terminal environment marker and terminal stdin/stdout; ordinary execution
without those fails before touching terminal state or creating a result file.
`tests/test_graphics_terminal_probe.py` passed five non-GUI safety/format checks.
Its JSON distinguishes an owned reply from a cursor barrier without error, and
always keeps `screen_present_verified=false`: protocol checks do not establish
visible frame rate, correct pixels or flicker-free motion. For tmux, DSR barriers
are wrapped to reach the outer terminal; ordinary DSR would only test tmux's model.
The legacy fixture probe no longer accepts requested tmux cursor validation:
separate passthrough envelopes can reset outer state between setup and observation.
Use the integration suite below for explicitly scoped cursor experiments.

## Protocol review implications

- Modern KGP feature queries use `e=...`; current upstream Ghostty's query handler
  was still image-load based in the inspected source. Do not equate unsupported
  feature-query syntax with unsupported frame edits. Probe actual tiny owned
  operations and correlate replies where necessary.
- Static load success does not establish `a=f` edits, replacement composition,
  frame selection or no-flicker playback. Each action needs its own evidence.
- Use explicit placement IDs. No implicit placement should accumulate per frame.
- The KGP specification provides terminal-assigned IDs via `I=image-number` for
  shared screens; arbitrary high/random `i` values are not proof of ownership.
  A fixed ID is acceptable only inside a fully owned fixture, not a production
  coexistence guarantee. `i` and `I` cannot be specified together.
- A delete command must identify only owned resources. Sending uppercase deletion
  is not proof that memory was reclaimed if another placement/scrollback still
  references the image. Screen appearance, protocol replies and memory evidence
  are distinct measurements.

Configuration references: [official overview](https://ghostty.org/docs/config),
[option reference](https://ghostty.org/docs/config/reference). Installed CLI help
and bundled default documentation were used to verify the local launch/config route.

## Integration ownership probe — 2026-11-25

`tests/graphics_review_bundle.py prepare --integration` prepares a separate
protocol-evidence suite and prints a complete command for a new Ghostty instance.
It bypasses shell startup and the user's tmux server/configuration. The suite
requires sole ownership of that entire terminal, including the outer terminal
behind its private tmux pane. It deliberately changes cursor, modes, margins and
alternate-screen state for controlled experiments; these operations are not
permitted startup behavior for the wrapped application.

The bundle pins the probe, its shared terminal helper, PNG payload and private
configuration by hash. Reusing a started bundle or changing these inputs requires
a fresh preparation. The integration suite does not build theme caches or run an
application/model request. Both the command and results identify the exact bundle.

The probe records bounded raw request/response bytes and complete KGP `i/I/p`
fields and the animation frame number `r`. A matching terminal-assigned image ID must be acknowledged before the
probe can use or delete it. A repeated image number tests distinct allocations.
Unique query IDs distinguish the tagged query acknowledgment from the action
acknowledgment; a query ACK alone never proves the preceding action succeeded.
Only assigned IDs are deleted. If an allocation reply is lost, ownership remains
unknown and the probe leaves that resource to be discarded when this dedicated
terminal closes. A cleanup record marked `sent` is not memory-reclamation proof.

Direct-only alternate-screen experiments record DECRQM/DECRQSS replies before
and after reentry. Missing replies are inconclusive; observed replies are raw
state evidence, not a conclusion that modes reset or persist. Current-cursor and
pending-wrap checks require known baseline coordinates as well as before/after
agreement. The origin/margin case records agreement under explicit setup; it does
not certify arbitrary inherited state. Untagged cursor reports are usable here
only because no wrapped application or user input shares the owned surface.

The installed tmux fork invalidates outer cursor/margin state after each passthrough
envelope, as confirmed by the second live attempt and installed-binary inspection.
Integration samples therefore wrap setup, action and queries together, and repeat
the same setup for each control and placement sample. The report explicitly limits
cursor results to `single_transport_envelope`. A passing sample does not establish
state preservation after tmux finishes that envelope or redraws a pane. See
[captured evidence](../evidence/ghostty-integration-2026-11-25/README.md#attempt-2).

Explicit protocol rejection or incomplete state evidence does not prevent the
private tmux case when the direct probe reports successful cleanup/restoration.
Unexpected failures stop the sequence. Neither a successful report nor these
private-PTY tests authorize live graphics: real pixel placement, pacing, two-slot
memory limits, input latency and application coexistence remain separate gates.
