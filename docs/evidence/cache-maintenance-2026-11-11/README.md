# Explicit cache maintenance and scene validation

2026-11-11. Base: 2955e8f. Experimental developer paths, not a product release.

Explicit Python build now reuses a verified warm result or prepares and fully
checks a replacement before repairing a regular invalid ref or damaged object.
Same-ID replacement requires an exclusive lease; unsafe names/leases are refused.
A single quarantine slot preserves uncertain recovery rather than accumulating
unbounded copies. Reference replacement remains the commit point. Rollback uses
actual directory/ref inode witnesses, not Python assignments after rename.

Independent review reproduced a KeyboardInterrupt window after ref commit but
before an error-handler assignment: the old damaged object could be restored.
The new regression fails on that implementation (`publication-interrupt-red.txt`).
The fix rechecks the commit witness and never rolls back a selected/uncertain
new ref. Precommit asynchronous interruption retains the scene for inspection;
normal precommit failures use identity-checked rollback. This is not a journal
or a claim of SIGKILL/power-loss recovery. Source directory listing is also bounded
before sorting. Original missing-repair regressions are in `missing-repair-red.txt`.

Rust orphan collection is explicit, metadata-only and conservative: all valid
reference identities and active leases survive. It inventories refs/objects under
one catalog exclusive lock, then deletes at most 128 fixed-shape orphan objects.
Unknown entries survive; partial unlink/fsync results are reported. This is not
LRU eviction, automatic startup maintenance or a 1 GiB disk guarantee. A crashed
or partially failed deletion may need inspection; it is not claimed atomic.

Presentation validates only generic pixel geometry and candidate resource
accounting: forced integer contain, full-box protection, epoch agreement, stable
unique z ranks, 8 layers/2 animations and a 32 MiB source RGBA ledger. It supplies
no semantic target authority, terminal codec proof or real-resource ownership.
Session must still validate current region leases and transitional allocations.

No ordinary-session behavior, public theme format or dependency changed. The
cross-language fixture exercises build, deliberate corruption, active-lease repair
refusal, successful repair after release, Rust validation, referenced/leased
retention and orphan deletion. Real terminal/visual/performance gates remain open.

A second review found recursive inventory retention was counted too late: parent
sibling names could remain allocated while a child allocated another full budget.
The fix reserves the global entry count while collecting names; its nested
regression fails before the fix (`nested-snapshot-red.txt`).

Final independent review found no remaining blockers. The isolated worktree passed
107 Rust tests, 65 Python prebuild tests, 20 PTY scenarios, 5 probe tests, default
build, fmt/Clippy/Ruff, schema/fixture reproduction, cross-language repair/collection
and installed-wheel checks (`verification.txt`). Dependencies did not change;
previous dependency audit evidence still applies. Remote CI was not executed here.
