"""Huawei artwork and motion for explicit author-time prebuilding.

Drawing formulas and bitmap glyphs derive from the audited Huawei artwork
renderer in Agent Bloom. Geometry, sampling, and frame generation are local.
"""

import json
import math
import random
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

SOURCE = Path(__file__).with_name("source")
INTRO_US = 2_950_000
IDLE_PERIOD_US = 8_000_000
IDLE_DURATION_US = 2_000_000
INK = {"dark": (238, 233, 228), "light": (30, 26, 27)}
# Authored bitmap code alphabet: no font installation or text antialiasing.
GLYPHS = (
    # Preserve the source alphabet's emphasis on binary code: 0101010110{}<>/=;+*#.
    ("111", "101", "101", "101", "111"),
    ("010", "110", "010", "010", "111"),
) * 5 + (
    ("011", "010", "100", "010", "011"),
    ("110", "010", "001", "010", "110"),
    ("001", "010", "100", "010", "001"),
    ("100", "010", "001", "010", "100"),
    ("001", "001", "010", "100", "100"),
    ("000", "111", "000", "111", "000"),
    ("010", "000", "010", "010", "100"),
    ("000", "010", "111", "010", "000"),
    ("101", "010", "111", "010", "101"),
    ("010", "111", "010", "111", "010"),
)


def clamp(value):
    return max(0.0, min(1.0, value))


def cubic(value):
    return 1 - (1 - clamp(value)) ** 3


def back(value):
    value = clamp(value) - 1
    return value * value * (2.25 * value + 1.25) + 1


def mix(left, right, fraction):
    return tuple(round(a + (b - a) * fraction) for a, b in zip(left, right))


def material(path, size, grid):
    with Image.open(path) as source:
        sampled = source.convert("RGBA").resize(grid, Image.Resampling.BOX)
    sampled.putalpha(sampled.getchannel("A").point(lambda a: 255 if a >= 128 else 0))
    return sampled.resize(size, Image.Resampling.NEAREST)


