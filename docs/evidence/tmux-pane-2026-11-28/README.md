# Huawei image placement and reply routing in tmux

Two disposable tmux servers and a new Ghostty process were used for the placement
and input tests. Both servers used the binary matching the running user server,
`3.8-fork+6757fa17f111`, with truecolor and `allow-passthrough all`.
No application or terminal settings in the user's server were changed.

## Placement

The private right-hand pane uploaded the existing Huawei dark-full static PNG
via tmux passthrough. The virtual placement requested 52 columns and 21 rows.
The isolated test chose image ID 66051 and suppressed replies. Each row printed
Kitty Unicode placeholders in the pane's own grid with RGB (1, 2, 3) encoding
the test ID. The file below is cropped from the Ghostty window capture.

![Huawei image inside the right-hand pane](huawei-in-pane.png)

For a 3840 × 2160 full-window capture, the red-minus-green threshold (>160)
count was zero before placement, 217092 after placement, zero in a different
window of the same tmux session, and 217092 on return. The bounding rectangle
was (2037,161) to (2803,730) exclusive in both visible samples. This measures
one static image in a private terminal. There was no running agent underneath.

## Reply ownership

In a separate experiment both split panes read their own raw PTY input. The
inactive requester sent a passthrough KGP query tagged with ID 720031 while
the other pane was active. Only the other pane received the tagged reply.
Checking which pane is active once during startup cannot prevent this routing.
The same protocol's query and cursor checks had passed in a single-pane
private server, which does not exercise this case.

Suppressing replies avoids this input path but does not allocate a confirmed
private image ID. The fixed ID used above was confined to a disposable Ghostty
process. Collision-free ownership and clean reconnect to a new client have not
been established for a shared terminal. Normal tmux launches therefore retain
the transparent fallback.

## Reattaching the same pane to a fresh client

A follow-up used two successive private outer PTYs on the same tmux server
build, session and pane. Both PTYs reported 140 × 55 cells with 14 × 32 pixels
per cell and xterm-ghostty capabilities. The pane initially uploaded the same
static artwork with silent virtual placement. The test detached the first client
and captured the bytes sent to the second. A final explicit upload reused the
test's private image ID. These are transport observations, not screenshots.

| Event | PNG upload | Placeholder cells |
| --- | --- | --- |
| Initial display | observed | observed |
| Fresh client attached, no application redraw | absent | observed |
| Explicit resource upload after attachment | observed | absent |

The layout and grid remained available to tmux. A new terminal that never
received the upload cannot reconstruct the referenced PNG from this redraw.
A backend therefore needs a client resource lifetime independent of the pane
geometry lifetime, even when both clients report identical dimensions.

As a control, Chafa preconverted the same Huawei PNG to a 52 × 21 truecolor
half-block image. The pane printed those cells once. Both the initial stream
and the fresh client redraw contained block glyphs and RGB controls; neither
contained a Kitty graphics command. This tests tmux's ability to replay cell
content. It does not establish fidelity equivalent to the PNG, permission to
draw over an agent, or acceptance of a character-art fallback.

## Detecting a new client with unchanged geometry

Two simulated application panes watched the set of attached client PIDs and
creation times. Each pane cached its own PNG, used a distinct test-only ID and
sent a quiet upload when a new client appeared. The two outer PTYs reported the
same dimensions throughout. An explicit reattachment test kept the original
pane processes running. With server build 6757fa17f111 the first client,
second client and replacement client each received both image uploads. On
attachment of the second client the original client received both uploads
again. The tmux passthrough write was broadcast to both clients.

Run the private PTY check with `python3 tests/tmux_client_replay.py`. The
`--tmux` argument can select the exact server executable. This check observes
the outer byte streams; it does not decode pixels, run a wrapped agent or
provide safe image IDs for a shared terminal. A separate trial with the full
prebuilt Huawei PNG produced the same delivery pattern. The polling interval
is a test convenience. A production observer belongs outside the session
reactor and must account for the cost and effect of replay on existing clients.

## Visible motion on the existing client during admission

