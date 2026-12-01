"""Compose the DeepSeek wordmark and build its direct and tmux header assets."""

import json
from math import ceil, sin
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageOps

ROOT = Path(__file__).with_name("brand")
BADGE_VARIANTS = (("small", 16, 16), ("large", 72, 48))
TMUX_BADGE_VARIANTS = (("small", 28, 28), ("large", 144, 96))
TITLE_SIZES = {"claude": (154, 32), "codex": (168, 32)}


def wordmark_for_stage(width):
    with Image.open(ROOT / "wordmark.png") as master:
        mark_width = round(width * 0.70)
        size = (mark_width, round(mark_width * master.height / master.width))
        return master.convert("RGBA").resize(size, Image.Resampling.LANCZOS)


def _swept_wordmark(mark, progress):
    width, height = mark.size
    center = (width - 1) / 2
    feather, crest, bend = width * 0.012, width * 0.08, width * 0.022
    advance = progress * (1.55 - 0.55 * progress)
    radius = advance * (center + bend + crest + feather)
    coverage = Image.new("L", mark.size)
    light = Image.new("L", mark.size)
    fill_pixels, light_pixels = coverage.load(), light.load()
    for y in range(height):
        row = y / max(1, height - 1)
        edge = radius + sin(row * 3.2 - 0.8) * bend * min(1, progress * 6)
        outer = min(width, ceil(center + edge + feather + 1))
        for x in range(max(0, width - outer), outer):
            depth = edge - abs(x - center)
            visible = max(0.0, min(1.0, depth / feather))
            reflection = max(0.0, min(1.0, (crest + feather - depth) / crest))
            fill_pixels[x, y] = round(255 * visible)
            light_pixels[x, y] = round(249 * visible * reflection**1.2)
    foam = Image.new("RGB", mark.size, (139, 220, 255))
    result = Image.composite(foam, mark.convert("RGB"), light)
    result.putalpha(ImageChops.multiply(mark.getchannel("A"), coverage))
    return result


def welcome_frame(character, wordmark, intro_time=None):
    """Follow the curtsy's source clock and hold the lettering through idle."""
    width = character.width
    canvas = Image.new("RGBA", (width, character.height + width // 8))
    canvas.paste(character)
    start, duration = 1.08, 0.70
    if intro_time is not None and intro_time <= start:
        return canvas
    if intro_time is not None and intro_time < start + duration:
        wordmark = _swept_wordmark(wordmark, (intro_time - start) / duration)
    x = (width - wordmark.width) // 2
    y = canvas.height - wordmark.height - round(width / 240)
    canvas.alpha_composite(wordmark, (x, y))
    return canvas


def still(output, name, rasters):
    variants = []
    for identity, raster in rasters:
        relative = f"{name}-{identity}.png"
        raster.save(output / relative, compress_level=9)
        variants.append({"id": identity, "frames": [relative]})
    return {
        "id": name,
        "native_fps": {"num": 1, "den": 1},
        "durations_us": [1_000_000],
        "variants": variants,
    }


def badge_rasters(whale, sizes, background=None):
    for identity, width, height in sizes:
        # Keep the whale centered in the cell box, using the full small target
        # and a square bounding box within the three-row Claude target.
        limit = min(width, height)
        icon = ImageOps.contain(whale, (limit, limit), Image.Resampling.LANCZOS)
        offset = ((width - icon.width) // 2, (height - icon.height) // 2)
        canvas = Image.new("RGBA", (width, height))
        canvas.paste(icon, offset)
        if background is not None:
            opaque = Image.new("RGB", canvas.size, background)
            opaque.paste(canvas, mask=canvas.getchannel("A"))
            canvas = opaque
        yield identity, canvas


def clips(output):
    presentation = json.loads((ROOT / "presentation.json").read_text(encoding="utf-8"))
    background = tuple(presentation["colours"]["dark"]["background"])
    with Image.open(ROOT / "whale.png") as source:
        whale = source.convert("RGBA")
    yield still(output, "badge", badge_rasters(whale, BADGE_VARIANTS, background))
    yield still(output, "badge-tmux", badge_rasters(whale, TMUX_BADGE_VARIANTS))
    font = ImageFont.load_default(size=24)
    foreground = tuple(presentation["colours"]["dark"]["ink"])
    for app, size in TITLE_SIZES.items():
        label = presentation["titles"][app]
        left, top, right, bottom = font.getbbox(label)
        inset = 4
        if right - left + inset > size[0] or bottom - top > size[1]:
            raise ValueError(f"DeepSeek {app} title does not fit its direct overlay")
        title = Image.new("RGB", size, background)
        ImageDraw.Draw(title).text(
            (inset - left, (size[1] - (bottom - top)) // 2 - top),
            label,
            font=font,
            fill=foreground,
        )
        yield still(output, f"title-{app}", [("native", title)])