class Renderer:
    """Render one finite canvas. Times are integer microseconds within the clip."""

    def __init__(self, width, height, scheme="dark", *, wordmark=True):
        if (
            type(width) is not int
            or type(height) is not int
            or min(width, height) < 48
            or max(width, height) > 4096
            or width * height * 4 > 16 * 1024**2
        ):
            raise ValueError("Huawei dimensions exceed the artwork budget")
        if scheme not in INK:
            raise ValueError("Huawei color scheme must be dark or light")
        self.scheme = scheme
        self.static = Image.new("RGBA", (width, height))
        geometry = json.loads((SOURCE / "motion.json").read_text())
        # A reference canvas is 44 cells wide including two cells on each
        # side. Scale the reference grid with the tier, not with the window.
        cell_w = width / 44
        cell_h = 2.12 * cell_w
        self.code_cell = (cell_w, cell_h)
        self.tile = (max(1, round(cell_w)), max(1, round(cell_h)))
        letter_aspect = 1520 / 256
        word_h = min(4 * cell_h, height / 4, (width - 4 * cell_w) / letter_aspect)
        if not wordmark:
            word_h = 0
        gap = min(cell_h, height / 12) if wordmark else 0
        left, top, right, bottom = geometry["bounds"]
        top = min(0, top)
        logo_w = min(
            (width - 4 * cell_w) / (right - left),
            (height - word_h - gap) * (1600 / 1272) / (bottom - top),
        )
        logo_h = logo_w * (1272 / 1600)
        self.logo_rect = (
            round((width - logo_w * (right - left)) / 2 - left * logo_w),
            round(-top * logo_h),
            round(logo_w),
            round(logo_h),
        )
        x, y, dw, dh = self.logo_rect
        logo_grid = (max(1, round(dw / cell_w * 2)), max(1, round(dh / cell_h * 4)))
        self.logo = material(SOURCE / "logo-master.png", (dw, dh), logo_grid)
        self.settled_logo = Image.new("RGBA", self.static.size)
        self.settled_logo.alpha_composite(self.logo, (x, y))
        self.static.alpha_composite(self.settled_logo)
        self.word = self.word_rect = None
        self.word_locks = {}
        if wordmark:
            ww, wh = round(word_h * letter_aspect), round(word_h)
            self.word_rect = ((width - ww) // 2, height - wh, ww, wh)
            grid = (max(1, round(ww / cell_w * 2)), max(1, round(wh / cell_h * 4)))
            word = material(SOURCE / "wordmark-master.png", (ww, wh), grid)
            self.word = Image.new("RGBA", word.size, INK[scheme])
            self.word.putalpha(word.getchannel("A"))
            self.static.alpha_composite(self.word, self.word_rect[:2])
            rng = random.Random(7)
            tw, th = self.tile
            for row, gy in enumerate(range(0, wh, th)):
                for col, gx in enumerate(range(0, ww, tw)):
                    if (
                        self.word.getchannel("A")
                        .crop((gx, gy, gx + tw, gy + th))
                        .getbbox()
                    ):
                        self.word_locks[row, col] = (
                            1.15 + 0.62 * gx / ww + rng.uniform(0, 0.1)
                        )

        ox, oy = geometry["origin"]
        self.origin = (x + ox * dw, y + oy * dh)
        entries = []
        for polygon in geometry["petals"]:
            points = [((px - ox) * dw, (py - oy) * dh) for px, py in polygon]
            angle = math.atan2(
                sum(px for px, _ in points), -sum(py for _, py in points)
            )
            entries.append((angle, points))
        ranks = sorted({round(abs(angle), 1) for angle, _ in entries})
        self.petals = [
            (angle, ranks.index(round(abs(angle), 1)), points)
            for angle, points in entries
        ]
        self.posed = 0.36 + 0.075 * (len(ranks) - 1) + 0.82
        self.motion_grid = (88, max(1, round(height / cell_h * 4)))
        with Image.open(SOURCE / "logo-master.png") as source:
            field = source.convert("RGB").resize((dw, dh), Image.Resampling.BILINEAR)
        self.motion_colour = Image.new("RGB", self.static.size, (151, 30, 35))
        self.motion_colour.paste(field, (x, y))
        self.birth_frames = []

    def settled(self):
        return self.static.copy()

    def births_at(self, time):
        # Measure birth at fixed 60 Hz authoring ticks. Cached snapshots make
        # sampling independent of whether the caller seeks or plays in order.
        tick = int(time * 60 + 1e-9)
        tw, th = self.tile
        while len(self.birth_frames) <= tick - 18:
            sample = (len(self.birth_frames) + 18) / 60
            before = self.birth_frames[-1] if self.birth_frames else {}
            mask = self.motion_mask(sample)
            births = {}
            bounds = mask.getbbox()
            if bounds:
                for row in range(bounds[1] // th, (bounds[3] + th - 1) // th):
                    for col in range(bounds[0] // tw, (bounds[2] + tw - 1) // tw):
                        if mask.crop(
                            (col * tw, row * th, (col + 1) * tw, (row + 1) * th)
                        ).getbbox():
                            key = row, col
                            births[key] = before.get(key, sample)
            self.birth_frames.append(births)
        return self.birth_frames[tick - 18]

    def motion_mask(self, time):
        size = self.motion_grid
        mask = Image.new("L", size)
        draw = ImageDraw.Draw(mask)
        sx, sy = size[0] / self.static.width, size[1] / self.static.height
        ox, oy = self.origin
        scale = 0.22 + 0.78 * cubic((time - 0.3) / 0.75)
        for angle, rank, polygon in self.petals:
            delta = -angle * 0.94 * (1 - back((time - 0.36 - 0.075 * rank) / 0.82))
            co, si = math.cos(delta) * scale, math.sin(delta) * scale
            draw.polygon(
                [
                    ((ox + x * co - y * si) * sx, (oy + x * si + y * co) * sy)
                    for x, y in polygon
                ],
                fill=255,
            )
        return mask.resize(self.static.size, Image.Resampling.NEAREST)

    def code_glyph(self, draw, x, y, width, height, key, time, colour, opacity=255):
        """A dense hard-edged code glyph, sized independently of artwork pixels."""
        glyph = GLYPHS[(key[0] * 11 + key[1] * 7 + int(time * 20)) % len(GLYPHS)]
        gx, gy = max(1, round(width * 0.72)), max(1, round(height * 0.66))
        x += max(0, (width - gx) // 2)
        y += max(0, (height - gy) // 2)
        for row, bits in enumerate(glyph):
            for col, bit in enumerate(bits):
                if bit == "1":
                    x0, y0 = round(x + col * gx / 3), round(y + row * gy / 5)
                    x1, y1 = (
                        round(x + (col + 1) * gx / 3),
                        round(y + (row + 1) * gy / 5),
                    )
                    if x1 > x0 and y1 > y0:
                        draw.rectangle(
                            (x0, y0, x1 - 1, y1 - 1), fill=colour + (opacity,)
                        )

    def petal_frame(self, time):
        """Newly occupied edge cells condense from code into solid petals."""
        mask = self.motion_mask(time)
        heat = cubic((time - 0.3) / 1.1)
        colour = Image.blend(
            Image.new("RGB", self.static.size, (151, 30, 35)), self.motion_colour, heat
        )
        colour = colour.convert("RGBA")
        colour.putalpha(mask)
        born = self.births_at(time)
        cell_w, cell_h = self.code_cell
        glyphs = Image.new("RGBA", self.static.size)
        code = ImageDraw.Draw(glyphs)
        warmth = Image.new("L", self.static.size)
        paint = ImageDraw.Draw(warmth)
        pixels = self.motion_colour.load()
        tile_w, tile_h = max(1, round(cell_w)), max(1, round(cell_h))
        bounds = mask.getbbox()
        if bounds is not None:
            for row in range(bounds[1] // tile_h, (bounds[3] + tile_h - 1) // tile_h):
                y = row * tile_h
                for col in range(
                    bounds[0] // tile_w, (bounds[2] + tile_w - 1) // tile_w
                ):
                    x = col * tile_w
                    box = (
                        x,
                        y,
                        min(self.static.width, x + tile_w),
                        min(self.static.height, y + tile_h),
                    )
                    tile = mask.crop(box)
                    _, high = tile.getextrema()
                    if high == 0:
                        continue
                    key = row, col
                    first = born.get(key, time)
                    age = time - first
                    # Each cell condenses on its own birth clock. A global
                    # time/edge switch made whole groups turn solid at once.
                    if age < 0.22:
                        solid = cubic((age - 0.08) / 0.14)
                        mask.paste(
                            tile.point([round(value * solid) for value in range(256)]),
                            box,
                        )
                        base = pixels[
                            min(self.static.width - 1, x),
                            min(self.static.height - 1, y),
                        ]
                        self.code_glyph(
                            code,
                            x,
                            y,
                            box[2] - x,
                            box[3] - y,
                            key,
                            time,
                            mix((255, 104, 88), base, clamp(age / 0.12)),
                            opacity=round(255 * (1 - solid)),
                        )
                        paint.rectangle(
                            (box[0], box[1], box[2] - 1, box[3] - 1),
                            fill=round(255 * (1 - age / 0.22)),
                        )
        colour = Image.composite(
            Image.new("RGBA", self.static.size, (255, 104, 88)), colour, warmth
        )
        colour.putalpha(mask)
        colour.alpha_composite(glyphs)
        if time >= self.posed:
            # Moving contours and prepared pixels have different sampling
            # grids. Crossfade the complete layer, including alpha and code,
            # rather than replacing its mask abruptly at the posed boundary.
            settle = cubic((time - self.posed) / (1.62 - self.posed))
            colour = Image.blend(
                colour.convert("RGBa"), self.settled_logo.convert("RGBa"), settle
            ).convert("RGBA")
        return colour

    def word_decode(self, time, *, ambient=False):
        """Cell-sized code appears only where the final wordmark has ink."""
        if self.word is None:
            return None
        width, height = self.word.size
        if (ambient and time >= 0.9) or (not ambient and time >= 2.1):
            return self.word
        cell_w, cell_h = self.code_cell
        tile_w, tile_h = max(1, round(cell_w)), max(1, round(cell_h))
        image = Image.new("RGBA", (width, height))
        draw = ImageDraw.Draw(image)
        ink = INK[self.scheme]
        lead = (190, 70, 74)
        for row, y in enumerate(range(0, height, tile_h)):
            for col, x in enumerate(range(0, width, tile_w)):
                box = (x, y, min(width, x + tile_w), min(height, y + tile_h))
                material = self.word.crop(box)
                if material.getchannel("A").getbbox() is None:
                    continue
                # Locks are prepared once from the source theme's seeded cadence.
                lock = self.word_locks[(row, col)]
                if ambient:
                    if (lock - 1.15) / 0.72 <= time / 0.9:
                        image.alpha_composite(material, (x, y))
                    else:
                        self.code_glyph(
                            draw,
                            x,
                            y,
                            tile_w,
                            tile_h,
                            (row, col),
                            time,
                            mix(ink, (232, 52, 60), 0.35),
                        )
                elif time >= lock:
                    local = clamp((time - lock) / 0.22)
                    tinted = Image.new(
                        "RGBA", material.size, mix((255, 255, 255), ink, local)
                    )
                    tinted.putalpha(material.getchannel("A"))
                    image.alpha_composite(tinted, (x, y))
                elif time >= lock - 0.34:
                    self.code_glyph(
                        draw,
                        x,
                        y,
                        tile_w,
                        tile_h,
                        (row, col),
                        time,
                        lead,
                        opacity=round(255 * clamp((time - lock + 0.34) / 0.2)),
                    )
        return image

    def sweep(self, image, progress):
        if not 0 < progress < 1:
            return image
        size = image.width
        center = -0.25 + 1.5 * (progress * progress * (3 - 2 * progress))
        # A diagonal luminance field, evaluated by Pillow's affine sampler.
        ramp = Image.new("L", (size * 2, 1))
        ramp.putdata(
            [
                round(0.7 * 255 * max(0, 1 - abs(x / (size - 1) - center) / 0.085) ** 2)
                for x in range(size * 2)
            ]
        )
        glow = ramp.transform(
            image.size,
            Image.Transform.AFFINE,
            (
                1 / 1.45,
                -0.45 * size / (1.45 * image.height),
                0.45 * size / 1.45,
                0,
                0,
                0,
            ),
            resample=Image.Resampling.NEAREST,
        )
        glow = ImageChops.multiply(glow, image.getchannel("A"))
        shine = Image.new("RGBA", image.size, (255, 236, 226))
        if self.word_rect is not None:
            x, y, width, height = self.word_rect
            accent = (199, 0, 11) if self.scheme == "light" else (232, 52, 60)
            ImageDraw.Draw(shine).rectangle(
                (x, y, x + width - 1, y + height - 1), fill=accent + (255,)
            )
        shine.putalpha(glow)
        # Replace only RGB. Compositing an alpha-bearing glow must not change
        # the binary material edge or leave translucent pixels after the pass.
        result = Image.composite(shine, image, glow)
        result.putalpha(image.getchannel("A"))
        return result

    def render_intro(self, time_us):
        if type(time_us) is not int or not 0 <= time_us <= INTRO_US:
            raise ValueError("Huawei intro time is outside the clip")
        time = time_us / 1_000_000
        if time >= 2.72:
            return self.settled()
        image = Image.new("RGBA", self.static.size)
        if time < 0.3:
            if time < 0.11 or time >= 0.19:
                x, y = self.origin
                unit = max(2, round(self.logo.width / 40))
                ImageDraw.Draw(image).rectangle(
                    (round(x), round(y) - unit, round(x) + unit, round(y)),
                    fill=(215, 23, 24, 255),
                )
        elif time >= 1.62:
            image.alpha_composite(self.settled_logo)
        else:
            image.alpha_composite(self.petal_frame(time))
        word = self.word_decode(time)
        if word is not None:
            image.alpha_composite(word, self.word_rect[:2])
        return self.sweep(image, (time - 2.02) / 0.7)

    def render_idle(self, time_us):
        if type(time_us) is not int or not 0 <= time_us <= IDLE_PERIOD_US:
            raise ValueError("Huawei idle time is outside the clip")
        image = self.settled()
        if time_us == 0 or time_us >= IDLE_DURATION_US:
            return image
        time = time_us / 1_000_000
        if time < 0.9 and self.word is not None:
            x, y, width, height = self.word_rect
            image.paste((0, 0, 0, 0), (x, y, x + width, y + height))
            image.alpha_composite(self.word_decode(time, ambient=True), (x, y))
        return self.sweep(image, time / 2)