A private Ghostty window on server build 6757fa17f111 displayed two panes.
Each pane used a distinct private image ID, a one-cell Unicode placement and
quiet raw RGB uploads driven by a monotonic two-phase clock (500 ms per phase).
A second PTY client attached with the same 118 × 58 grid. ScreenCaptureKit
sampled the original Ghostty window before and after admission. The left
placement continued alternating red/blue and the right green/yellow after
admission. Both halves contained their expected colors in all 31 samples (12 before
admission, 19 after). One sample also had a matching color in the opposite
half. Whole-window color counts cannot attribute those pixels to a placement.
This checks host-driven replacement of tiny images. It does not measure
full-size Huawei frame pacing, image-ID collisions with unrelated software,
or the new client's visible pixels.

The private replay regression now also exercises the high byte of image IDs.
The two images share foreground RGB 1,2,3 and have high bytes 1 and 254.
On build 6757fa17f111 the initial, second and reattached client byte streams
each contained both Rust-generated placeholder sequences, including their
distinct third combining marks. This verifies tmux preserved the extra byte
on this route. Ownership among unrelated applications and rendered colors for
this particular pair of IDs remain separate checks.

## Deliberate shared-ID collision

Repeated the two-pane visible-motion trial with both clients' panes using
image ID 66051 and identical placeholder foreground RGB. The left pane still
uploaded red/blue, the right green/yellow. All 30 sampled frames contained a
test color on the wrong side. In 29 frames both halves had exactly the same
nonzero four-color counts. This reproduces an actual cross-pane replacement
when independent uploaders choose the same ID; it is not a measurement of
the frequency of accidental collisions.

In tmux 6757fa17f111, input.c's DCS handler strips the tmux prefix and calls
screen_write_rawstring on the remaining bytes. It does not translate the KGP
ID. Ghostty 422e5221a's graphics_storage.zig nextImageId skips occupied IDs
when the terminal allocates one, while addImage replaces an existing explicit
ID. A pane number or a local allocator can coordinate cooperating uploaders
but cannot reserve an ID in that shared terminal store for unrelated clients.

## What the pane PTY reports on split and resize

A private server on 6757fa17f111 had one PTY client reporting 120 columns,
50 rows, 1440 × 1000 pixels. With one status row, TIOCGWINSZ inside the pane
returned 120 × 49 cells and 1440 × 980 pixels. A horizontal split returned
60 × 49 and 59 × 49 cells; a vertical split of the right pane yielded two
59 × 24 panes. After moving the divider seven columns, each inner PTY still
reported its own cell dimensions times 12 × 20 pixels.

A control used the same outer cell dimensions but zero outer pixel dimensions,
with no replies to terminal queries. The inner PTYs still reported positive
pixel dimensions, in every case equal to their own cells times 16 × 32.
The fork's window.c substitutes DEFAULT_XPIXEL and DEFAULT_YPIXEL when
unavailable. Thus use pane rows/columns directly for layout. A divisible,
nonzero pane pixel extent alone does not establish measured client cell size.
A real 16 × 32 cell is possible too; do not blacklist that value.

With the same split/resize sequence, list-clients formats client_cell_width
and client_cell_height stayed 12 × 20 for the client reporting pixels and
0 × 0 for the client reporting none. The fork's format.c reads each started
client's tty.xpixel/ypixel directly. tests/tmux_client_replay.py also checks
that two simultaneously attached clients with equal grids but distinct pixel
densities report 14 × 32 and 10 × 20 separately, and a replacement client
with unknown dimensions reports 0 × 0. These are client-reported metrics.
The per-pane PTY grid remains the layout input. A single observed client's
density cannot be assumed for every recipient of a broadcast upload.

A ScreenCaptureKit repeat of the two-pane motion trial used Rust-generated
placeholder rows from graphics_fixture for IDs 0x01010203 and 0xfe010203.
The private Ghostty client displayed both panes' expected color families in
all 25 complete window samples across a second equal-grid client's arrival.
Both color phases appeared on both sides. Counts cover whole window halves,
including chrome, so they are not pixel-exact assertions about a cell.
Combined with the deliberate shared-ID collision control this supports using
the high byte on this build, but does not allocate IDs for production.

## Client observation cost

