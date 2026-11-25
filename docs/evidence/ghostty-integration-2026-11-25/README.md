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
out-of-range and mismatched frame fields remain rejected. See `verification.json`.

The [KGP animation contract](https://sw.kovidgoyal.net/kitty/graphics-protocol/#transferring-animation-frame-data)
defines one-based animation frame numbers. The specific `r` acknowledgment
described here is directly observed in the preserved Ghostty response.
