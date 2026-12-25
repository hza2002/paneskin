# Implementation status

Current scope: local development checkpoints, not a product release or graphics claim.
Historical first-checkpoint evidence follows the current update.

## PTY backpressure after child exit — 2026-12-25

On Linux x86_64, rearming a one-shot poll source with an empty interest
mask still delivered `EPOLLHUP` on a closed child PTY and monitor socket.
The relay repeatedly woke while the outer terminal could not accept the
remaining output. Session now rearms only sources with work to do and
checks current read and write interest before acting on earlier events.
The 256 KiB queues, two-second drain deadline and deregistration order
are unchanged.

We compared the transparent relay against `bcf4b85` using Rust 1.98.0 and
two private PTYs. A fixture wrote 131,072 binary bytes, sent a controlled
exit report for code 47 and closed both channels.

| Outer reader | Before | After |
|---|---:|---:|
| Paused 500 ms after reaping, relay CPU in that interval, 5 runs | 490 ms each | 0 ticks each (10 ms resolution) |
| Blocked until timeout, median total CPU including fixture, 3 runs per build (`wait4`) | 2,009.55 ms | 10.72 ms |

Both builds delivered every byte after the short pause. Permanent stalls
reported `OutputDrainTimedOut` and exited in 2,001–2,002 ms from the write
trigger. All runs preserved code 47 and restored the outer terminal modes.
The Linux regression checks for repeated readiness and reads the queued
tail after rearming. Run `cargo test --locked -p paneskin-runtime backpressured_sources`.

The new regression failed on the baseline and passed with the fix.
The fixture used controlled reports. End-to-end checks require a working
monitor socket. See [Session output](13-session-output.md) for the integrated
writer checks and [cache verification](evidence/cache-verification-2026-12-25/README.md)
for the separate asset measurements.

## Conditional pane edits on compatible tmux servers — 2026-12-20

On a server advertising the [optional grid transaction](../contrib/tmux/README.md),
PaneSkin can cancel an interrupted edit before it moves the cursor. The
server also rejects a complete edit if the pane, geometry, layout epoch,
modes or cursor no longer match at dispatch. A resize away and back still
changes the epoch. Reject stale cell captures even when the client list
has stayed the same. If several resizes produce one signal, verify the
application's repaint against a new pane capture before reusing its cells.
Image transfers, selections, deletions and application traffic remain
independent. The protocol requires no terminal reply.

A private macOS replay shrank a 92×31 Claude fixture to 92×15 by splitting
or resizing the window. The test requested the change before the edit or
after either of the first two writes. Each group ran 16 times per theme
and server. The controls used tmux 3.8 and a build with synchronized-update
preservation across resize. Each patched build used the same source as its
control. Compare the bottom three rows with a matching no-edit run.

| Forced race across both themes and builds | Original grid writes | Conditional edits |
|---|---:|---:|
| Application caption changed | 208/384 | 0/384 |
| Any protected row changed | 340/384 | 0/384 |
| Final cursor differed | 0/384 | 0/384 |

These counts measure deliberately interrupted edits. They do not estimate
the frequency in ordinary use. In one protected trial the resize stopped
the edit before the first byte. A second replay stepped through 6,002
offsets of a wide grid, shrinking 246×76 to 16×12 before either cancelling
or delivering the remaining bytes. Across both patched builds, all 24,008
cases matched the control cursor, rows and follow-up printing. The isolated
receiver test also passed on both builds on macOS and Linux.