Ten tiled panes on a private server with one attached PTY client each issued
ten read-only route queries. On build 6757fa17f111, a 250 ms interval used
0.640 seconds of child CPU in 2.73 seconds of wall time. A 750 ms interval
used 0.642 seconds in 7.70 seconds of wall time. That is approximately 23.5%
and 8.3% of one core respectively, excluding tmux server and application
CPU. The CLI uses 750 ms for a stable visible route, 1500 ms when no eligible
client is viewing, and 250 ms for a follow-up while route changes settle.
An existing client switching windows retains its image generation when the
receiving client set and measurements stay the same. tmux can then redraw
the pane from its saved grid independently of the probe interval.

Sixty executions of the combined route command against the running server
measured 6.71 ms median, 7.43 ms p95 and 9.84 ms maximum for process spawn,
query and output collection. The synchronous implementation ran this command
before launching the application. The current observer starts it on a
worker while the application starts and accepts the initial mode proof
only before the first application bytes reach the pane.

A PTY control replaced the route command with a process that sleeps for two
seconds. The observer times out at 180 ms. In five runs a fast fixture
application's first output reached the pane in 31–47 ms, and all five
applications exited successfully with a post-exit graphics diagnostic. The
relay can hold the first bytes for up to 16 ms while waiting for the mode proof.

## Restoring the styled app mark

The launch-path probe `tests/tmux_badge_restore.py` runs PaneSkin with the
captured Codex 0.172.0 startup stream in a private tmux server. The native mark
occupies two cells. After both cells receive image placeholders, the fixture
recolors the first glyph without altering the recognized text. The badge
withdraws while hero placeholders remain. The fixture then writes a new
RGB-colored X into only the first cell. The tmux grid retains the
new X and the original underscore with the other theme cells withdrawn. The
fixture then exits the alternate screen and the test checks that the original
primary screen marker returns with no placeholder cells. This checks tmux cell
contents and rendition on build 6757fa17f111. Ghostty pixel tests and the live
agent tests exercise a different boundary.

## Authored Codex copy in two pane sizes

A pair of disposable servers ran the normal `paneskin codex` launch against
the installed Codex on build 6757fa17f111. A PTY client reported 14 × 32 cell
pixels in both trials. At 2 seconds the hero and badge were present but the
full authored phrases were not yet visible in the captured grid. At 4, 10
and 15 seconds the hero and badge remained, with all three authored lines
present:

| Pane grids | Hero rows (zero-based) | Native copy rows (zero-based) |
|---|---|---|
| 89 × 58 | 8–42 | 44–46 |
| 274 × 67 | 12–46 | 48–50 |

The three lines were `讓想法，碼上成真`, `C O D E   I T   P O S S I B L E`
and `──  盤古大模型 · 昇騰計算平台  ──`. The captures check native tmux cells.
The authored slogan is bold while the other two lines are regular. When
the original pane's full pen cannot be proven, as on some Claude startup
paths, the copy remains gated to avoid changing that styling or the
application's rendition. The hero needs only foreground/background proof.

## Default command and visible real-agent checks

The normal Codex and Claude launch paths were exercised against their real
binaries in isolated tmux servers. The window was a dedicated test Ghostty
client. A primary-screen marker preceded each launch. The test typed a draft
without submitting it, cleared the draft, split the pane, restored its width,
switched tmux windows and exited. The 89 × 58 split is close to the user's
observed 89 × 55 pane. The crop covered the pane's horizontal span and its
middle vertical band. Counts below are red-dominant pixels sampled every
second pixel on each axis in a complete window frame; use them for comparison
within this setup only.

| Application | Welcome | While typing | 44-column split | Expanded | After window return | Exit |
|---|---:|---:|---:|---:|---:|---|
| Codex 0.172.0 | 26883 | 26883 | 13442 | 26883 | 26883 | 0, primary restored |
| Claude Code 2.1.326 | 26883 | 26883 | 0 | 26883 | 26883 | 0, primary restored |

The corresponding Codex tmux grid had 2234 placeholder cells at full width
and 610 at 44 columns. Claude had 2232 at full width and zero at 44 columns.
The draft remained readable in both agents. In a separate fixed 274 × 67
client-grid Codex run, the first real Ghostty client, second real client and
replacement after all clients detached each showed 35975 red samples in the
same crop and the pane contained 3047 placeholders.

