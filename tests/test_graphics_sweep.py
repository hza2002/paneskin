"""Feed the pane measurement functions directly, without a live client."""

import unittest

import tmux_height_sweep as sweep


class SweepProperties(unittest.TestCase):
    def test_placeholder_measurement_is_independent_of_top_row(self):
        # A placeholder and its combining row/column marks take one cell.
        cell = sweep.PLACEHOLDER + "\u0305\u0305"
        for top in range(9):
            for width in (13, 27, 64):
                with self.subTest(top=top, width=width):
                    lines = [""] * top + ["界 " + cell * width] * 3
                    lines.extend(["", cell * 4])
                    self.assertEqual(
                        sweep.placeholder_rect("\n".join(lines)),
                        {"column": 3, "row": top, "width": width, "height": 3},
                    )

    def test_height_limited_art_uses_the_smallest_sufficient_raster(self):
        # The height fixes the required pixels at these unambiguous sizes.
        # Above the largest raster the renderer uses its highest resolution.
        rasters = [(320, 288), (640, 576), (1250, 1125)]
        for height in (6, 12, 24, 36):
            pixels = height * sweep.CELL_HEIGHT
            width = (pixels * 10 + 9 * sweep.CELL_WIDTH - 1) // (9 * sweep.CELL_WIDTH)
            expected = next((r for r in rasters if r[1] >= pixels), rasters[-1])
            for raster in rasters:
                sample = {
                    "grid": [width + 4, height + 10],
                    "hero": {"column": 2, "row": 5, "width": width, "height": height},
                    "source_png_pixels": raster,
                }
                with self.subTest(height=height, raster=raster):
                    if raster == expected:
                        sweep.validate_geometry(sample)
                    else:
                        with self.assertRaises(AssertionError):
                            sweep.validate_geometry(sample)
