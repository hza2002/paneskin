# Fluid artwork sizing in a tmux pane

PaneSkin fits the theme's reference aspect inside the verified region using
the measured cell dimensions. It reserves space for the native copy and its
gap before selecting a display rectangle. Padding yields near the readable
minimum. The limiting cell axis fixes the proportional scale. The opposite
axis rounds outward for cell ownership. The smallest sufficient cached raster
is selected against the actual artwork pixels, excluding that rounding margin.
The largest raster supplies detail when the display exceeds all cached sources.
These rules implement [contain sizing](https://www.w3.org/TR/css-images-3/#cover-contain)
using [Kitty virtual placements](https://sw.kovidgoyal.net/kitty/graphics-protocol/#unicode-placeholders).

## Real Codex measurements

Samples used an isolated tmux server, an 89-column pane and 14 × 32 pixel
cells. The display sizes and PNG dimensions below come from actual image
uploads. The example heights are observations from this setup.

| Pane height | Prior image in cells | Fluid image in cells | Fluid source in pixels |
|---:|---:|---:|---:|
| 24 | 23 × 9 | 23 × 9 | 320 × 288 |
| 29 | 23 × 9 | 31 × 12 | 640 × 576 |
| 37 | 46 × 18 | 51 × 20 | 1250 × 1125 |
| 41 | 46 × 18 | 61 × 24 | 1250 × 1125 |
| 48 | 46 × 18 | 79 × 31 | 1250 × 1125 |
| 58 | 87 × 35 | 87 × 35 | 1250 × 1125 |

A 150 × 80 pane used a 148 × 59 cell footprint with the largest raster. In
horizontal sweeps from 89 to 50 columns and back, the rendered dimensions
and visibility returned symmetrically for both applications. Codex had 40
distinct footprints. Claude had 21 and relinquished the main artwork in its
narrow application layout at 68 columns, restoring it at 69 on the return.
The two CLIs received no submitted prompts. These checks read pane cells and
protocol bytes. Perceived motion on a particular display requires visual review.

## Vertical resize verification

The installed release ran in two separate private tmux servers at 89 columns
and 14 × 32 pixels per cell. The sweep stepped through every height from
58 down to 12 and back at 450 ms per step after a 12-second startup hold.
For each visible rectangle, the probe read its position and cell footprint
from the pane grid and decoded the source PNG width and height from its
Kitty upload header. The two possible proportional pixel demands derived
from the footprint independently checked raster selection. The test also
checked single-row resize steps against the canonical 10:9 aspect so a
raster transition could not substitute a discrete display-size change.

Codex showed 27 distinct footprints and identical coordinates in both
directions at every height. Native copy appeared at height 23 with the same
23 × 9 footprint as height 22. The selected source was 320 × 288 at heights
19–26, 640 × 576 at 27–35 and 1250 × 1125 at 36–58. The rapid resize returned
to a 69 × 27 footprint and complete copy at height 44.

Claude also showed 27 distinct footprints. Native copy appeared at height
24 and kept the 23 × 9 footprint from height 23. The selected source was
320 × 288 at heights 20–27, 640 × 576 at 28–36 and 1250 × 1125 at 37–58.
The rapid resize restored the expected 67 × 26 footprint and copy at
height 44.

Ten Claude height pairs had different artwork coordinates or dimensions.
In each, the descending sample had an extra application status row directly
above the upper composer divider. The ascending sample kept the same divider
and had no status in that row. At height 53 this changed the guarded band
from [5, 46) to [5, 47) and the corresponding footprint from 87 × 34 to
87 × 35. At height 57 both footprints were 87 × 35 and the top moved from
row 7 to row 8 as the guarded band gained a row. The test independently
calculated the expected artwork dimensions and origin from the observed
guarded band and authored copy padding at every visible Claude checkpoint.
Matching bands produced exact geometry in both directions.

[Vertical sweep](../../../tests/tmux_height_sweep.py) ·
[Projected artwork checks](../../../themes/huawei/tests/test_render.py)

## Region growth and independent layers

In a 92-column, 31-row Claude pane, a delayed composer update can enlarge
the adapter's decoration band by a row. The terminal model can report that
row as blank while its original background remains unknown. The previous
runtime rejected the entire enlarged band during recovery from tmux copy
mode. A private tmux fixture reproduces the failure on the previous release.

The renderer remembers the band of its last committed placement and checks it
against the current screen before reuse. It verifies the hero footprint and
the sampled copy footprint, including cells used during cleanup. The title
and badge have separate recognition and restoration checks. When the hero
uses the same raster on the same client route, a size change updates its
existing virtual placement and preserves the animation slots. A change of
raster can require a new upload.

The regression checks cover an unproved extra row, later proof and growth,
focus changes, recovery from copy mode, foreground text entering the image,
and alternate-screen exit. The real CLI checks run in private tmux servers
with an attached PTY client. Captured cells and graphics commands establish
pane and protocol behavior. They do not measure the desktop compositor's
frame timing.

[Regression harness](../../../tests/tmux_region_recovery.py) ·
[Kitty graphics placement semantics](https://sw.kovidgoyal.net/kitty/graphics-protocol/#controlling-displayed-image-layout)

### Two active panes and parser deadlines

A 92×22 session lost its prediction after 16.3 s and remained unthemed until
exit. Its companion 92×32 session repeatedly withdrew and restored the scene.
Both recorded a resize as their first withdrawal. The predictor previously
discarded its grid permanently when one parser slice exceeded 2 ms.

A time-limited predictor now retains the unread suffix. Screen views resume
only after ordered catch-up, including any intervening geometry changes.
Backlog overflow and excessive parser work still disable prediction. The
relay can join fragmented terminal updates and pending prediction work within
its existing 12 ms join window before deciding whether to withdraw a layer.

An isolated tmux window ran real Codex and Claude side by side at the two
reported pane sizes. Both panes showed their themed titles and central image
at startup, after 20 interleaved resizes and focus switches, and after a
further 18 s at rest. These checks sample pane cells. Real geometry changes
can still expose application content until a safe repaint.

In a further dual-pane run the attached client drained graphics traffic while
the harness sampled both tmux grids. All 890 paired observations found the
themed title and hero in both panes during idle, focus changes, typing and
clearing unsubmitted drafts, and resizing the Codex pane from 22 to 28 rows
and back. Each pane was captured separately. These samples cannot rule out
shorter gaps between captures or a pixel-only flash in Ghostty.

The recovery fixture also writes foreground text inside the hero, verifies
that the text is visible while the independent header stays themed, then
clears the row. With no further application output, it requires both a new
client image upload and the return of the hero cells before exiting.

For held-key resizing, a private client drove 64 one-row changes between 22
and 30 rows at each target rate (30 and 60 changes/s). The companion pane
changed in the opposite direction. During the 60/s baseline, 48 of 88 Claude
samples and 45 of 88 Codex samples lacked either the themed header or the
complete hero. Both recovered. This differs from isolated size changes.

Resize handling now uses one kernel size sample for scene invalidation,
screen prediction and child PTY notification. Raster selection waits until
the child has established a usable cursor, and geometry validation uses the
grid bounds directly. Two runs of the revised release sampled both complete
scenes 73 and 102 ms after the last 60/s resize. Some intermediate samples
still lacked the theme. These are pane-grid observations on one machine,
not compositor frame timings or a worst-case guarantee.

A separate Claude test counted the literal native title during one-way growth
from 22 to 44 rows in a 92-column pane. The prior release exposed the native
title in 25 of 112 samples in one 30 changes/s run. The revised release gave
the native text replacement priority over image loading and limited the
250 ms contention backoff to repeated application writes competing with the
badge. Resizing resets that history. Across three revised runs (30, 60 and
60 changes/s), none of 126 in-drag samples contained the native title, and
the themed title was present at the end of each run. Samples cover tmux text
cells only and do not establish that every displayed pixel remained themed.
