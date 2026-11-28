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

[Vertical sweep](../../../tests/tmux_height_sweep.py) ·
[Projected artwork checks](../../../themes/huawei/tests/test_render.py)