Two additional private PTY tests ran the normal Codex command with automatic
tmux window sizing. The original client reported 89 × 55 cells at 14 × 32
pixels per cell and received a 3047-cell placement. A second client attached
at 80 × 24 with no pixel dimensions, yielding zero placeholders during that
transient state. Updating its PTY to 89 × 55 at 14 × 32 restored 3047 cells
and both clients received the upload. After detaching both, an 82 × 50
replacement received its own upload and showed 830 placement cells. In the
second test the newcomer initially had no pixels but kept an 89 × 55 grid.
Updating it to 10 × 20 pixels per cell restored an 1858-cell placement on
the same grid. A replacement at the original 14 × 32 density restored 3047
cells. These tests counted the pane cells and received uploads. The fixed
client-grid trial above supplies the separate composited pixel evidence.

A disabled-passthrough control passed typed input unchanged to a fixture,
preserved its exit status 23, and left the server option disabled. The original
unthemed binaries showed zero placeholders. Window samples captured in inactive
macOS Spaces sometimes only displayed the terminal's old initial frame;
the visual checks above used verified visible test windows. For an occupied
desktop, keep automatic tests in private PTYs and leave visual assessment to
the owner in their current pane.

At the time of these trials, D69 limited title overlays to the dedicated
direct window. D71 subsequently authorized reversible pane titles. In tmux
the program can keep the app's original badge
or skip styled theme copy when exact restoration or fit cannot be established.

## Transparent badge raster

An isolated four-profile build from the unchanged Huawei master passed the
normal prebuild checks and PaneSkin `doctor`. The tmux profile has transparent
28 × 28 and 144 × 96 variants. The direct path retains its 16 × 16 and 72 × 48
opaque variants. The common 28 × 32 two-cell target aspect-fits the square
raster at 28 × 28. At source raster row 16 and an alpha threshold of 128,
the new sample has six separated coverage runs. The legacy 16 × 16 binary-alpha
sample, bilinearly enlarged to the same width, has one.

The private Codex replay PTY captured the actual two-cell quiet upload through
tmux and decoded a 28 × 28 RGBA image with alpha from 0 to 255. Badge-only app
redraw restored the app mark and preserved the hero. The original primary
screen returned on exit. The probe checks bytes and pane cells. Composited
appearance on the owner's terminal remains for visual review.

## Pane title, badge and authored copy after owner review

Private PTYs attached to isolated servers using the local tmux fork and a
truecolor 89 × 55 grid with 14 × 32 pixel cells. Real Codex had 14 placeholder
cells on the header row (two for the badge, twelve for the title) and all three
native copy rows at 4, 10 and 15 seconds. Real Claude had 27 badge cells across
three rows and eleven title cells alongside the central art. Its native copy
appeared during the intro. Authenticating or sending a model prompt was not
part of these checks.

The overlay restoration tests replay each app's original header, restyle or
replace individual characters, and verify untouched characters and the primary
screen after exit. A component-level regression exercises Claude block glyphs
with inverse and mixed RGB/indexed backgrounds and a partially inherited pen.
The terminal reports and transfer captures measure what PaneSkin delivered.
The owner's pane remains the visual reference for contrast and perceived size.

## Claude delayed focus-events guidance

A private 89 × 58 tmux pane ran Claude Code 2.1.326 with color enabled and
focus reporting disabled. At about 10.5 seconds, Claude replaced its effort
indicator immediately above the upper composer divider with its own tmux
focus-events hint. No conversation output entered the welcome body. The old
adapter returned `band_occupied` and withdrew all layers at this transition.

The adapter now protects the occupied row immediately above a proved composer
and checks all remaining welcome cells with the existing blank-region rule.
The same text placed one row farther into the welcome body still revokes
decoration. The historical 118 × 28 recovery fixture can likewise authorize
its 116 × 14 blank body with its separate effort indicator protected.

