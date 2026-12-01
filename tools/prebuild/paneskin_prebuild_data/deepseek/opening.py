"""Render the whale's wake and its arrival at the apron print during prebuild."""

from functools import lru_cache
from math import cos, exp, hypot, pi, radians, sin

from PIL import Image, ImageChops, ImageDraw, ImageFilter

from .brand import ROOT


# The print centre and width are measured in the 960px curtsy master.
APRON = (454 / 960, 695 / 960)
PRINT_WIDTH = 79 / 960
DEPARTURE = 0.42
CONTACT = 1.26
END = 1.72
FOAM = (112, 187, 255)
INK = (69, 99, 159)


@lru_cache(maxsize=1)
def _mark() -> Image.Image:
    with Image.open(ROOT / "whale.png") as source:
        return source.convert("RGBA")


def _smooth(start, end, value):
    phase = max(0, min(1, (value - start) / (end - start)))
    return phase * phase * (3 - 2 * phase)


def _ribbon(draw, points, width, colour):
    """Stroke a sampled curve with a tapered start and tip."""
    sides = ([], [])
    for index, (x, y) in enumerate(points):
        before = points[max(0, index - 1)]
        after = points[min(len(points) - 1, index + 1)]
        dx, dy = after[0] - before[0], after[1] - before[1]
        length = hypot(dx, dy) or 1
        local_width = width * sin(pi * index / (len(points) - 1)) ** 0.74
        sides[0].append((x - dy * local_width / length, y + dx * local_width / length))
        sides[1].append((x + dy * local_width / length, y - dx * local_width / length))
    draw.polygon(sides[0] + sides[1][::-1], fill=colour)


def _pose(time):
    swim = _smooth(DEPARTURE, CONTACT, time)
    turn = _smooth(0.52, CONTACT, time)
    rest = _smooth(0, 0.25, time)
    centre = (
        0.788 * (1 - swim) + APRON[0] * swim - 0.087 * sin(pi * swim),
        0.42 * (1 - swim) + APRON[1] * swim - 0.105 * sin(pi * swim),
    )
    shrinking = turn**2
    width = (0.303 + 0.016 * rest) * (1 - shrinking) + PRINT_WIDTH * shrinking
    pitch = 4 * (1 - rest) - 9 * sin(2 * pi * swim) + 19 * sin(pi * turn)
    return centre, width, pitch, turn


def _tail(time, size):
    (x, y), width, pitch, turn = _pose(time)
    w, h = size
    angle = radians(pitch)
    dx = w * width * (0.988 - 0.5)
    dy = w * width * (_mark().height / _mark().width - 0.12 * turn) * (0.086 - 0.5)
    return x * w + dx * cos(angle) + dy * sin(angle), y * h - dx * sin(angle) + dy * cos(angle)


def character_frame(source: Image.Image, time: float) -> Image.Image:
    """Apply the opening artwork at the elapsed clip time in seconds."""
    if time >= END:
        return source
    w, h = source.size
    tail_x, tail_y = _tail(time, source.size)
    spread = 0.15 + 0.29 * _smooth(0.70, CONTACT, time)
    trail = _smooth(0.44, 0.78, time) * (1 - _smooth(1.35, END, time))
    open_behind = _smooth(1.08, 1.54, time)
    apron_spread = _smooth(0.87, 1.13, time)
    stitched = _smooth(1.15, CONTACT, time)
    # The front starts at the tail. As the whale dives, the upper part of the
    # same wave fans towards the head and the bottom follows the apron.
    edge = []
    for row in range(101):
        y = h * row / 100
        distance = (y - tail_y) / h
        wave = spread * distance + 0.052 * sin(pi * 3 * distance)
        lower = 0.13 * _smooth(0.1, -0.19, distance) * _smooth(0.94, CONTACT, time)
        x = tail_x + w * (wave - lower - 0.66 * open_behind)
        # The lower edge runs ahead over the white fabric. Hold its centre
        # until the swimming whale reaches it so there is just one blue whale.
        fabric = apron_spread * exp(-(((y / h - APRON[1]) / 0.104) ** 2))
        stitch_edge = w * (APRON[0] + 0.022 - 0.10 * stitched)
        x += fabric * max(0, 1 - stitched) * (stitch_edge - x)
        edge.append((x, y))

    mask = Image.new("L", source.size)
    ImageDraw.Draw(mask).polygon(edge + [(w, h), (w, 0)], fill=255)
    mask = mask.filter(ImageFilter.GaussianBlur(w * 0.009))
    reflection = Image.new("L", source.size)
    ImageDraw.Draw(reflection).line(edge, fill=round(135 * trail), width=max(1, round(w * 0.014)))
    reflection = reflection.filter(ImageFilter.GaussianBlur(w * 0.003))
    result = Image.composite(Image.new("RGB", source.size, FOAM), source.convert("RGB"), reflection)
    result.putalpha(ImageChops.multiply(mask, source.getchannel("A")))

    wake = Image.new("RGBA", source.size)
    draw = ImageDraw.Draw(wake)
    for direction, line_width in ((-1, 0.0028), (1, 0.0038)):
        points = []
        for step in range(33):
            age = step / 32
            x, y = _tail(max(0, time - 0.21 * age), source.size)
            points.append((x + w * 0.024 * age, y + h * direction * 0.037 * sin(pi * 0.8 * age)))
        _ribbon(draw, points, w * line_width, FOAM + (round(202 * trail),))
    if CONTACT <= time < 1.55:
        # Two short reflections mark where the logo settles into its print.
        pulse = (time - CONTACT) / (1.55 - CONTACT)
        pressure = sin(pi * pulse) * (1 - pulse)
        radius = w * (0.05 + 0.095 * pulse)
        cx, cy = APRON[0] * w, APRON[1] * h
        for start in (0.05 * pi, 1.16 * pi):
            points = []
            for step in range(33):
                angle = start + step * pi * 0.72 / 32
                points.append((cx + radius * cos(angle), cy + radius * 0.32 * sin(angle)))
            _ribbon(draw, points, w * 0.0038, FOAM + (round(246 * pressure),))
    result.alpha_composite(wake)

    if time < 1.325:
        (x, y), width, pitch, turn = _pose(time)
        logo = _mark()
        length = max(1, round(w * width))
        height = max(1, round(length * (logo.height / logo.width - 0.12 * turn)))
        logo = logo.resize((length, height), Image.Resampling.LANCZOS)
        logo = logo.rotate(pitch, Image.Resampling.BICUBIC, expand=True)
        opacity = 1 - _smooth(1.185, 1.325, time)
        ink = _smooth(0.92, CONTACT, time)
        colour = Image.blend(logo.convert("RGB"), Image.new("RGB", logo.size, INK), ink)
        colour.putalpha(logo.getchannel("A").point(lambda a: round(a * opacity)))
        result.alpha_composite(
            colour, (round(x * w - logo.width / 2), round(y * h - logo.height / 2))
        )

    return result
