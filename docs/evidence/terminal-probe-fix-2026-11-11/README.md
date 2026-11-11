# Terminal probe regression — 2026-11-11

Fact: Python regex matches retain the mutable bytearray subject. Consuming the
reply buffer before reading cursor captures produced empty groups or coordinates
from the next reply. The same exception during cleanup skipped terminal recovery
and JSON saving. This is a probe defect, not evidence of terminal incompatibility.

The preserved red unit and private-PTY logs reproduce the defect before the fix.
The fix copies captures before buffer consumption, guarantees restoration and
report-saving attempts through finally blocks, and attempts every local restore
operation even if one fails. Report saving can still fail if the destination is
unwritable; no software cleanup guarantees recovery after SIGKILL.

Independent code review found no blocking issue. In a detached worktree based on
61f5c9b with only the candidate patch applied, these commands exited zero:

- `python3 -m unittest discover -s tests -p 'test_graphics*probe*.py'`: 14 passed.
- Ruff check on the probe and both test files: passed.
- Ruff format --check on the same three files: passed.

The PTY harness synthesizes ACK/DSR replies. It checks subprocess exit status,
JSON and terminal restoration, excluding only BSD PENDIN kernel bookkeeping.
It does not verify real graphics, visual pacing or Ghostty/tmux compatibility.
Real-terminal revalidation remains pending.