After the change, the same private real Claude launch showed a themed pane in
all 65 grid samples taken every 250 ms from 2 through 18 seconds. The focus
hint appeared at the 10.5-second sample. All 53 samples from 5 through 18
seconds contained the authored copy. The trial changed no tmux configuration
outside its private server and checked pane cells without opening a window.

Claude's delayed tmux focus guidance appeared at about 10.5 seconds on a
private 89 × 58 pane. It occupies the row immediately above the verified
composer. With that row protected, all 65 quarter-second samples from 2 to
18 seconds retained 3083 image cells and all 53 samples from 5 seconds onward
retained the three native copy lines. A separate installed 89 × 55 run
retained all four layers at 10 and 15 seconds. These are pane cell samples.

## Transparent Claude badge over the panel background

The native Claude mascot uses cells with different backing colors. In a
color-enabled private 89 × 55 pane, the unthemed control had 11 sampled block
glyphs with explicit ANSI black and four with the default background.
Copying those colors underneath a transparent image carries the old block
pattern into the replacement.

A badge can use a uniform background witnessed in an immediately adjacent
blank column. Where both neighboring columns prove a background, they must
agree. The witnessed cells are protected until withdrawal. Restoration
still uses the exact original glyph and rendition of each covered cell.

Styled pane captures of the patched real Claude showed all 27 mascot
placeholder cells using the default panel background at welcome, while
draft text was visible, and after clearing the draft. The hero and native
title remained in place at these checkpoints. This check observed tmux cell
attributes in a private PTY.

## Native pane titles and startup header timing (2026-11-29)

In the pane renderer, the theme title is now text. Real Codex and Claude
returned the authored title strings and their original versions in private
truecolor tmux captures. The old renderer placed an opaque raster over this
target. A styled capture of the unthemed Claude mark found eleven explicit
ANSI black background cells among its block glyphs. With the panel background
proved from the adjacent blank cells, all 27 replacement badge cells used
the default pane background at welcome, while typing and at idle.

A private 89 × 55 PTY polled for the app title and first themed header on
the installed prior release. The first observed times after launch were
536/818 ms for Claude and 371/636 ms for Codex. Most of the gap was an
intentional 250 ms stabilization delay. The pane renderer now applies that
debounce only after repeated withdrawals within the same 250 ms interval.
The first replacement runs once the target and backup are verified.
App output can reach the pane before verification. Polling observes pane
contents and does not measure Ghostty compositor frame times.

## One-row pane-height sweep

At 89 columns and 14 × 32 pixel cells, the earlier Codex build lost copy at
intermediate heights 45–48 and 28–31, then restored it at smaller heights.
The hero was absent at height 44 even after two seconds following a shrink
from 45. Diagnostics showed `placement_does_not_fit` after the selected cache
frame's arrival. The later welcome redraw had narrowed the authorized band.

Selection now considers a fitting complete scene at every prepared hero
size before dropping copy. If resize output changes the authorized band
after a frame read or seed, the renderer chooses a fresh tier for the latest
committed geometry. No per-size assets are generated. The renderer still
requires the same blank-region and terminal-state proof at placement.

`tests/tmux_height_sweep.py` ran both actual CLIs using the release binary
through 94 settled checkpoints each, one row at a time from 58 down to 12 and
back. Each step had a 360 ms settle period.

| Application | Minimum hero rows | Minimum rows with all three copy lines |
|---|---:|---:|
| Codex | 19 | 23 |
| Claude Code, truecolor | 20 | 24 |

The hero and copy were present at every tested height above their thresholds,
including heights 44 and 27 on both strokes. Each run then made 48 more rapid
one-row changes and checked recovery at final height 44. This was a private
PTY grid check. One debug-build trial crossed the existing prediction wall-time
budget during a redraw; the production guard remains in place.

A transition trace also caught the stock Codex title returning for 257 ms
during an isolated welcome redraw. The final installed build immediately
reapplies a verified header after an isolated redraw and wakes the session
when the pane style observation finishes. In a final private 89 × 55 trial
the app-to-themed title samples were 382/396 ms for Codex and 566/580 ms
for Claude. Neither showed a later return to the stock title during the
three-second sampling window. These samples do not promise an invisible
first transition in every session.