In a smaller control, shrinking a 24-row pane to four rows retained lines
18–21 when the cursor was on line 21. Interrupting a raw edit on line two
retained lines 1–4 instead. The receiver test now checks both cancellation
and late delivery for drawing and restoration. It also compares repeated
and literal characters under inherited DEC graphics sets. Repeated Unicode
glyphs differed from literal output in 12 of 18 private comparisons. After
matching the native character-set handling for each glyph, all 18 captures
and subsequent application writes matched. These receiver checks do not
establish visual equivalence. PaneSkin emits [literal placeholder cells](12-raster-rollout.md#stable-implementation).

The tradeoff is more data on grid edits. In the same macOS PTY, the title,
badge and main placement used 2,112 → 4,299 bytes for DeepSeek and
1,970 → 4,015 for Huawei. Across the two builds the median round trip
increased by 87–94 µs, measured with pre-encoded requests and a test
cursor report over 1,280 samples per variant. This measures PTY processing
only. Animation selection and image payloads do not incur this expansion.

Unpatched tmux still uses the checkpoint path described below. Mid-edit
shrink can still lose application rows there. No tmux binary or setting is
changed by the installer. This checkpoint does not clear the stable release
gate or confirm that a terminal displayed a submission.

## Re-entry, cleanup and reporting — 2026-12-20

These checks update the redraw and diagnostic results below. They cover
private PTYs on macOS. The outer PTY sees what tmux sent to a client.
It cannot confirm what the compositor displayed.

### Pane graphics

After the application leaves and re-enters the alternate screen, suspend
image placement until a fresh observer result covers that entry and the
current client. A compatible `all` route can resume at a newly authorized
target. Under `on`, keep the application and independently verified native
text running and report `PS_TMUX_REENTRY_UNVERIFIED` after exit. Leave
tmux settings unchanged. Initial presentation and ordinary redraws in
single-pane windows retain the previous policy.

In 144 private tmux trials we compared the pre-guard build with this path.
Each group covered Claude and Codex fixtures with Huawei and DeepSeek.
Every trial reached the first placement and the inner PTY recorded the
application exit marker.

| After first placement | Before | With the guard |
|---|---|---|
| `on`, re-entry, reader draining | 7/12 trials lost packets | 12/12 paused images and reported |
| `on`, re-entry, stalled reader | 12/12 trials lost packets | 12/12 paused images and reported |
| `all`, re-entry, both reader states | 24/24 resumed | 24/24 resumed |
| Ordinary redraw, both modes | 24/24 redrew | 24/24 redrew |

The wrapper can retain a pending deletion for each of the two leased
image IDs. Retry only when all tracked recipients are reachable and the
wrapper still owns the ID. Recheck coverage before the first byte and
finish an open envelope. Never wait for a client to return at exit.
In 18 delayed-route trials, all eight recovered routes retried the missing
deletions, all four unavailable routes exited with a warning and all six
`all` controls avoided duplicate deletion. A pane switch can still lose
traffic beyond the wrapper's view. Ordinary panes stay reply-free.

### Split windows and pane widths

Under D62, a window with multiple panes and `allow-passthrough on`
pauses images from the first observed split, including at startup.
A zoomed pane still has siblings. Keep application traffic and verified
native titles independent. Report `PS_TMUX_SPLIT_UNVERIFIED` after exit.
Closing the other panes cannot prove that redraw has finished. Require
a matching `all` route and a safe target to resume in the same session.
The existing observer checks the layout after a resize. An in-flight
check started before the last resize cannot authorize a new upload.

In the previous build, two-pane focus changes on tmux 3.8a and
3.8-fork lost 50 of 688 upload starts and 53 of 688 deletions under
`on`. One fixed-focus run also lost continuation packets. With the new
guard the same split starts send no image packets. These results concern
private PTY traffic, not incidence in ordinary use.

A resize while waiting for the first application output also invalidates
the initial route. In four startup races, a delayed single-pane observation
previously admitted uploads after a split under `on`. All four now pause.
Both `all` controls still upload. Remember a split even when copy mode
or another check rejects the route. In two trials where the sibling
closed before copy mode ended, images stayed paused until `all` returned.
The split fixture checks byte-for-byte input during both pauses and playback.

A split can also drop an immediate deletion for an existing image.
Retain at most the two owned IDs. A resize invalidates the previous
route even under `all`. A fresh `all` observation can repeat the two
idempotent deletions. A hidden window can instead return with the
same dimensions and weaker passthrough. After a split under `on`, even
if the other panes have since closed, wait for
every viewer's output counter to advance before a single best-effort
retry. The counter is a scheduling hint. It proves neither delivery nor
retirement. Recheck the route before the first retry byte. Drop the
pending work when ownership is lost. Report
`PS_GRAPHICS_CLEANUP_UNCERTAIN` on exit if cleanup remains unverified.
Two private tmux builds with reader stalls of 0, 0.33, 1.5 and 3.2 s
delivered both IDs in eight of eight trials with this retry policy.
An immediate exit, continued backpressure or a change between observations
can still leave a resource behind.

Use the server's own width calculation for U+10EEEE and the complete
placeholder mark set before admitting the pane. Check the server's
`codepoint-widths` against the same column rules used for application
cursor tracking, badge restoration, native titles and copy. An override
that breaks these rules invalidates grid authorization under D62.
Ordinary title overflow on a verified grid still disables only the title
under D64. Reject malformed settings and conflicting entries even when
another entry overrides them. Unrelated ranges remain eligible.

With a two-column middle dot, a 38-column project line extended into
the next row of a 40-column test pane. On two private tmux builds the
guard rejected 22 incompatible layouts and all eight compatible controls
still drew. All 30 retained the fixture text, cursor and exit status.

After a width conflict, discard cached cell evidence on both loss and
recovery, even if both reports arrive before one session tick. Close
any open envelope but issue only owned ID deletions for new cleanup.
Wait for application paint before drawing again. With four runtime
width changes on each build, eight of eight trials held back new uploads
until the application redrew and reported `PS_TMUX_WIDTHS_CHANGED`
once on exit. The observer cannot cover a change entirely between
snapshots. Old cells may remain until replacement by the application.

### Exit diagnostics

For D43 the CLI finishes the bounded log before handing one combined
summary to a worker. It waits up to two seconds for the whole summary,
independently of the final output drain. Keep inherited descriptor flags
and the application exit status. A pre-exec SSH notice has its own 5 ms
wait. A blocked stream can leave the notice incomplete. A controlling
terminal with queued output can still delay kernel teardown.

On blocking and nonblocking streams, 64/64 summaries arrived after
reader stalls of 1.7–3.4 s. Eight permanently full streams retained
the session logs and child statuses. With a simulated SSH environment,
all four launches on full pipes or PTYs started before the reader resumed.
Logs include the recovery action in `session_warning.next`. A timed-out log writer
reports uncertainty separately from known drops and storage errors.

### Cache and optional layers

Rust and Python now reject malformed cache records consistently across
the [round-trip fixtures](../tests/prebuild_roundtrip.py). Catalog locks
and artifact leases explicitly unlock at the end of the owning operation,
including when a concurrent fork still holds a descriptor. Missing static
clips and terminal rejection retain separate evidence per layer. A later
resize can recover a valid clip that did not fit. Native pane titles no
longer acquire image leases.

## Pane observation and text safety — 2026-12-20

The tmux observer wakes the relay when it publishes the initial route,
including an unavailable result. Only the first queued output starts
the existing 16 ms deadline. A late observation cannot reopen a timed-out
route. The presenter uses the accepted cell dimensions during startup
replay and processes later visibility changes through its regular route
check. Even with unchanged cell dimensions, a different client generation
invalidates unsent draws before a selection can overtake its upload.

A pane header capture and its backup share one limit of 128 cells and
64 SGR parameters per captured glyph. Validate the complete capture before
committing cells. If the style palette fills up, roll back its tentative
entries and leave the original grid intact. Native copy layout and drawing
now share the supported glyph widths and 256 UTF-8 bytes per line.

In a private macOS replay on tmux 3.8a and 3.8-fork, long styled lines
returned to the application cursor at all 410 planned write boundaries,
up from 28 of 356. At the first capped write followed by a shrink, 24 of
24 large copy cases matched the undecorated cursor and protected rows,
up from zero. Skipping unsent colors of cancelled glyphs reduced the
largest cancellation tail from 47,187 to 95 bytes. Of 3,420 built-in
copy samples, six required an extra cursor return.

The group target is a scheduling choice. With a simulated 768-byte
acceptance cap on 26 encoded examples, targets of 512, 768, 1,024 and
2,048 bytes required 449, 299, 206 and 108 planned writes respectively.
The last two incurred 184 and 182 additional cuts within groups, the
first two none. At arbitrary short writes a resize can still lose rows
before rollback can start. Both tested tmux builds had already lost the
protected rows at offsets 719 and 728 in the wide-grid example below.

Neither a pane activity event nor an empty local terminal queue proves
that a shared client received a redraw. Even after both signals, a stalled
outer client missed packets in eight of eight re-entry trials with
passthrough set to `on`. In a separate two-pane experiment a synthetic
graphics reply followed the active pane after a switch in eight of eight
trials. Ordinary panes remain reply-free. The wrapper leaves tmux settings
unchanged. See [exit diagnostics](#exit-diagnostics) for the current
reporting deadline and the limits of delivery.

## Pane resize and job control — 2026-12-20

Large placeholder runs, styled badges, titles and backed-up text now
return to the application cursor between bounded groups of cells. Preserve
each placeholder with its marks and restart at the next column in the same
synchronized update. The 768-byte target reflects the measured writable
capacity of one macOS PTY. It gives no atomicity guarantee.

Private tmux 3.8a and 3.8-fork replays matched all 24 complete captures
including the cursor and subsequent REP. Shrinking to 16×12 after the first
capped write preserved the cursor and protected row markers in 18/18 wide
or styled cases, up from 0/18. Median raw PTY time over 512 alternating
trials was 109.4 → 109.5 µs at 102×42 and 10.3 → 17.1 µs at 236×3. A forced
interruption of that wider grid was safe at offsets 720, 721 and 727, but
not at 719 or 728, when the cursor was still away from its anchor.

Skipping an unsafe title restore now continues to the next cleanup in the
same tick. Revocation that leaves zero bytes after a completed upload no
longer needs a writable event. During a child stop the relay gives pending
tmux cleanup 400 ms without progress. It cancels only wholly unsent work,
keeps image leases until exit, reports cleanup uncertainty and never replays
a cancelled delete after resume. An open graphics envelope must finish.
After it finishes, the next deletion has a fresh opportunity to run.

On a full private tmux PTY, stopping the child with a 3 s or 1.35 s reader
pause took 405 and 413 ms to suspend the wrapper, down from 3,007 and
1,354 ms. No deletion was possible before these stops. A 250 or 350 ms
pause still allowed both deletes. Three partially written frame replays
completed the transfer and both deletes after the reader returned. All
preserved the resume marker and child exit code 29. A permanently blocked
terminal can still delay suspension mid-envelope and prevent notice delivery.

### Redraw delivery

On tmux 3.8-fork+392782ae02ac with DeepSeek, a Codex fixture left and
re-entered the alternate screen at six different frame selections. A
private outer PTY missed graphics packets in 16/18 runs under `on` and
0/18 under `all`. In eight pairs, identical tmux observations preceded
different delivery outcomes depending on whether the outer client had
drained the redraw. Pane state alone cannot prove delivery. The same
screen clear without re-entry showed no losses in six runs per policy.
The ordinary pane route remains under evaluation. No passthrough setting
or first-command probe has been changed.

## Backpressure and resize follow-up — 2026-12-20

The following observations supersede the earlier measurements only for the
specified cases. Stable release remains gated by mid-edit resize, late input
ownership, teardown with a blocked terminal and tmux redraw delivery.

- Direct selection timeouts still fail. One unanswered, fully written
  selection can be identified by its exact positive query reply immediately
  followed by the next live cleanup fence. The ledger must accept that fence.
  Four private PTY pairs went from 20 extra bytes each to zero. With a 10 ms
  gap the first reply stays with the application, outside the 2 ms hold.
- When the disabled surface's next deletion expires wholly unsent, the
  writer can send one reply-free batch for up to three known IDs before
  application output can reuse them. This requires a safe parser boundary
  and no pending text restoration. Resume cancels an unstarted batch.
  Sending it proves no removal. Keep the cleanup uncertainty notice.
- An unanswered upload's exact pair can still be recognized while that
  replacement is queued and for up to 400 ms after the write. This adds
  no request or wakeup. Application output, revocation or an uninspected
  input interval invalidates matching. No matching extends the original
  transaction deadline or promotes a timed-out frame.
- A large tmux edit returns to the application cursor between row groups
  inside the synchronized update. The 768-byte target reflects one macOS
  PTY's writable capacity. A long row can exceed it. After the first
  768-byte-capped write on a 157×76 screen, five shrink cases matched the
  control cursor and five protected columns, up from zero. Median raw PTY
  replay cost rose from 66 to 113 µs for placement and 67 to 116 µs for
  relayout. Frame updates do not rewrite this grid. A cut inside a group
  can still affect cursor clamping and row retention on resize.
- A short relayout now counts both synchronization markers and avoids
  repeating an already completed restore. On a 91-byte replay shrinking
  from 80×24 to 16×12, offsets 36–55 matched the cursor and protected
  row markers at 20/20 cuts, up from 0/20. At offset 56 the next cursor
  move had taken effect. Neither 16×12 nor 50×12 matched the control.

See the [measurements and remaining gates](12-raster-rollout.md#backpressure-and-motion-follow-up)
for the slow-upload fix, window sampling and residual failure cases.

## Reply ownership and job control review — 2026-12-20

Direct reply matching starts when the corresponding complete command has
been written. A split action reply can finish after the query write. A
query that started too early or a prefix from a previous request cannot
complete the current request. Every upload uses a fresh image number.
A layer rejects image IDs already held by another layer. A timeout still
fails the frame. During the very next cleanup, one unanswered frame can
be identified by its exact positive image/slot reply immediately followed
by the positive reply to its unique query. Both commands must have been
fully written, including when a stalled upload finishes after timeout. The
pair shares one 512-byte buffer and the original 2 ms hold limit. An
unmatched, interrupted, pasted or conflicting sequence is preserved.
The [direct terminal release gate](12-raster-rollout.md#direct-terminal-and-input-checks)
remains open.

A private macOS PTY replay saw 97 repeated stops in 100 rapid resumes before
the fix and none in 100 after it. The monitor now tags stop reports with
the latest resume generation it processed. The relay ignores older reports.
A subsequent Ctrl-Z still stops the process.

### Resize during a grid edit

The writer now ends an upload slice before starting the grid update. This
allows a fresh geometry check and leaves the full 16 KiB write budget for
the edit. Replaying the writer's accepted prefixes in private tmux panes
matched the undecorated cursor and text after typing `ABC` in 35/35 cases,
up from 20/35 across seven sizes. The 16×12 case improved from 0/5 to 5/5.

A forced short write after the first cursor move still matched only 20/35
on a blank grid. When a 24-row numbered grid shrank to 50×12, the cursor
matched but tmux kept rows 01–12 in place of 04–15 in both forced trials.
Cancelling unsent edits cannot restore those rows. Neither a newline nor
using the application's saved cursor is safe. Atomic resize remains open.

### Real terminal checks

On macOS arm64 with Ghostty 1.4.0-HEAD+422e5221a and tmux
3.8-fork+392782ae02ac, the private probe passed direct 8/8 and passthrough
`all` 4/4. With `on`, the first outer cursor query timed out 4/4. Waiting
500 ms before the probe also failed. Waiting 150 ms *after* entering the
inner alternate screen passed 3/3 in a separate diagnostic. The release
probe retains the immediate check. A delay cannot certify redraw delivery.

Window-only compositor sampling of a Codex startup replay found 89, 85 and
88 changes in the central red-channel hash during seconds 0.5–2.9 of the
Huawei entrance, respectively direct, `on` and `all`. The longest gaps between
changes were 166, 185 and 162 ms. A missing-theme control showed no changes.
The `all` run lost its target on a subsequent resize. DeepSeek showed motion
in earlier 157×76 samples, while the same recording at 157×36 failed target
recognition. These measurements include native text and cannot distinguish
individual source frames or certify smoothness, flicker or visual quality.
The installed Claude and Codex CLIs separately passed private tmux region
recovery with both themes.

### Delayed monitor reports after terminal hangup

The relay still aborts after 250 ms and closes the child PTY before waiting
for monitor cleanup. If the monitor reports an application exit during
that cleanup, the relay now returns the reported status and records the
timeout as `PS_TRANSPORT_FAILED`. Without an application report the timeout
remains a session failure.

On macOS arm64, a private PTY handler stopped the monitor, wrote 0 to
262,144 bytes and exited. Process inspection verified that the application
had exited before the deadline. With the monitor released after 300, 340
or 380 ms, 0 of 12 exits survived on `416bdfa` and 12 of 12 survived after
the fix. At 100 and 200 ms both builds preserved all 8 exits. At 550 ms,
beyond both the drain and cleanup deadlines, all 4 runs per build timed
out. The regression test uses the private slave's hangup event to release
the monitor. This schedule reproduces one cause of lost status. Earlier
timeouts under system load lacked process-state observations.

## Runtime and cache review — 2026-12-19

The relay consumes queued exit reports before requesting hangup. The monitor
resumes a stopped group for hangup handling. A disconnected output drain
retains the known application status and the hangup marker. Monitor failure
and terminal restoration have independent evidence. Diagnostic links use
`logs --session <ID>` to survive concurrent launches. Before suspending, the
relay checks for a queued application exit or a pending host resume. Private
PTY tests cover a single resume with the application stopped or already dead.

After child exit, quiet tmux cleanup leaves terminal input to the shell.
A dedicated direct terminal can still deliver a pending reply. Once the
last reply is confirmed, subsequent input stays with the caller. Resize
revocation finishes any started protocol envelope and skips pending cell
edits. It retains the cursor restoration if the update already moved the
cursor. New edits wait for confirmed dimensions. Rejected capture attempts
preserve the longer retry delay. Overlay raster changes advance the worker
sequence and a rejected badge request leaves the other layers active.

Private tmux tests on macOS covered badge/title restoration and region
recovery. A partial erase followed by resize restored the expected cursor
for 81×25, 50×18 and 50×12 from 80×24. At 16×12 the original cursor column
was outside the new width. tmux clipped the restoring CUP, leaving a one-cell
difference after the next three characters. If a direct text update has
already printed a glyph, losing the scratch cells can also prevent restoring
the previous character for REP. Cleanup remains uncertain in these cases.

On 2026-12-20 the writer began ending an upload before a pane grid edit.
This gives the edit a fresh geometry check and the full 16 KiB write budget.
In private tmux replays, a 16,364-byte relayout upload previously left 20
bytes for the edit, enough to move the cursor. After resize, the cursor and
subsequent `ABC` output matched the undecorated control in 20 of 35 trials.
Deferring the edit gave 35 of 35 matches across seven sizes, including five
of five at 16×12. A forced short write inside the erase still gave only 20
of 35 matches. A PTY write can split even a small edit. If geometry is lost
after a cursor move, cleanup still cancels unsent cell edits and attempts
the original CUP. The session reports uncertain cleanup unless the child
replaces the affected screen.

Interactive SSH launches use the existing terminal with a notice and no
graphics. Recognized noninteractive modes retain their streams through exec.
Local launches still use trial playback pending measured rate ceilings.
Tests with supplied limits check the pause diagnostic and input preservation.

The [internal cache selection](reference/builtin-cache-contract.md) now
binds each profile to its build key. A matching companion upgrades an old
selection on explicit build. The installed-wheel test built all four Huawei
profiles and confirmed warm reuse without rendering. A separate cold build
produced both DeepSeek packs. The release binary verified both themes in
isolated caches. Private tmux clients resumed DeepSeek frame selection after
three window switches each with passthrough set to `on` and `all`.

## Terminal hangup and application status — 2026-12-19

PaneSkin now handles a disconnected outer terminal separately from a live
terminal receiving an explicit signal. It forwards one hangup through the
existing monitor and drains the child PTY into a fixed scratch buffer for up
to 250 ms while waiting for the application's status. A timeout remains a
failure and goes through the existing child cleanup path. A late signal
delivery error cannot replace an already observed application exit. The
relay checks for a missing status in either order of monitor exit and EOF.

The separation of terminal revocation and application status follows the
[sudo PTY relay](https://github.com/sudo-project/sudo/blob/main/src/exec_pty.c)
and [monitor](https://github.com/sudo-project/sudo/blob/main/src/exec_monitor.c).
PaneSkin uses its own bounded grace period so the application can finish a
final write without blocking on the disconnected display.

On macOS, closing a private tmux pane after three graphics frame selections
reproduced EIO on the previous local build in 20 of 20 trials. With the fix,
10 trials preserved SIGHUP and 10 preserved exit 42 from a handler that wrote
final output. Each theme ran five trials per case. The test used the Codex
startup fixture, a scripted application and a PTY advertising Ghostty
capabilities. It did not verify displayed pixels or graphics cleanup after
pane destruction. These reproductions cannot identify the cause of every
historical failure.

Regression checks included `cargo test --workspace --all-features --locked`
(345 tests on macOS and 328 in a Linux arm64 container) and 11 scripted
playback cases on each platform. All 28 private PTY cases passed on macOS.
Linux passed 27 and skipped the Darwin-specific monitor regression.
These tests do not measure visible pixels or sustained frame rates.

## Welcome directories with spaces — 2026-12-08

The launcher records the inherited working directory once in memory. Both
adapters can compare its absolute or home-relative spelling with the complete
directory field on the welcome screen. Comparison uses displayed cells, so
literal spaces and gaps created by cursor movement have the same meaning.
Extra text, wrapped fields and fields that reach the right edge fail the exact
match. The existing recognition of simple paths still works when the CLI
displays a different working directory. A rejected directory now has the
redacted diagnostic reason `welcome_directory_unconfirmed`.

In private tmux sessions, real Codex with DeepSeek and Claude with Huawei
submitted title, badge and animation in directories containing spaces. A
separate Claude test with wide characters in the directory name reached
the adapter but did not consistently pass tmux's independent drawing checks.

## Default theme selection — 2026-12-03

Omitting `--theme` chooses one eligible built-in per session. The asset worker
opens candidates in random order and keeps the lease for the first valid
base pack. It checks the source stamp, selected manifest and pack length at
selection time. Individual PNGs are verified as they are read. The optional
DeepSeek action pack can fail independently of the base theme.

Private tmux checks covered two available themes, either theme alone, missing
or damaged manifests, and an unavailable explicitly requested theme. With no
eligible theme, the application retained its exit status and PaneSkin reported
`PS_NO_ELIGIBLE_THEME`. Separate real Codex and Claude sessions displayed
Huawei and DeepSeek respectively and kept their selections across window
switches. The dedicated-window argument path was checked with a stand-in for
macOS `open` and a private PTY.

## DeepSeek random idle actions — 2026-12-03

Both app launchers select one of two openings, then play complete two-second
breathing loops between two occasional actions. Each group includes the turn
and the shy reaction once, with their order and entry points chosen per session.
The approved revision 58 shy master uses one transition frame on entry and
includes the return to breathing in its 120 frames at 24 fps.

`paneskin build deepseek` publishes two packs in one cache selection.
`transparent` contains the openings, breathing loop and branding. `idle_actions`
contains both actions. Each clip retains all five raster sizes. The worker
uses a pack index and a blob index to read each frame on the same playback
timeline and within the existing per-frame budget.

On this Mac the cold build took 11 min 42 s. The two packs measured 679,835,330
and 576,386,286 bytes respectively. A second build reused both, and
`paneskin doctor deepseek` verified their contents. All 600 shy-reaction
rasters matched the RGBA compositions from the reviewed master, pixel for
pixel. In separate private tmux sessions, the installed binary selected both
actions and returned to breathing on real Codex and Claude. The inline client
observed 113 shy and 119 turn frame selections on Codex, and 103 shy and 119
turn selections on Claude. These counts measure protocol delivery.

A private Claude session with a headless Ghostty decoder also matched the
1440-wide idle PNGs to their exact file paths, offsets and digests across both
pack snapshots. That probe supplied the local receiver verdict. With the
action pack absent from an isolated cache, the installed CLI kept the breathing
loop, reported `PS_IDLE_ACTIONS_UNAVAILABLE` in the session log and exited
with the application's status.

## tmux external editor return — 2026-12-02

A repeated alternate-screen entry suspends overlay authority while the nested
TUI owns the pane. The monitor continues checking persistent terminal modes.
A physical screen exit discards cell and cursor evidence. After re-entry the
adapter must recognize the application again and the runtime must prove the
new placement. Unsupported terminal effects still invalidate authority.
After proof loss the monitor follows fresh committed output. Before resuming
presentation it checks the adapter's current targets, the new cursor and pen,
and a freshly painted glyph against a version-bound tmux capture. The worker
checks pane identity, addressing modes and parser boundaries on both sides
of the capture. Default blank rows authorize the central artwork. Captured
one-cell text and restorable styles authorize the header separately.

The private tmux editor-return test deliberately changes and restores origin
mode to invalidate the old proof. It uses real Codex and Neovim, discards an empty edit, saves a
multiline draft, resizes during a second edit, and checks the restored title,
badge, footer and advancing animation.

## Shared welcome geometry — 2026-12-02

Codex and Claude recognize their own welcome headers and composer boundaries.
Both pass the intervening rows to the same geometry check, which admits a single
contiguous full-width band of plain cells with room for the existing guards.
Additional content at either edge changes the available dimensions. Two
drawable bands make placement ambiguous and suspend the center decoration.
The calculation is independent of command guide, status and quota wording.

## DeepSeek welcome — 2026-12-01

The user approved the transparent curtsy and idle masters (revision 51) and
the combined entrance (C), in which the whale reveals the character with its
wake and settles into the original print on her apron.
The `--theme deepseek` launch binds a blue whale badge, an application-specific
header, a DeepSeek wordmark and three lines of copy on both CLIs. The 28-frame
lead-in and 108-frame curtsy run once for 5⅔ s. The two-second idle repeats.
Both use 24 fps. The native copy starts 28 frames later to follow the curtsy.
The reviewed framing and handoff are shared by all five prepared raster sizes.
[Theme notes](../themes/README.md#deepseek).

The 70%-width wordmark sweeps outward from its center during the curtsy and is
composited below the original character. The largest stage is 1440×1620. All
920 cached animation rasters across the five sizes matched RGBA compositions
from the reviewed transparent masters. Each copy-on-write pack snapshot is
created by the asset worker from its admitted file descriptor. The worker
verifies the frames read from that snapshot. A verified local Ghostty client
can read a PNG range directly; inline selection checks the complete clip
against the writer's bounded transfer budget.

In a private instance of the installed tmux fork with real Codex and Claude,
a native-size local-file test route delivered about 22–23 intro selections/s
and 23.3–23.6 idle selections/s. The previous 960-wide inline scheduler gave
roughly 14–16 selections/s in a paired run. The native-route harness supplied
the local receiver verdict for its private PTY. The production ancestry check
separately recognized the daily Ghostty client. At 1440×1620 the headless
Ghostty decoder processed PNGs in 17.3 ms at p95 for a 48-frame idle run.

Returning to the same tmux window previously waited for the next visibility
poll. PaneSkin now arms a native `session-window-changed` waiter scoped to the
pane's window and its recipient sessions. On notification the existing worker
takes a fresh client snapshot before authorizing output. Periodic checks still
handle changes such as attach/detach, copy mode and unsupported event commands.
The observer uses an unattached command client and installs no hooks.
[tmux events](https://github.com/tmux/tmux/wiki/Events#events).

Six returns on real CLIs in a private 122×55 pane of the installed tmux fork,
with focus reporting off and no keyboard input, measured the time between
issuing the switch and receiving the first new animation selection:

| DeepSeek with `allow-passthrough all` | Previous median | Updated median | Updated maximum |
| --- | ---: | ---: | ---: |
| Codex | 620 ms | 44 ms | 111 ms |
| Claude | 595 ms | 47 ms | 74 ms |

All twelve returns kept the large image and issued zero full hero uploads or
deletes. In a separate Claude run, `on` replayed the hero exactly once per
return in 108–136 ms. A fixture covers fast round trips that collapse into
one observation and an unattached session switching a linked window.
On the native-file test route, four window returns in one headless Ghostty
Claude session saw the cached 1440-wide image behind the first returning placeholder
in 8–19 ms, then a new frame selection in 42–54 ms. This private PTY supplied
the local-receiver verdict. Desktop composition was not timed. One concurrent
test batch exceeded the timing threshold and one inline run failed its
hidden-pause check. Neither outcome repeated in the paired rerun; the cause
was not established. These numbers describe observations on this machine.

Before the combined entrance update, a direct-terminal test replayed both
application startups. It matched badge, title and animation PNGs against the
cache, acknowledged 30 Codex and 28 Claude
copy updates during the entrance, and verified input and terminal restoration.

Real Claude 2.1.330 in the Agent Bloom working directory reproduced the reported
disappearance in an isolated 187×55 pane on tmux `3.8-fork+6757fa17f111`. A
startup update printed U+2191 outside the art; the terminal state tracker lost
its cursor proof and withdrew every layer. The supported one-cell direction
arrows now retain that proof. The regression covers UTF-8 splits, writes inside
the artwork and variation selectors. On the rebuilt release, the same run
selected 69 intro and 106 idle frames, displayed the three caption stages and
recovered after copy mode. New themed session start records identify the adapter.

Private runs on both applications at their ordinary test sizes and at 187×55
checked the staged Traditional Chinese footer, continued idle and copy-mode
recovery. One 92×44 Codex run briefly lost its theme in the sampled grid;
subsequent runs passed. These observations cover protocol and terminal cells.
The combined entrance received visual approval as an offline sample.
[Private tmux checks](../tests/README.md#current-pane-theme-checks).

### Initial single-action evaluation — 2026-12-01

The initial baseline played one opening followed by one looping idle on both
Codex and Claude. Those clips established the visual reference for subsequent
actions. Each new opening needs its own text reveal cues. Each action inserted
during idle needs a verified return to the breathing loop and a playback choice
that survives a window switch or resize.

Two lifecycle regressions were fixed at this checkpoint. Killing a local-file
session left its APFS pack snapshot behind. A private crash/restart check now
verifies that the next worker reclaims the dead owner's file and retains its
own live snapshot. Under tmux passthrough `on`, one client can miss the base
image when its return and a second viewing session's departure occur between
observations. Subsequent frame edits require that base image. The observer
now replays it when a confirmed window event leaves delivery ambiguous.

The five-raster baseline uses a 354,728,144-byte frame pack. Measure the next
action's incremental cost against the 1 GiB per-pack limit before adding a
series. The first visual review should show the new action in sequence with
the approved clips at daily pane size.

The installed prebuild wheel regenerated the daily DeepSeek artifact from an
empty cache using only its bundled inputs. The source stamp, build key and
artifact ID matched. In the final isolated build, three private tmux returns
per application with passthrough `all` delivered new frame selections in
28–73 ms on Codex and 39–72 ms on Claude.

## Built-in theme migration checkpoint — 2026-11-29

The owner accepted the current Huawei experience as the reference for the next
built-in. Huawei was the default at this checkpoint. Both app launchers accept `--theme huawei`,
and build receipts, health checks and session logs identify the selected theme.
[Theme integration notes](../themes/README.md) describe the package boundary.

| Gate | Verified scope |
| --- | --- |
| B, J — independent targets | A direct PTY peer acknowledged a title-only placement, observed its exact removal before an application overwrite, and verified input and exit status. In a pane, localized header redraws preserve the hero. A failed cached hero frame cleans the hero and its copy; valid headers remain eligible. A broken shared cache or transport can still withdraw the theme. |
| E — pane recovery | Private tmux runs with real Codex and Claude tested focus and copy-mode recovery. The fixture checks committed cells and an upload matching the hero dimensions. Separate replay checks cover an existing, new and reattached client. These are cell/protocol observations. |
| G, M — build and selection | Two test registrations with distinct stamps and profiles can build in one cache and reuse their own selections. Rust rejects a receipt for a different registration. Huawei was the only bundled theme at this checkpoint. The next migration must validate its own artwork and media on each declared compatible app, plus the fallback on an incompatible app and the default Huawei launch. |

Reproduce the runtime and packaging checks from the checkout:

```sh
cargo test --workspace --locked --all-features
cargo build --locked -p paneskin --features graphics-lab --example owned_playback_fixture
python3 tests/owned_playback_smoke.py --binary target/debug/examples/owned_playback_fixture
cargo build --release --locked -p paneskin --features graphics-lab --bin paneskin
uv run --project tools/prebuild --locked python tests/prebuild_wheel.py --paneskin target/release/paneskin
```

Local verification passed 292 Rust tests, 117 prebuild/theme tests, 57 Python
harness tests, 21 PTY forwarding cases, 10 direct playback peer cases and
8 direct launcher peer cases. The installed-wheel cold build prepared all four
Huawei profiles in 184.0 s; a verified warm build took 5.5 s without drawing
frames. These are explicit build-command timings on this machine.

The [private tmux checks](../tests/README.md#current-pane-theme-checks)
require the prepared Huawei cache. Release gates still include visible frame
pacing, same-path input latency and a multi-session soak. The production
launcher currently uses trial animation rates. SSH capability limits and a
real intro-only theme also need integration evidence. Historical checkpoints
below record the behavior verified at the time.

## Default Huawei launch in a tmux pane

On macOS, `paneskin` and `paneskin codex` launch Codex, and `paneskin claude`
launches Claude Code in the current supported Ghostty/tmux pane. The same
adapter and prebuilt artwork supply both the dedicated and pane-local renderers.
The pane renderer uses a quiet virtual placement, two animation frame slots,
and local cell coordinates. It observes the route in a worker. A route failure
preserves application input and exit status and is reported after exit.
D71 also permits theme titles in a supported pane once the renderer verifies
the application title, fit and exact restoration of its cells.

In private real-agent trials under the user's tmux build, Codex 0.172.0 and
Claude Code 2.1.326 displayed the Huawei hero in an 89-column pane. Both kept
the hero visible during the tested text input, returned to the original primary
screen and exited with status 0. Codex selected smaller artwork when narrowed
to 44 columns. Claude hid the artwork in its narrow layout and restored it
when expanded. Secondary layers require a fitting layout and restorable
application state. These checks do not establish universal support for future
application versions or every TUI screen.

See the [pane evidence](evidence/tmux-pane-2026-11-28/README.md) for the
capture method, client replay and controls.

The Huawei hero now scales proportionally within its safe cell rectangle.
Display geometry and cached raster precision are selected independently. The
native pane title and the three copy lines follow terminal typography. See
the [actual before/after placements](evidence/fluid-artwork-sizing/README.md).

## Layout recognition and placement

The adapters locate the application mark, title and composer from rendered
cells. Header versions use semantic-version syntax. The Codex guide and Claude
callouts can occupy different rows. A blank span can become a decoration target
only in a recognized welcome layout. The host separately validates the actual
terminal state, cursor and occupied footprint. A changed or ambiguous layout
can withdraw the target without interrupting the wrapped application.

Initial placement waits for a bounded stable interval derived from startup
output and frame pacing. Recovery uses the next complete authorized layout. A later application write preempts an unstarted graphics probe or
allocation. Overlay rasters and hero tiers are selected from verified cache
dimensions against the measured cell size. The authored timeline, requested
frame rates, protocol timeouts and resource bounds remain explicit policies.

A 13-second direct fullscreen Ghostty trial for each application, using the
configured project directory and prebuilt Huawei cache, reached idle at 11.12 s
(Codex) and 11.56 s (Claude). Each session acknowledged one initial hero
placement, one badge and one title. Window captures showed the central artwork.
These startup observations do not establish continuity for every later prompt.

## Huawei in dedicated direct Ghostty

The fullscreen launcher in the README enables the complete Huawei welcome in
Codex 0.172.0 and Claude Code 2.1.326. The intro holds the settled artwork
until the idle loop begins. The full profile also draws three lines of native
copy. The badge and localized title use independent reversible placements.
The original version text stays visible. Claude restored its themed title
after a Ctrl+L redraw. The observed Codex redraw lost the welcome anchors and
showed the underlying application.

At 274 × 67 cells the approved 41-row band accommodated an 87 × 35-cell
hero (1218 × 1120 source pixels) and six rows for copy. In one warm fullscreen
Codex capture with all layers enabled, the center artwork changed 91 times in
the first 3.3 seconds. Timing and geometry measurements are in
[quality.json](evidence/huawei-integration/quality.json). Title restoration and
redraw results are in [title-overlay.json](evidence/huawei-integration/title-overlay.json).
These dedicated-window measurements predate the pane-local integration documented above.

## Codex 0.172.0 decoration independent of composer contents

The current welcome profile uses its versioned header and directory to identify
the application. The command guide and transcript notice delimit the middle
band. The composer, its padding, footer badge and cursor position no longer
define that band. Existing runtime blank-cell, cursor, damage and synchronized
update checks still apply before graphics output.

The playback peer replaced the composer with Braille in a synchronized update
while a frame fence was outstanding. The image stayed placed. Separate checks
cover transcript collision, clearing the band and resuming the interrupted
timeline. A 272 × 62 real Codex run with a protocol peer retained the placement
from 1.828 s until exit at 14 s, across typing at 5 s and idle at 11.246 s.
Startup guide/layout changes required two earlier withdrawals. Sampled Ghostty
window captures showed the Huawei intro developing into the retained logo.
These samples do not measure continuous screen frame rate.

## Codex refresh with a Braille spinner — 2026-11-28

A direct Ghostty trace recorded a second withdrawal at 2.378 s followed by
permanent terminal-proof invalidation at 2.379 s. The first rejected character
was U+2808. A cursor-position probe in the installed Ghostty tested each
standalone Braille pattern (U+2800 through U+28FF) from column one and observed
column two after every print. The trust monitor now accounts for those patterns
as ordinary single-cell writes. The playback recovery fixture emits U+2808
while the welcome is absent and checks that playback resumes after the repaint.

## Huawei animation in the owned Codex preview — 2026-11-28

The owner found the previous static editing preview acceptable. The experimental
`owned-preview --animation-trial` option now exercises the real Huawei intro
and idle assets. The intro comprises 177 sample slots at 60 Hz followed by an
eight-second hold. Idle comprises 60 slots at 30 Hz followed by a six-second
hold. These are asset timings. The trial leaves production capability policy
and the static preview default intact.

The reactor now reuses its region authorization for an unchanged committed
terminal observation and image dimensions. Changes to trust invalidate the
cached decision. Safe application output can drain while a fully written frame
or selection command awaits its reply. In two 22-second private PTY runs
wrapping real Codex at 272 × 62, the peer counted 24 selections before caching
and 181 after. Median intro selection spacing fell from 99.76 to 17.26 ms.
The peer verifies protocol activity. Visible output and pacing require Ghostty
observation.

A separate 24-second comparison included a mixed Chinese/ASCII draft at five
seconds. Confirmed selections rose from 27 to 191. The peer observed 107 of 128
distinct intro frames and all 42 distinct idle frames. The guide redraw required
a new placement after 110 ms. The placement survived typing until exit.

## Codex draft editing and redraw recovery — 2026-11-28

The dedicated 12-second diagnostic exited on its timer. Its final second showed
alternating incomplete redraws and authorized regions at roughly 32 ms intervals,
then a placement acknowledgment at 10.60 s and exit cleanup at 12.02 s. A private
real-Codex replay with unsubmitted typing independently reproduced a sustained
`welcome_context` rejection. Once the composer has text, the cursor moves and
Codex clears its left shortcut hint. The input itself still reaches Codex.

The guide adapter now treats the recognized single-line composer as protected
while editing. The guide, quota notices and intervening blank area retain their
own checks. Recovery after a previously acknowledged placement can progress under
continuous refresh: complete evaluations must keep authorizing the same region
and image footprint, with a fresh proof at the actual placement. An incompatible
complete evaluation resets that recovery window. For an already placed image,
the relay can join a split synchronized update for up to 12 ms and 16 KiB before
validating the whole batch. Timeout follows the usual withdrawal path.

A release-build private PTY test with real Codex kept the placement while typing
an unsubmitted ASCII draft and, in a separate session, four unsubmitted basic
CJK ideographs. Both ran until exit cleanup without deleting during typing.
The wide-character proof rejects edge wrapping and excludes rows containing
wide glyphs until a full default erase. Multiline input, emoji and IME composition
remain outside this checkpoint. The owner must still verify visible continuity.

Workspace tests (234), strict Clippy, eight owned CLI PTY scenarios and 21
transparent PTY scenarios passed. The separate animated resume fixture timed
out on its first run and passed three subsequent focused runs; the cause of
that intermittent timeout remains open.

## Ghostty recovery diagnostics — 2026-11-28

The owner reproduced persistent disappearance on the guide-aware build. The
135×62 run exited normally and counted two placements. That aggregate omits their
order relative to the guide and shutdown. A private terminal peer with the same
grid and 25% warning recovered, leaving real Ghostty recovery open.

Owned previews now retain the 24 most recent state transitions in a bounded
in-memory ring. Exit logging includes elapsed milliseconds, recognition rejection
tags, proof loss, protocol outcomes and the number of overwritten entries.
Records contain no application text or input. Use the sustained state before
shutdown to distinguish an absent target, a failed proof and an acknowledged
placement that the owner could not see.

## Delayed Codex welcome and Huawei sizing — 2026-11-28

The owner saw the initial Huawei art disappear when Codex added its startup
messages. At 272×62 cells and 14×32 pixels per cell the previous binary also
withdrew at 2.11 seconds in a private PTY running Codex 0.172.0 and remained
hidden until exit. Cumulative placement counts could include multiple placements
before the delayed screen appeared.

The adapter recognizes the recorded command guide and its optional quota notice,
excludes the prompt and both notice regions, and requires the intervening band to
be blank. Original application byte replay also exposed an independent trust
failure on the OSC 7501 program status report. Ghostty's pinned stream handler
ignores that action. The owned proof now accepts the idle/working grammar with
a bounded application identifier. Other unrecognized effects can still revoke
authority.

Huawei uses exact 2× placement when the whole footprint fits and a single KGP
cell dimension can specify the scaled size exactly. A 640×576 frame becomes
1280×1152 in the observed geometry. The host checks all 92×36 occupied cells
and reuses the cached PNG. In a real Codex run with a scripted protocol peer,
the guide arrived at 2.71 seconds, placement was acknowledged after the guide,
and the final placement lasted from 5.32 seconds until test termination at
12 seconds. Redraws can cause brief withdrawals. Visible size and continuity
in the owner's Ghostty window still require visual review.

## Owned output coexistence and recovery — 2026-11-26

Owner testing confirmed a visible Huawei frame, followed by withdrawal on Codex
output (`application_output`). The previous one-shot preview revoked on every
application update; it did not test whether the occupied rectangle was affected.

The owned experiment now preflights complete bounded application batches against
its actual image cell rectangle and adapter ownership. Audited terminal operations
must preserve that rectangle throughout the batch, not merely leave it blank at
the end. A safe batch drains completely before another graphics action or child
batch; partial terminal writes retain that obligation. Unknown or conflicting
updates withdraw first, await the deletion barrier, then forward unchanged bytes.
A freshly recognized, trusted region permits re-placement. Animated
recovery reloads the paused sample and advances time only after placement is
confirmed. Input itself is forwarded without assuming it changes the screen.
Resize/suspend and lost provenance still disable this experimental path; resize
recovery and arbitrary transcript layouts are not implemented.

Regression evidence: all 229 Rust tests, six static CLI PTY cases (included in
Rust integration), six animation PTY cases, 21 transparent PTY tests, strict
Clippy and changed Python Ruff checks passed. The three new coexistence/recovery
cases fail on their frozen predecessor binaries. Tests also cover intermediate
write-and-erase damage, incomplete sequences, partially committed application
batches and repeated withdrawal while deletion is queued. No real-terminal
continuity or FPS claim follows from scripted peers. Owner verification of the
new Codex hint layout remains pending; no private app content was logged.

## Owned Session animation integration — 2026-11-25

The experimental runtime now connects existing Playback, AssetWorker and Image
state machines. Initial placement confirmation releases logical time. Each update
loads the currently requested cached sample asynchronously, uploads only into the
noncurrent slot, and selects after correlated completion. Stale loaded or ready
samples are discarded; discarding a ready sample preserves its physical slot so
later updates cannot append a third frame. Repeated quiet samples reuse the current
blob. Selection spacing starts at the previous confirmed placement/selection,
preventing variable upload latency from bunching selections.

Animated media requires explicit known terminal and host ceilings through the
existing local rate policy. Unknown ceilings disable animation without preventing
the child from running. The ordinary CLI remains static; the test-only executable
supplies ceilings for a scripted peer, not fabricated Ghostty capability. Input,
output, resize and trust loss still revoke this owned experiment permanently.
Logical pause is recorded, but safe reauthorization/resume, concurrent application
updates, sustained performance policy and full Huawei composition remain unfinished.

Private PTY coverage exercises normal intro/idle double buffering, unknown terminal
and host ceilings, rejected frame uploads and input during updates. It verifies
input/exit preservation and a cleanup barrier before conflicting application output.
Protocol completion is not evidence of visible frames or measured FPS. Isolated
formatting, strict Clippy, full Rust tests, five animation PTY cases, default build,
21 transparent PTY scenarios and Ruff passed; see
[evidence](evidence/owned-animation-2026-11-25/verification.json).

## Owned direct Huawei static preview — 2026-11-25

The owner accepted D68. The `graphics-lab` build adds `owned-preview --app
claude|codex --cache ABS --owned-terminal -- [APP_ARGS]` for a new, exclusive
direct window. Ordinary `run` remains transparent. The experimental entry resets
only its explicitly owned surface before starting the application and measures
cell pixels with CSI 16t (200 ms nominal timeout). Missing geometry disables art
and forwards remaining startup input; no untagged geometry query runs alongside
the application. Existing terminals, tmux and SSH are outside this entry.

Application adapters supply candidate regions; generic Session independently
checks committed output, known blank provenance, exact cursor agreement, geometry
and a supported parser subset. Unknown controls/glyphs revoke authority. The
asset worker reads the prebuilt Huawei `dark_full/static/large` frame; native
pixels are centered in cell space only if the complete image fits. At this earlier checkpoint startup used a 50 ms quiet window. The current
startup policy is described above. Terminal-assigned
allocation and tagged acknowledgements precede placement. Conflicting output after
allocation is held through an owned deletion barrier or timeout; input forwarding
continues. Asset lock contention has a bounded retry wake and never locks Session.

This first preview latches off after input, application redraw, resize or suspend.
It does not claim animation, pause/resume, concurrent redraw, native copy, logo/title
replacement, tmux coexistence or final theme layout. Full V1 obligations remain.
A partly written graphics envelope must finish before application output or suspend;
a reply timeout cannot safely cancel half a terminal sequence. A permanently blocked
terminal device can therefore still block this path. Cleanup failure is reported
explicitly after exit; the dedicated window is then disposable.

Private PTY tests run the actual CLI with reviewed application traces, validate the
uploaded bytes against the cache, preserve input/exit status, exercise missing
geometry/query replies and check cleanup ordering. Final isolated verification passed 225 Rust tests, 21 transparent PTY scenarios,
44 Python graphics tests, formatting and Clippy. Real Codex 0.172.0 startup also
placed and removed the actual Huawei frame against a scripted terminal peer;
Claude 2.1.326 awaits its directory-trust interaction and welcome verification.
These checks are not real terminal pixel evidence. Source, checks and remaining visual work are recorded
in [owned-preview evidence](evidence/owned-preview-2026-11-25/README.md).

## Owned removal output ordering — 2026-11-25

Encoded requests now identify removal operations through immutable metadata derived
from Withdraw/Delete. Session's single writer separates closed admission, owned
removal admission and full admission. Poll readiness and write dispatch use the
same predicate. At an explicitly authorized committed protocol boundary, a removal
can precede queued application bytes without a current scene lease. It still needs
resource ownership and transport permission; parser ground alone does not grant it.
Ordinary image/query requests keep application priority. Started envelopes finish
without interleaving, and existing poisoned-writer behavior is unchanged.

Tests exercise direct withdrawal and tmux deletion, cancellation of an unsent
frame, closed admission, backpressure, partial writes, completion after permission
revocation and exact application-byte observation. Sending removal does not complete
the image's pending operation. Independent review and detached verification passed
213 Rust tests, 21 PTY scenarios, formatting, Clippy and default build. See
[verification](evidence/removal-ordering-2026-11-25/verification.json).

The production relay still uses closed admission. Region/transport authorization,
holding conflicting output through a cleanup barrier and handling failed cleanup
remain controller work; this checkpoint proves byte ordering only. The proposed
additional owned-window experience entry awaits owner review and is not implemented.

## Live cursor evidence and tmux probe correction — 2026-11-25

The user-run second integration attempt passed direct protocol/cursor checks.
Private tmux passed the graphics reply checks but failed cursor checks: even a
no-image CUP control followed by a separately wrapped CPR reported `1;1`.
Inspection of the installed binary confirms that tmux resets outer cursor and
margins after each raw passthrough envelope. The original reports remain preserved
in [attempt 2](evidence/ghostty-integration-2026-11-25/README.md#attempt-2).

The corrected integration probe keeps setup, action and observation in one
envelope and establishes identical state independently for each comparison.
Reports explicitly limit cursor evidence to that envelope. The legacy fixture
probe now rejects its unsupported tmux cursor checks and strengthens direct
position/wrap baselines. Independent review and isolated old/new verification
passed 44 graphics tests and Ruff checks. Live rerun is pending; no cross-envelope,
tmux application-coexistence or Huawei visual acceptance is implied. Ordinary
`run` remains transparent. Cleanup ordering work was deferred to diagnose this
live failure; it is still required along with trusted placement.

## Assigned image uploads and writer integration — 2026-11-25

The encoder now supports tagged PNG queries and uploads requesting a terminal-assigned
image ID. Image operations and these requests share immutable encoded bytes plus
response expectations. The single writer owns that encoded request and a request
token; the controller retains image tickets separately. Rejection and cancellation
return the same allocation, without copying payloads. Existing envelope limits,
partial-write ordering and poisoned-writer behavior remain intact.

After a successful, correlated initial upload and an independent ID ownership
check, the image state can start with its existing first frame. It rejects another
initial upload, and subsequent updates retain the two-slot limit. No ID registry
or display authority is implied by this constructor.

A controlled integration test reads a PNG through the asset worker, sends allocation
and query bytes through Session's writer and a real Unix socket pair, then routes
peer replies through the input filter and pending ledger. Application bytes and
pasted reply-shaped text remain intact. A missing barrier retains the reported ID
for caller cleanup and does not promote playback. This uses the small cache fixture;
it is not a real terminal or a Huawei visual result, and does not test live deletion.
Independent review and detached checks passed 211 Rust tests, 21 PTY scenarios,
Clippy, formatting and default build. See
[verification](evidence/graphics-allocation-2026-11-25/verification.json).

Runtime admission, ID collision handling, cleanup-before-application-output and
trusted placement still need connection. Bracketing untagged state replies with
KGP query ACKs was rejected as sufficient ownership evidence; no such bootstrap
was introduced. Ordinary `run` remains transparent.

## Huawei native content and shared timing — 2026-11-25

The entry crate now projects the packaged presentation record into typed internal
Huawei content for both applications, Traditional/Simplified Chinese and dark/light
palettes. Its data remains the single source for titles, colors, tracking, rules,
spacing and motion parameters. Interface titles use `header`; legacy window-title
strings are not activated. The theme does not import an adapter implementation.

Native copy sampling returns three centered lines of plain text/style spans and
an absolute logical update deadline. It retains the original reveal thresholds,
width-preserving hidden spaces, colors and quiet/sheen cycle. The controller must
supply the same paused logical time used by the artwork: copy reveals at 2.95–4.05 s
while the image is still in its initial quiet hold, rather than waiting for Idle.
Overwide/unsupported copy is rejected as a group, without truncation or ANSI output.
Late sampling now schedules the next original sheen boundary instead of carrying
that lateness into the next deadline; sample-time colors remain source-equivalent.

Eight new tests cover all authored content combinations, source rejection, motion
edges, frame deadline drift and composition with Playback pause/resume. Independent
review and isolated red/green verification are recorded in
[evidence](evidence/huawei-content-2026-11-25/verification.json). Final detached checks
passed 208 Rust tests, Clippy, formatting and default build. Direct optional serde
and unicode-width use adds no resolved dependency version changes.

This is internal `graphics-lab` content, not a new user-visible CLI or a published
theme format. Layout-tier admission, terminal width agreement, safe rendering,
source suppression and native style/cursor preservation still need integration.
Ordinary `run` remains transparent; no live visual acceptance is claimed.

## Independent Huawei badge cache — 2026-11-25

Each Huawei profile now includes an independent static badge clip with two finite
sample sizes, derived from the existing master and accepted badge material. Badge
pixels are identical across palette/layout profiles and never baked into the hero.
The Rust health check requires its dimensions and single-frame timeline. Generator
source identity changes invalidate old selections through the existing explicit
build path; ordinary startup still does not build assets.

An installed wheel built from an sdist passed the real Rust build/doctor path
outside the checkout: four complete profiles, Python-free readonly doctor, warm
reuse and a renderer trap. This run measured 68.126 s cold and 3.346 s warm; these
are local build observations, not application-startup measurements. Final isolated
checks passed 200 Rust tests, 107 Python tests, Clippy, formatting and default build.
See [verification](evidence/huawei-badge-2026-11-25/verification.json).

During verification, short CPU contention reproduced a pre-existing adapter test
failure on the unchanged baseline: semantic replay accidentally used the live
2 ms wall-clock guard. Those fixtures now use the existing injectable elapsed
clock; the real runtime budget and its dedicated cutoff tests are unchanged.
The initial failure and independent baseline red/green evidence are retained.
Static badge previews were inspected. Live target replacement, native text,
positioning and terminal scaling/visual acceptance remain pending.

## Bounded reply input and pending requests — 2026-11-25

Experimental graphics utilities now frame complete replies with a 512-byte hold
buffer, a fixed 2 ms hold deadline and at most 16 KiB processed per call. Exact
bracketed-paste markers protect literal pasted content, including reply-shaped
bytes, noncanonical delimiter lookalikes and interrupted control sequences.
At this checkpoint all expired input was forwarded. The December 20 update
above describes the later, narrowly scoped cleanup rule. Incomplete and
malformed replies remain ineligible.

A single pending-request ledger correlates an action with a fresh query barrier,
keeps reported allocations through failure, rejects duplicate/uncertain evidence,
and guards cancellation with increasing generation/sequence tokens. Query-only,
positive-action, missing-ACK and barrier-only outcomes remain distinct. Query
nonces must stay separate from action image IDs for the transport lifetime;
caller quarantine is still required before reusing a timed-out action's reply
shape. Matching alone never establishes terminal ownership or display authority.

Independent review found and corrected paste-marker and stale-token edge cases.
The final detached-worktree verification passed 200 Rust tests, Clippy, formatting
and the default build. The 21 added tests include stream/ledger composition,
timeouts, cancellation, all delimiter splits and deterministic byte preservation.
See [verification](evidence/graphics-input-2026-11-25/verification.json).

These utilities are not wired into Session yet. The reactor must enforce hold
and request deadlines, retire or taint requests when inspection stops, reserve
forwarding capacity and flush held bytes on cancellation/EOF. Ordinary `run`
remains transparent. Real ownership, routing latency and Huawei display still
need their integration and terminal acceptance checks.

## Rust graphics reply contract — 2026-11-25

The experimental graphics module now parses one bounded, complete KGP reply into
borrowed fields, including image number, placement and animation frame number.
Exact expected-field matching is separate from positive/error status. Allocation
errors may identify only the requested image number; a positive allocation reply
must also contain an assigned image ID. Unknown, duplicate, invalid and oversized
fields are rejected without consuming any application input.

Prepared operations derive their expected response fields and positive-ACK
requirement from the same operation used for encoding. The offline graphics
fixture generator uses this requirement instead of maintaining its own boolean
table. A missing required ACK cannot be replaced by a successful query ACK.
Operations without a required positive ACK still need verified action support and
a correlated completion barrier; neither parsing nor matching proves ownership,
successful presentation, or safe input consumption.

The preserved Ghostty replies, including the previously rejected `r=2` response,
are replayed in Rust tests. Independent review found no blocking issue. Isolated
verification and fixture comparison are recorded in
[evidence](evidence/graphics-replies-2026-11-25/verification.json).
Pending-query lifetime, collision handling, bounded input buffering and Session
routing remain to be connected before any reply can be removed from application
input. Ordinary `run` remains transparent.

## Worker-owned cache subsets — 2026-11-25

The generic asset worker can now open an explicit subset of a theme selection
under one catalog snapshot. All requested references and leases are fixed before
the catalog lock is released; manifest verification stays on the worker thread.
Source indices preserve caller order. Layout changes can read a different selected
pack without reopening current references or creating another worker/budget.
Unrequested profiles are untouched, and a failed profile remains isolated from
usable siblings for that worker's lifetime.

The intended Huawei subset is one palette's full/flower-only pair. Requested
manifests load together on the first request; frames remain on demand. Shared
16 MiB PNG reservations exclude metadata, whose memory cost remains to be measured.
Independent review found no blocking issue. Detached-worktree checks passed 175
Rust tests, 21 PTY scenarios, default build, Clippy and formatting. See
[verification](evidence/profile-worker-2026-11-25/verification.json).
This prepares runtime loading; it does not connect theme display to ordinary `run`.

## First live integration result — 2026-11-25

The user-run direct probe confirmed terminal-assigned image IDs, distinct IDs for
repeated image numbers, placement ID replies and an appended-frame acknowledgment.
It also showed that alternate-screen reentry retained nondefault margins and
autowrap: a screen switch alone cannot establish trusted default terminal modes.
The probe stopped on the frame ACK because its own parser omitted the `r` field;
tmux was not attempted. The raw replies are preserved in
[evidence](evidence/ghostty-integration-2026-11-25/README.md).

The parser now retains and correlates the frame number. A recorded-response test
and the updated private-PTY peer failed against the old parser and passed after
the fix; all 40 graphics tests and Ruff passed in an isolated worktree. The
remaining real-terminal operations still need a fresh run. This is a probe fix,
not live Huawei activation or a visual-performance claim.

## Owned terminal integration probe — 2026-11-25

A supplementary `graphics_review_bundle.py prepare --integration` suite records
full bounded protocol exchanges for terminal-assigned image IDs, placement ACKs,
frame actions, cursor preservation and direct-only alternate-state queries. It
prepares a fresh Ghostty launch command and uses only a temporary private tmux
server. Input hashes and single-use results prevent accidental reuse after edits.
Missing state replies are inconclusive. A restored but inconclusive/explicitly
unsupported direct result can still collect the independent tmux result.

Independent review corrected inner/outer initialization, cursor baseline checks,
placement correlation and signal restoration. Detached-worktree checks passed
39 graphics tests (including two actual child-process/private-PTY lifecycle cases),
Ruff and formatting. No GUI or active user terminal was used. See
[verification](evidence/integration-probe-2026-11-25/verification.json) and the
[probe boundaries](reference/graphics-capability-checkpoint.md#integration-ownership-probe--2026-11-25).
Real Ghostty/tmux replies remain to be collected; pixel presentation, pacing,
resource recovery and application coexistence remain unverified.

## Welcome decoration candidates — 2026-11-25

The built-in Claude/Codex adapters now return an optional decoration rectangle
for the recorded empty welcome layouts. Exact prompt/footer/directory anchors,
guard rows and unstyled empty cells exclude warnings, transcript content and
styled prompt padding. The generic prediction view exposes a modeled plain-blank
predicate without clearing inherited-state or parser uncertainty. Candidates keep
the observation epoch and status; they do not authorize graphics or replacement.

Recorded Claude 118×28 and 238×58 layouts and Codex 238×58 produce bounded bands.
Mutation tests revoke the band for text, colored spaces, missing anchors, cursor
movement and changed geometry. A real Codex warning/status screen retains its
header candidates but has no decoration candidate. Session must separately revoke
on resize even if a later prediction happens to retain matching anchors.

Detached-worktree checks passed 170 Rust tests, Clippy, formatting and parser-feature
checks. See [verification](evidence/welcome-candidates-2026-11-25/verification.json).
Live cell trust, target validity, placement and withdrawal remain integration gates;
normal `run` remains transparent.

## Explicit Huawei build and cache health commands — 2026-11-25

`paneskin build huawei` calls the matching installed Python companion and prepares
the four current hero-image profiles (dark/light × full/flower-only). All four
must validate before an atomic theme selection replaces the previous one. Source
and toolchain fingerprints permit warm validation without generating PNGs. The
existing generic `--source` prebuilder and raw-PNG build-key contract are retained.

`paneskin doctor huawei` reads and pins that selection with Rust, requires four
distinct profile keys, verifies clip/variant/timeline structure and hashes, and
checks PNG headers. It creates no cache files and launches no Python. It explicitly
reports that pixel decode and terminal capabilities were not checked; executable
availability is only a PATH check. Both commands offer `--json` and `--cache`, keep
bounded diagnostic logs, and report the same code/session/log identity. A separate
`assets` feature permits these commands without enabling VT observation in normal
sessions. Default `run` remains transparent.

Independent review found missing publication locking, directory relocation across
path-based calls and aliased Huawei profiles. Regression coverage and fixes preserve
the old selection on preparation failure and report late-fsync durability uncertainty
accurately. Source mismatch diagnostics now direct reinstall/rebuild from the same
checkout. Source identity is compiled from one packaged input list, not a handwritten
revision. See [the internal contract](reference/builtin-cache-contract.md).

Detached-worktree checks passed 167 Rust tests, 106 Python tests, 21 PTY scenarios,
Clippy, formatting, parser-feature checks and the generated-schema export check.
An sdist-built wheel was installed outside the checkout: the actual Rust command
built all four profiles, Python fully validated them, and Rust checked them with
an empty PATH without modifying cache entries. Warm Rust reuse and an installed
Python generation trap proved drawing was skipped. This local run took 60.986s
cold and 3.037s warm; those are explicit maintenance costs, not startup or memory
guarantees. A final diagnostic-only change passed its failing regression and
focused CLI/Clippy/build checks. Exact source hashes, phases and commands are in
[verification](evidence/builtin-cache-2026-11-25/verification.json).

This is not live theme activation. Remaining integration includes badge/native-text
bindings, safe decorative regions, Session authorization and display commits,
capability/lifecycle handling and real terminal visual/performance acceptance.

## Self-contained Huawei build package — 2026-11-25

Huawei's single canonical renderer, generator, six source resources and MIT notice
now live in `tools/prebuild/paneskin_prebuild_data/huawei`. The theme overview and
tests remain under `themes/huawei`. Artwork/license bytes are unchanged; code ASTs
are unchanged except for the generator's package-relative renderer import. Package
formatting changes source hashes, so regenerated build identities intentionally differ.

Detached-worktree verification passed 89 Python tests and Ruff. The packaging
harness built an sdist, built its wheel outside the repository, compared every
Huawei resource, installed the wheel, and generated real intro/idle/static sources
through the isolated installed module. The installed `paneskin-prebuild` launcher
then built and fully checked that two-variant cache. Generic PNG build/check and
generated-schema verification remain covered. See
[verification](evidence/huawei-package-2026-11-25/verification.json).

This resolves repository-path dependence for explicit author-time generation.
The user-facing one-command build/repair, pre-render warm lookup, Rust health check
and live theme integration remain outstanding. No package was published.

## Built-in candidate adapters — 2026-11-25

Claude 2.1.311 and Codex 0.167.1 recognition now lives in the entry crate's
experimental adapter module. The generic runtime exposes a borrowed, bounded
prediction view with cell widths, epoch, byte count, uncertainty and syntax state;
it contains no application matching rules. Candidate title/logo rectangles carry
that observation status and grant no replacement or graphics permission. Earlier
test-only runtime recognition remains historical research, not a production path.

Six recorded fixtures cover startup, menus, trust, transcript mentions and resize.
Five adapter tests also cover duplicate headers, wide/combining cells, incomplete
controls and unavailable prediction. Review found an unchecked Claude logo padding
cell; a failing mutation regression demonstrated it, and exact validation fixed it.
Detached-worktree verification passed formatting, parser-feature checks, Clippy,
160 Rust tests, default build and 21 private PTY smoke scenarios. No user terminal
was used. Source and fixture hashes are in
[verification](evidence/builtin-adapters-2026-11-25/verification.json).

The adapter API is gated by `graphics-lab`, not a stable external ABI. It is not
yet called by Session, does not select adapters from commands, and does not infer
a decoration region. Recognition cost, target authority, lifecycle and display
integration remain to be verified before live use; default `run` stays transparent.

## Huawei offline rendering and prebuild — 2026-11-25

The first theme now has a self-contained Pillow renderer and explicit PNG source
generator. Two finite resolutions, full/flower-only layouts and light/dark palettes
preserve the audited entrance, seeded decode and idle sheen. Native copy, badge
binding and application recognition are not baked into the hero bitmap.

Detached-worktree checks passed 89 Python tests, Ruff, all four complete generation
and cold/warm/check paths from a package copied outside the repository, and Rust
inspection of all four artifacts. A dark/full two-resolution pack is about 4.96 MB;
measurements are author-time observations, not runtime budgets. The intro timeline
includes its eight-second quiet tail; native-copy reveal still belongs at 2.95s.
Keyframe previews were inspected; sampled petal vertices fit the complete canvas.
See [verification](evidence/huawei-prebuild-2026-11-25/verification.json).

This is not yet a selectable built-in runtime theme. Remaining work includes
binding/author format, native text timing, both application adapters, safe-region
and display-commit integration, repair commands and actual terminal acceptance.
Warm cache validation does not yet skip the separate PNG drawing helper; a proper
user build entry must resolve cache identity before invoking that helper.

## Huawei migration started — 2026-11-25

D67 selects Huawei as the first built-in theme. The source masters, normalized
motion geometry and presentation content are captured under `themes/huawei`,
with exact provenance. A separate read-only audit checked the source generation
chain, fixed animation seed, timing, layout reduction order and locale/palette
content. Five captured source hashes and three full PNG decodes passed; no old
runtime/protocol code was copied or executed. The old repository was not modified.

This is source preparation, not a runnable or visually accepted theme. Next:
implement a self-contained build-time renderer preserving the audited motion,
produce finite layout/resolution tiers with intro and idle caches, and validate
previews against the source. Then integrate generic bindings, both adapters and
actual safe display lifecycle; complete user-facing build/doctor and real-terminal
acceptance. Source licensing remains a publication gate, not permission to publish.
See [the migration baseline](../themes/huawei/README.md).

## Source proof at first recognition — 2026-11-25

The sparse provenance experiment consumes the exact received prefix and rectangle
available at each first-recognition point; future output and resize cannot enter.
The initial four unknown associations are retained as a baseline. Two narrowly
proved pinned-model retention rules (exact two-column clearance on another row,
and a strict cursor-style command) recover the Codex source range [1339,1351).
It was fully written under immediate draining and untouched under artificial
whole-recording holding. Both Claude prefixes still have unknown provenance.

Final detached-worktree checks passed 28 tests and Clippy; both updated reports
reproduced byte for byte. The historical 17-checkpoint replay now maps 12; older
results remain archived. This is offline canonical one-byte prefix replay, not
online registration, terminal truth or evidence for a startup holding budget.
See [the cut evidence](evidence/recognition-source-cut-2026-11-25/README.md).

## Confirmed completion and reuse semantics — 2026-11-25

D65 confirms intro-only animations hold the final frame; D66 confirms original
content retains supported basic styles unless a theme explicitly overrides them.
The public author format is still under review. Existing playback behavior agrees
with D65; a focused test now covers the exact end boundary, later sampling and
hide/resume without restarting or bypassing the presentation hold. All 11 playback
tests and formatting passed in a detached worktree. This tests timeline state, not
terminal visibility, real presentation acknowledgment or implemented style reuse.

## Controlled recognition versus write order — 2026-11-12

A private test module replays both real fixtures through Session's `read_queue`
and `TerminalWriter::write_once`, using actual private socket I/O and independent
received/written counters. Recognition reads mature model cells/width directly.
The production path and public ABI are unchanged.

With controlled immediate draining, first tentative recognition occurs at
received/written counts 5561/4948 for Claude and 2419/2315 for Codex. Earlier
historical brand ranges are already written; their ownership of the visible header
is still unproved. Holding the whole recording keeps them pending but breaks live
resize/feedback causality, so this is not a recommended holding policy. No elapsed
latency, safe source rewrite, live Session or display authorization is established.

The final detached snapshot passed 154 Rust tests, Clippy, formatting and default
build. Its report exactly reproduces the frozen output; independent review passed.
See [schedules, results and limits](evidence/recognition-timing-2026-11-12/README.md).
Next replacement work must join timely candidate registration with current source
provenance before selecting or exposing any bounded hold policy.

## Check the selected build reference — 2026-11-12

The experimental Python prebuild checker now accepts exactly one of `--artifact`
and `--build-key`. A key selects and leases the current referenced object while
holding the catalog lock, then releases the catalog before full hash/PNG CRC/pixel
validation. It checks the manifest's build key and reports the actual artifact.
Missing, unsafe or inconsistent references fail without fallback, repair or writes.

Detached-worktree validation passed 80 Python tests, Ruff check/format, an installed
wheel outside the checkout and Python→Rust roundtrip/repair/collection checks.
Tests cover reference replacement after pinning, symlink refusal, missing locks
without creation, and actual lock release after failures. Independent review passed.
See [commands and source hashes](evidence/prebuild-key-check-2026-11-12/verification.json)
and the [complete private-cache demonstration](../tools/prebuild/README.md).
This closes a developer-tool gap; product `doctor` and theme-ID build commands
remain unimplemented pending the public theme mapping/format review.

## Asynchronous cache metadata — 2026-11-12

AssetWorker now accepts Open and Frame requests through the same bounded,
latest-per-layer lifecycle. Open returns an immutable shared manifest and artifact
identity. File access, validation and leases remain on the worker; metadata holds
no file or lease. Once opened, the worker pins that artifact for subsequent frames.

A real-cache test connects Open → Playback sample → Frame request without treating
resource readiness as presentation. Default run still does not instantiate this
experimental path, and real display commit/ACK integration remains outstanding.

Final detached-worktree verification passed 149 Rust tests, Clippy and formatting.
An initial full-suite failure exposed a pre-existing test assumption: a legal Busy
retry notification can wake the reactor before worker exit. A deterministic baseline
reproduction and predicate-based waiting corrected the test without changing the
production lifecycle. See [verification and limits](evidence/worker-metadata-2026-11-12/README.md).

## Narrow Unicode provenance retention — 2026-11-12

A source-level check of pinned vt100 proves a limited retention condition: a single
Print on another row, with strict right-edge clearance and unchanged row/screen,
cannot touch the tracked title row. Applying only that condition gives **3 mapped /
14 unknown**; the prior 0/17 baseline remains archived. Scrolling, right-edge wraps,
same-row Unicode and unknown operations still invalidate tags.

Twenty-five tests, Clippy and exact report replay passed in a detached worktree.
Independent adversarial tests covered invalid UTF-8 and 140 Unicode/row/column
combinations. The tool still receives the target rectangle in hindsight and feeds
canonical one-byte parser steps; this does not prove runtime 16-byte equivalence,
live source registration, uncommitted bytes or display authorization. See
[the proof, baseline and limits](evidence/candidate-provenance-2026-11-12/README.md).

## Sparse candidate provenance: negative evidence — 2026-11-12

The next experiment used each known title rectangle to track only its 11/12 model
cells back to direct ASCII bytes. Its accepted result is **0 mapped / 17 unknown**.
An initial three matches were invalidated by a real review counterexample: partial
scroll regions do not reliably trigger vt100's on_scroll callback, so equal text
could retain the wrong earlier source. The corrected conservative classifier
clears uncertain provenance instead of moving tags or accepting old offsets.

Twenty-three tests and Clippy passed in a detached worktree. Independent review
reproduced two partial-scroll failures and their fixes, and verified the REP
parameter-overflow preflight correction. These experiments neither change the
runtime nor prove live source registration, writer timing or terminal truth.
The rectangle itself is a hindsight input. See [negative results and regressions](evidence/candidate-provenance-2026-11-12/README.md).

The locality follow-up above identifies a narrow cause of conservative tag loss.
The earliest live recognition opportunity remains under investigation. A late
snapshot does not measure source commitment; integration remains gated by evidence.

## Direct-print source evidence — 2026-11-12

A separate bounded vte experiment identifies 29 direct ASCII brand occurrences
across six sanitized fixtures, with exact byte ranges and original event identities.
OSC/DCS/APC payloads and REP-generated text do not gain direct source attribution;
overlong runs and invalid UTF-8 remain unavailable. Original/one-byte/seven-byte
caller fragmentation agrees. Eight tests and Clippy passed in a detached worktree;
independent replay exactly reproduced the report and checked all 29 byte ranges.

These are print-source facts, not header ownership or writer-commit measurements.
Positive candidate-to-source binding still requires sparse cell provenance and
controlled writer timing. See [source evidence](evidence/source-provenance-2026-11-12/README.md)
and [the engineering sequence](reference/replacement-evidence-plan.md).

## Fixture-only adapter candidates — 2026-11-12

A standalone recognition experiment covers all 55 archived full-text checkpoints
and two actual Codex menu prefixes. Eight tests and independent replay passed;
57 result records reproduce exactly. Claude has two tentative matches and Codex
15; menu/trust/transcript cases and explicit resize intermediates are rejected.
This is a measured-profile experiment, not a production adapter: it grants no
source suppression, trusted geometry, process liveness or display permission.
See [results and limits](evidence/adapter-candidates-2026-11-12/README.md).

D64 now confirms public target names and overflow behavior. Next engineering work
measures source-byte provenance and the interval between target arrival, context
confirmation and writer commitment before introducing bounded inline rewriting.
See [the next evidence gate](reference/replacement-evidence-plan.md).

## Experimental bounded observation — 2026-11-12

Both owner-run Ghostty captures now have reviewed, sanitized fixtures: Claude
10,271 bytes and Codex 43,359 bytes, normal exits and all bytes forwarded, with
real terminal feedback. Six fixtures cover startup, trust dialogs, menus, resize,
exit and transcript brand mentions. These are output evidence, not pixel oracles.
See [capture results](evidence/cli-observation-fixtures/REPORT.md).

The `graphics-lab` profile now maintains separate received and committed terminal
predictions using optional vt100 0.18.1. Default builds remain transparent PTY
forwarding. Geometry, feed size, repeat work and elapsed processing are limited;
model loss is sticky and never prevents original bytes from being forwarded.
Initial cells, resize, Unicode and missing parser semantics remain uncertain.
No prediction grants a region lease or enables replacement/graphics. Read-only
views are currently test-only; no public adapter or theme format was introduced.

Resource preflight uses the same pinned vte parser as the grid, after independent
review reproduced a malformed-UTF-8 bypass in a different-parser approach.
Processing checks a soft two-millisecond per-model budget between bounded steps;
it is not a hard latency guarantee. See [measurement and verification](evidence/terminal-observation-2026-11-12/README.md).

## Owner-run interface capture helper

The owner reports that Claude reaches its main interface after manual trust
confirmation in real Ghostty. A dedicated output-only collector now creates a
private empty workspace, forwards real terminal replies without synthesizing or
recording them, and records bounded output/resize events outside the repository.
It requires an explicitly owned terminal and refuses tmux/screen. Limits are
60 seconds, 256 KiB output and 4096 events; each JSON artifact is limited to 1 MiB.
Raw output still needs review and equal-width sanitization before fixture admission.

Independent detached-worktree checks passed eight fake-child/private-PTY tests,
covering real reply forwarding, resize, limits and exceptional cleanup/restoration.
Ruff check/format and help inspection passed. CI now includes these tests. No real
Claude capture or Ghostty rendering was performed by these automated checks;
the owner-run command is the next evidence step. See [instructions](../tests/README.md#owner-run-cli-interface-capture).

## PTY teardown correction — 2026-11-11

A real Darwin regression combined blocked application output, monitor death and
outer-terminal disconnect. Cleanup waited while still holding the inner PTY
master, preventing monitor exit. The child guard now owns and closes that master
before waiting, including early setup failures. Normal forwarding is unchanged.
The same regression failed against the isolated baseline and passed with the fix.
Independent isolated checks passed 131 Rust tests and 21 PTY scenarios in each
build profile, plus fmt/Clippy. Exceptional poll-source unregister failure can
retain a master duplicate and remains an explicit limitation; this is not a
universal bounded-exit claim. See [red/green evidence](evidence/pty-teardown-2026-11-11/README.md).

## Observation-library evidence gate — 2026-11-11

A locked standalone comparison evaluated avt 0.20.0 against vt100 0.18.1.
avt exposes intermediate dirty events and more terminal modes, but ordinary
combining text shifts inferred columns, and one 16 KiB newline feed at 500 columns
produced a 63 MB requested-heap peak despite zero retained history. Smaller feed
calls bound that burst but do not fix semantic differences. The primary agent's
independent replay exactly reproduced stdout. No runtime dependency was added and
no grid library was selected. See [report and reproducer](evidence/observation-library-comparison-2026-11-11/README.md).

Owner-authorized collection now supplies Codex startup/menu/resize/normal-exit
fixtures and one short synthetic conversation, plus a Claude trust-dialog negative
fixture. Raw output stayed private; reviewed equal-width substitutions preserve
control bytes and original event boundaries. No existing user conversations were
captured. An independent replay reproduces the stored first-three-case reports;
all four cases are invariant under the tested 1-byte/7-byte fragmentation.
Claude's immediate resize yields 343 different inferred cells between libraries,
even though later redraw restores agreement. The Codex conversation retains brand
words after its header leaves the inferred viewport, ruling out plain global
brand matching. Fixed-origin CPR feedback also disagrees with the models' cursor
in that case, and a later incremental redraw leaves an unintended-looking word
in both predictions. These private-PTY captures are not Ghostty screen truth;
faithful terminal feedback remains a positive-admission gate.
Claude's main interface remains uncollected, and no library/adapter is admitted.
See [fixtures, replay and limitations](evidence/cli-observation-fixtures/REPORT.md)
and the [collection boundary](tasks/cli-observation-fixtures.md).

## tmux lifecycle capability evidence — 2026-11-11

The owner-run `allow-passthrough on` probe passed direct graphics/cursor checks,
but timed out at the first tmux upload; subsequent cleanup barriers succeeded.
Two independent sets of 24 private-PTY experiments with the actual tmux binary isolated a
screen-entry/redraw forwarding loss under `on`, including already-attached cases.
The first request never reached the outer PTY. Steady-state reachability does not
establish reliable redraw delivery. `all` forwarded all first requests in this
small controlled matrix; broader acceptance remains outstanding.

Under existing D62, `on` is not admitted for animation on this measured setup;
no verified static fallback exists here, so hide decoration and explain after exit.
No user configuration or probe behavior was changed. Ordinary run remains graphics-
disabled. See [raw reports and controlled reproduction](evidence/ghostty-on-2026-11-11/README.md).

## Bounded terminal transactions — 2026-11-11

The relay now uses one terminal-write dispatcher. Its experimental graphics path
owns one encoded transaction without copying it, advances only successful prefixes,
and never interleaves application output into a started envelope. Unstarted work
can be cancelled; started revocation finishes framing and reports a stale result.
A hard write failure poisons the path rather than claiming the application can
safely resume midway through a graphics escape. Application committed observation
excludes injected graphics bytes.

`Image::cancel_unsent` rolls back only an operation proven never sent, preserving
existing slots and prior failure state. Cancelled/rejected work returns its ticket;
complete transmission is not a protocol acknowledgment or screen presentation.

Admission remains test-only; ordinary run cannot queue graphics and always denies
starting it. This validates the shared writer mechanism, not live fixture/session
lifecycle integration. ACK ownership, exit/drain coordination, safe-region leases,
continuous-output fairness and real-terminal latency remain required before that
admission can be enabled. The 256 KiB fixture transaction and 16 KiB write bounds
are admission/work limits, not measured latency guarantees. Independent review and
isolated checks passed 131 Rust tests and 20 PTY scenarios in each build profile,
plus fmt/Clippy. See [transaction evidence](evidence/terminal-transactions-2026-11-11/README.md).
An existing test-only flock release race was reproduced and corrected separately;
[red/green evidence](evidence/worker-lock-fixture-2026-11-11/README.md) preserves the cause.

## Session output observation — 2026-11-11

The real relay now distinguishes original output receipt from successful terminal
write prefixes. graphics-lab builds keep separate bounded syntax observers; default
builds have no parser dependency or extra byte copies. Backpressure cannot advance
the committed observer ahead of actual writes. Failed/blocked/interrupted I/O does
not advance either observer.

Observed synchronized-update mode is Unknown/Enabled/Disabled, never write
permission. Incomplete or ambiguous semantics preserve conservative uncertainty;
no timeout clears it. Screen trust, adapter recognition and live decoration remain
unimplemented. Independent review and isolated checks passed 120 Rust tests and
20 PTY scenarios with observation enabled, plus fmt/Clippy and the parser feature
gate. See [evidence and limits](evidence/output-observation-2026-11-11/README.md).

## Session event-source ownership — 2026-11-11

Session now registers four privately owned descriptor duplicates, updates interest
on those same descriptors, and explicitly unregisters them before closing. The
Poller may remain alive through another Arc without extending borrowed descriptor
registrations. Input/output still use the original descriptors and byte queues.

Partial registration errors unwind all private sources. An uncertain unregister
failure retains the affected descriptor number instead of closing and recycling
it while a registration may remain; normal exit reports a transport diagnostic
without changing the application's exit status. This exceptional retention is
bounded by four descriptors in the process's one-shot Session. The normal cost is
four close-on-exec descriptor duplicates, no new thread or dependency.

This is a prerequisite for asynchronous worker integration, not that integration
itself. No screen observer, adapter, theme output or new CLI is activated.
Independent review and isolated verification passed 115 Rust tests, 20 private-PTY
scenarios, fmt, Clippy and the default build. See [ownership evidence](evidence/session-registration-2026-11-11/README.md).

## Real-terminal protocol checkpoint — 2026-11-11

The owner reran the corrected probe in a fresh Ghostty window. Direct and private
tmux (`allow-passthrough all`) reports both passed ten commands and two cleanup
commands with no errors. Direct also passed four cursor-state checks; the tmux
fixture did not perform those checks. Positive action replies and error-free
cursor barriers remain distinct evidence. Screen appearance, pacing, resource
use and application coexistence are not established. Raw reports, fixtures,
runner and limitations are [archived here](evidence/ghostty-protocol-2026-11-11/README.md).

## Terminal probe recovery — 2026-11-11

The manual Ghostty probe exposed a Python harness bug: regex captures referenced
an already-consumed mutable reply buffer. Cursor values are now copied before
consumption. Cleanup failures cannot skip local terminal restoration or report
saving, and restoration attempts both descriptor flags even after an earlier error.
Regression coverage includes fragmented replies, consecutive cursor reports,
cleanup interruption, restoration failures and three private-PTY subprocess cases.
These synthetic checks do not establish real Ghostty/tmux graphics support; the
manual rerun is recorded above. See [regression evidence](evidence/terminal-probe-fix-2026-11-11/README.md).

## Bounded output syntax research — 2026-11-11

The experimental `StreamBoundary` tracks vtparse 0.7.0 syntax state across split
UTF-8, CSI/OSC/APC/DCS and cancellation without emitting output or resetting an
unfinished sequence. It uses the fixed-buffer no_std profile; a dependency-feature
CI gate rejects std/alloc reintroduction through Cargo feature unification.
This parser state is not safe-region authority or proof of terminal codec agreement.
It is not connected to ordinary Session output or used to authorize graphics.

Synthetic source/memory research also exposed vt100's unsupported modes, cell
truncation, primary/alternate allocations, resize limitations and C1 differences.
No vt100 dependency or trusted screen model was added. Real Ghostty/tmux results
and application fixtures are still needed before enabling the integration.
Independent review and frozen-worktree checks passed 112 Rust tests, 3 feature
gate tests, actual dependency-feature admission, fmt/Clippy/Ruff, default build
and all-features dependency advisory/source checks. The two preserved research
profiles were also reproduced. No real-terminal result follows from these checks.
See [framing research, reproducer and limits](evidence/vt-framing-2026-11-11/README.md).

## Explicit cache maintenance and scene validation — 2026-11-11

The explicit prebuild path now prepares a fully checked replacement before repairing
regular corrupt references or damaged artifacts. A same-identity replacement needs
an exclusive artifact lease; active readers prevent replacement. Unknown entries,
unsafe leases and symlinks are rejected. Publication uses bounded quarantine,
rollback before ref commit where possible, and distinct uncertain-durability or
post-publication cleanup errors. Ordinary `run` and read-only `check` never repair.

The experimental Rust `cache_collect` example removes only recognized, unreferenced,
unleased objects from an explicit cache path. All refs are parsed before deletion;
a catalog-exclusive metadata scan may make new readers return Busy. Existing
leased readers continue. Listings and each deletion batch are bounded. Unknown
entries are retained; partial unlink/fsync failures are reported. This is orphan
collection, not LRU eviction or enforcement of a 1 GiB storage guarantee. Staging,
quarantine and build locks are not collected.

The experimental Presentation module validates integer contain geometry, epoch
agreement, protected regions, stable z ordering and the candidate source-pixel
budget (8 layers, at most 2 animated, 32 MiB ledger). It never crops or stretches
source content. These are geometry inputs, not actual terminal authorization:
Session must still validate live observation/leases and account for transitional
resources before output. No public theme format or visual quality policy is added.

Independent review and isolated verification passed 107 Rust tests, 65 Python
prebuild tests, 20 PTY scenarios, 5 probe tests, formatting/Clippy/Ruff, shared
fixtures/schema, cross-language repair/collection and installed-wheel checks.
See [maintenance evidence and limitations](evidence/cache-maintenance-2026-11-11/README.md).

## Pinned build-reference access — 2026-11-11

The experimental Assets store can now resolve a build key to a content-addressed
artifact. It reads a strict, bounded reference and acquires that artifact's lease
under one nonblocking catalog lock, then releases the catalog before manifest
hashing/parsing. The verified manifest must declare the requested build key.
Readers never create or repair cache files; invalid references fail explicitly.

The background worker accepts either an artifact identity or a build key through
one source selection API. The first successful open pins its artifact; subsequent
reference updates do not switch an existing worker's source. Failed opening does
not pin a selection and a later explicitly submitted request can retry. The
`asset_inspect` developer example accepts `--build-key` or `--artifact` and reports
the actual pinned identity. This does not yet expose a theme selector or integrate
asset metadata/loading into ordinary Session startup.

Independent review found no blockers. Isolated verification passed 96 Rust tests,
27 Python prebuild tests, 20 PTY scenarios, 5 probe tests, formatting/Clippy/Ruff,
fixture/schema checks and the expanded Python-to-Rust roundtrip.
See [reference-resolution evidence](evidence/build-reference-2026-11-11/README.md).
GC/repair, public theme bindings, adapters, CLI build/doctor and live graphics
integration remain outstanding. No new dependencies or cache schema changes.

## Generated asset prebuild — 2026-11-11

The experimental asset index now validates schema/version, frame ranges/hashes,
shared variant timelines, dimensions and resource limits. Rust generates the
schema shipped as Python package data; shared acceptance fixtures and schema-drift
checks keep the two languages aligned. Preflight counting and bounded Serde
collections prevent oversized arrays from first becoming large retained vectors.

Store opening derives pack length from the verified index, and frame reads reject
unindexed descriptors. Explicit Rust inspection checks whole-pack/frame hashes
and PNG headers; the separate Python check fully decodes PNGs. Python builds only
when explicitly invoked, with source identity, offline RGBA8 PNG normalization,
deduplication, staging, locks and atomic ref publication. Valid repeated builds
reuse existing artifacts. Corrupt existing objects are refused without replacing
lease inodes; a post-commit durability failure is reported as uncertain rather
than falsely claiming the previous ref survived.

This is a developer pipeline, not the public theme author format or the final
`paneskin build`/`doctor` commands. Application adapters, theme bindings/layouts,
GC/repair, runtime ref selection and Session integration remain outstanding.
Ordinary `run` still performs no Python or asset construction. See
[prebuild evidence and limits](evidence/prebuild-2026-11-11/README.md).

Local isolated verification passed 90 Rust tests, 27 Python prebuild tests,
20 PTY scenarios, 5 probe tests, schema/fixture checks, formatting, Clippy, Ruff,
cross-language roundtrip, installed-wheel checks and dependency audits.
Real-terminal acceptance and remote Linux CI remain unverified.

## Safe cache access and worker — 2026-11-11

Experimental asset access now resolves paths without symlink traversal, rejects
nonregular leaves, takes nonblocking catalog/shared artifact locks, and validates
bounded raw manifest identity. Catalog is released immediately after acquiring
the lease; the artifact handle owns the lease through pack use. Readers never
create or repair cache files.

The worker lazily performs these operations on one background thread. Its caller
uses nonblocking submission/polling/invalidation, eight latest-per-layer slots,
monotonic generation/sequence tags and one active read. Stale results are dropped;
PNG permits remain charged while the consumer holds a frame, up to 16 MiB per
worker. Dropping the worker cancels without joining a possibly blocked filesystem
operation; the in-flight lease/reservation survives until that operation returns.

This implements worker-side cache access, not publication/GC, reference resolution,
public manifest schema validation or live Session integration. The full Session
must coordinate PNG and encoded-buffer budgets before using this in its reactor.
A supplied shared Poller receives completion/exit notifications and contention
retry hints; ordinary `run` does not instantiate this experimental worker.
Independent review and frozen-worktree verification passed 78 Rust tests, 20 PTY
scenarios, 5 probe tests, fixture reproduction, fmt, Clippy, build and dependency
checks. Removing Busy re-notification made its regression test fail as expected;
restoring it passed the full suite. See
[verification and boundaries](evidence/asset-worker-2026-11-11/README.md).

## Bounded asset reads — 2026-11-11

The experimental `graphics-lab` feature now includes an internal pack reader.
It accepts an already opened regular file, checks its declared length, and reads
one admitted range into owned bytes using positional I/O. SHA-256 is checked on
every read before returning the bytes. A bad blob does not poison unrelated blobs.
PNG IHDR parsing uses the mature `png` crate with CRC enabled and a 64 KiB parser
limit; pixel decoding is never called. The 4 MiB PNG and 16 MiB source-RGBA caps
are per-frame admission limits, not a measured whole-session memory guarantee.

Python-generated shared fixtures establish byte offsets and hashes across the two
languages, then Rust feeds the verified bytes into the experimental KGP encoder.
Their JSON index is private test data, not an approved public theme/cache schema.
New dependencies are optional; ordinary `run` remains unchanged. Independent review
and frozen-worktree checks passed: 54 Rust tests, 20 PTY scenarios, 5 probe tests,
fixture reproduction, fmt, Clippy, build and dependency advisory/source checks.

This is a synchronous worker-side primitive, not yet a complete Assets service.
At that checkpoint, safe path opening, catalog/lease ownership, worker scheduling
and semantic validation were outstanding. The update above implements store/worker
ownership; public schema validation, atomic publication, GC and Session integration
remain outstanding. Same-length file mutations are detected
by each frame hash; returned bytes are never reopened or replaced. Full PNG stream
validation belongs to the explicit prebuild/doctor boundary and is not claimed by
header parsing. No terminal capability or performance conclusion follows from
these tests. See [asset-reader evidence](evidence/asset-reader-2026-11-11/README.md).

## Graphics laboratory — 2026-11-11

The optional `graphics-lab` feature adds deterministic logical playback and a
bounded KGP encoder/physical two-slot state machine. Ordinary `run` does not enable
or call these modules. No live application graphics support is claimed.

- Timeline tests cover independent bindings, longest-intro composition, missed
  samples, pause/resume without restarting, and session-latched performance pause.
  Session must acknowledge only its current valid commit through `presented`;
  a delayed obsolete completion must never release a newer resume hold.
- Physical updates append frame 2 once, then replace the inactive frame. Uncertain
  completion poisons the resource and permits only owned-resource cleanup.
  Header checks are not full PNG validation; cache validation remains outstanding.
- The offline `graphics_fixture` example produces bounded direct/tmux manifests
  from three tiny synthetic PNGs. The guarded Python probe runs only inside an
  explicitly owned terminal. Fixed fixture IDs must not be used on shared screens.
- Independent cross-review found no blocking issues in either Rust module.
  Frozen-worktree validation passed 49 Rust tests, 20 PTY scenarios, 5 probe
  tests, fmt, Clippy, build and dependency advisory/source checks.
  These checks establish protocol construction and logical behavior, not rendered
  pixels, terminal memory use, latency, effective FPS or compatibility.
- A dedicated Ghostty launch produced no result file. Computer-use inspection was
  denied for that app by tool safety restrictions; no alternate UI route was used.
  Only the newly launched test process was stopped. Live direct/tmux checks remain
  unverified, and Session graphics integration stays gated.

See [capability research](reference/graphics-capability-checkpoint.md) and
[verification evidence](evidence/graphics-lab-2026-11-11/README.md).

## Foundation update — 2026-11-11

Changes from8cdefdb:

- Per-session private monitor keeps the actual application's foreground group
  non-orphaned. Kernel line discipline handles Ctrl-Z/custom VSUSP; raw or quoted
  control bytes and application handlers remain intact. No shell command wrapper
  or daemon. Monitor owns application reaping and signal dispatch.
- One continuation request per actual wrapper resume, without suppressing deliberate
  SIGCONT to a running application. Control-stream partial-send failure closes the
  channel before any later packet can corrupt framing.
- Known application exit/signal status survives post-exit drain/transport/restoration
  failures, which become typed warnings. Closed stderr cannot panic the CLI.
- Structured private JSONL diagnostics use nonblocking128-record/4KiB-record queues;
  filesystem opening/retention runs on a worker. Each session has two512KiB segments,
  at most32 managed session slots; active logs are not evicted. Finish waits at most
  one second for logger acknowledgment. These bound payloads, not filesystem metadata.
- `logs --last` and `logs --last --json` inspect bounded records from the latest
  session. Invalid/oversized records are rejected; terminal control characters are
  escaped in human output. No application text, input, argv or complete environment
  enters the logger. Broken logging reports after the session and preserves app status.

### Evidence and final-check status

Regression red evidence against8cdefdb: canonical Ctrl-Z did not suspend; slow
outer terminal changed child exit23 to1. Independent review additionally reproduced
single-resume doubleSIGCONT (4/20 probes,4/12regression subcases); the final fix removes
one duplicate send site. Partialcontrolsend regression was run red with failclosed
protection removed, then green with protection enabled.

Final independent-worktree validation passed: fmt, Clippy, Nextest31tests (0skipped),
doc tests, build and20privatePTYscenarios. Cargo-deny advisories/sources passed.
Human logs/help output and JSON schema/session identity were checked. Raw current and
baseline regression results are in [the evidence bundle](evidence/foundation-lifecycle-2026-11-11/README.md).
These establish the local functional checkpoint; real-terminal/performance gates below
remain unexecuted. Real Codex CLI0.167.1 and Claude Code2.1.311 --version
passed through private test PTYs with isolated HOME; this does not certify their
full interactive layouts or graphics behavior.

### Remaining acceptance boundaries

- Real Ghostty/tmux visual behavior, latency/memory, long-lived multi-session use,
  and Linux CI execution remain unverified. Measure the new monitor/logger costs;
  old Python memory figures do not cover them.
- No application adapters, VT observation, themes, prebuild or integrated graphics playback yet.
  doctor/build remain absent; do not infer support from architecture documentation.
- SIGKILL/OOM of the outer proxy cannot promise terminal restoration. Monitor-death
  tests cover specific fixture behavior, not arbitrary uncooperative process trees.
- Bounded logs can lose records on queue pressure, rotation or forced termination.
  Runtime outcome warnings retain stable categories; richer stage/cause metadata can
  be added as corresponding subsystems appear, without recording application data.
- License/source metadata and advisory checks are not publication authorization.
  option-ext's MPL-2.0 distribution requirements and final project license remain
  release gates; no permanent broad copyleft allowance was added.

---

## Historical checkpoint: transparent PTY foundation

2026-11-11. Baseline commit: `0a3dc0d`. This is a development checkpoint, not a
completed foundation milestone, product release or graphics-performance result.

## Implemented

- Two-crate Cargo workspace, Edition 2024, pinned Rust 1.98.0, committed lockfile.
- clap CLI: run/help/version, raw OsString arguments, stderr-only diagnostics and
  preserved child exit/signal result on normal completion.
- Unix PTY runner: controlling child terminal, isolated nonblocking host-terminal
  descriptor, bounded 256 KiB queues per direction, 16 KiB operations, readiness
  polling, partial writes, resize, external signals and terminal-mode restoration.
- One-shot process-owned runtime signal handling; no embedding/multiple-session
  promise. The CLI exits after run returns; custom competing signal handlers are
  rejected. No daemon, terminal emulator, image decoder or runtime Python added.
- Private outer-PTY smoke harness; no access to the user's active terminal.
- macOS/Linux CI workflow configured; remote CI has not run in this session.

## Review findings handled

- macOS kqueue rejects the /dev/tty alias: independently open the actual terminal
  device rather than modifying inherited stdin/stdout descriptor flags.
- Track waitpid reaping immediately; drain failures must not kill a reused child PID.
- Register signal handling before spawn; prevent empty handlers from swallowing
  default termination after the one-shot session, retaining inherited ignore behavior.
- Output-drain timeout reports failure rather than silently claiming all output sent.
- Terminal identity checks account for Linux /dev/tty alias device identity.

## Validation

Local environment: macOS/aarch64, Rust 1.98.0. Final frozen source was applied to an
independent worktree from baseline0a3dc0d; the following checks passed there:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`: 16 tests passed, none failed/ignored.
- `cargo build --workspace --locked`
- `python3 tests/pty_smoke.py`: 9 scenarios passed, none skipped.
- CLI help and run-help output inspected.

Only this documentation evidence was updated after the frozen source check.
The harness checks canonical and raw/binary I/O, 1 MiB output plus tail, actual child
signal status, external TERM with handled child exit, Ctrl-C, initial/changed size,
spawn failure recovery, explicit wrapper stop/resume and termios restoration.

Existing evidence: nine PTY scenarios passed, then the test author repeated them
10 times without failures. This does not replace the final frozen-snapshot check.

Dependency metadata was inspected for the resolved graph: third-party declarations
are MIT/Apache-compatible alternatives, with Unicode-3.0 for unicode-ident. Project
license remains undecided and both crates are publish=false. This is not a completed
advisory audit; cargo-deny and nextest were not installed at this checkpoint. Standard
Cargo tests were used. Exact versions are in Cargo.lock; library API checks used
[clap documentation](https://docs.rs/clap/latest/clap/),
[signal-hook documentation](https://docs.rs/signal-hook/latest/signal_hook/) and
[Cargo workspace documentation](https://doc.rust-lang.org/cargo/reference/workspaces.html).

## Remaining foundation gates

1. Keyboard Ctrl-Z: a direct child's session-leading process group can be orphaned,
   so line-discipline SIGTSTP does not reliably stop it. Explicit wrapper SIGTSTP
   passing is not proof of keyboard job control. Reproduce against a normal shell
   baseline and select a minimal lifecycle design before accepting transparent use.
2. Structured bounded persistent logs and post-restoration failure summaries are
   not implemented. Current errors use stderr codes; no application text is logged.
3. Slow/closed outer terminal, descendant-held PTY, repeated interrupts and exceptional
   cleanup need expanded tests. A fixed two-second post-exit drain can report failure;
   richer exit+diagnostic outcomes are needed to preserve child status on cleanup errors.
4. Linux tests are configured but not locally executed; real Ghostty/tmux, application
   fixtures, visual quality, latency and memory acceptance remain unexecuted.
5. No adapters, theme parser, builder, graphics playback or doctor/build/logs commands
   yet. Do not infer these features from the accepted design or CLI description.

Next work remains in foundation: job control and exit/diagnostic semantics, bounded
logging, then terminal-protocol tests. If evidence requires changing the architecture
or product scope, escalate with a concrete comparison; routine fixes remain agent-owned.
