# Owned Ghostty integration evidence

## Attempt 1

User-run fresh Ghostty surface; probe revision `b079150`. The bundle records
Ghostty `1.4.0-HEAD+422e5221a`, tmux `3.8-fork+392782ae02ac`, macOS 26.7.1 and
Python 3.14.7. These are installed-binary version reports, not cryptographic
identification of the running GUI. Original reports are preserved in `attempt-1`.

Observed in the direct transport:

- Tagged RGB query returned the matching positive acknowledgment.
- Reusing image number 4226013497 allocated distinct image IDs 1 and 2.
- Placement returned both the assigned image ID and requested placement ID.
- Appending a frame returned `i=1,r=2;OK`, followed by the separate query ACK.
  The original probe rejected `r` because its parser allowed only `i/I/p`.
- Controlled alternate reentry changed origin mode from set to reset and SGR
  from bold red to default. Autowrap remained reset, and margins remained 2–9.
  Entry into an alternate screen therefore does not establish default modes.
- Cleanup writes for the two acknowledged image IDs completed; the probe reports
  termios/descriptor restoration. This is not image memory-reclamation proof.

The parser failure stopped the assigned-graphics case before replacement,
selection, cursor checks and the ordinary delete checks. Private tmux was skipped.
No claim is made about those operations, visible pixels, pacing or application
coexistence. The test window owns its modes; its resets must not be copied into
transparent application startup.

The corrected parser retains the frame field and checks the requested frame
number in addition to the image ID. The exact captured response and a fake-PTY
peer returning frame IDs both fail against the old parser in a detached worktree.
After the fix, all 40 graphics tests and Ruff checks pass. Missing, duplicate,
out-of-range and mismatched frame fields remain rejected. See
[verification](attempt-1/verification.json).

The [KGP animation contract](https://sw.kovidgoyal.net/kitty/graphics-protocol/#transferring-animation-frame-data)
defines one-based animation frame numbers. The specific `r` acknowledgment
described here is directly observed in the preserved Ghostty response.

## Attempt 2

User-run bundle `/private/tmp/ps-review-ltvwsn5b`, runtime HEAD `71e4b37`, same
reported terminal/tmux versions as attempt 1. Original inputs and reports are
preserved in `attempt-2`; they have not been rewritten to match the corrected probe.

**Observed:** direct protocol and cursor checks passed. Both transports returned
matching replies for allocation, placement, append and frame replacement. Select
and delete had a subsequent tagged-query ACK without an action ACK; this does not
prove the visible frame changed or memory was reclaimed. Direct `C=1` placement
preserved the controlled current cursor, saved cursor, pending wrap and origin-mode
cursor position. The alternate-screen mode results repeated attempt 1.

**Observed:** tmux reported failure on cursor checks. Even its no-image control
`CUP 3;7` followed by a separately wrapped CPR returned `1;1`. Every recorded CPR
was `1;1`; matching before/after alone therefore cannot establish preservation.
Both probes report completed cleanup writes and local restoration, not a verified
outer display or resource-reclamation result.

**Cause:** the installed tmux binary sends the raw passthrough payload, then calls
`tty_invalidate`, which resets the outer cursor and margins. A later passthrough
CPR observes that intervening reset. The installed-binary hash, source commit and
bounded disassembly commands are retained in
[tmux-binary.txt](attempt-2/tmux-binary.txt). This is a real transport effect,
not a missing KGP acknowledgment or evidence that Ghostty ignored CUP.

**Correction and limits:** each integration sample now puts its setup, operation,
optional restore, tagged query and CPR in one transport envelope. Every control
and placement sample establishes the same state independently. Reports explicitly
mark `cursor_scope=single_transport_envelope`. These samples cannot establish
cross-envelope preservation or safe coexistence with tmux pane redraws. The old
fixture probe rejects requested tmux cursor validation with a pointer to this
integration suite; its direct position/wrap checks now require known coordinates.

Four new tests cover grouping, independent setup, the legacy guard and rejection
of constant cursor replies. The final isolated suite passes 44 graphics tests and
Ruff checks; old-code red results and source hashes are in
[verification](attempt-2/verification.json). A new live run is still required.
No production graphics admission or Huawei visual acceptance is claimed.
