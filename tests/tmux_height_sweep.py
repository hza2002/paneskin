"""Measure themed pane geometry and resize recovery with a real CLI in private tmux."""

import argparse
import base64
import fcntl
from itertools import pairwise
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import struct
import subprocess
import tempfile
import termios
import time
import unicodedata


ROOT = Path(__file__).resolve().parents[1]
CELL_WIDTH = 14
CELL_HEIGHT = 32
SOURCE_ASPECT = (10, 9)
SOURCE_RASTERS = ((320, 288), (640, 576), (1250, 1125))
FIRST = 58
LAST = 12
RAPID_MIN = 27
RAPID_FINAL = 44
UPLOAD_HEAD = re.compile(rb"\x1b_G(a=T,[0-9A-Za-z=,]{1,160});([A-Za-z0-9+/]{32})")
PLACEHOLDER = chr(0x10EEEE)
COPY = {
    "codex": ("讓想法，碼上成真", "C O D E   I T   P O S S I B L E"),
    "claude": ("從一行代碼，打開新的可能", "M A K E   I T   P O S S I B L E"),
}


def placeholder_rect(screen):
    positions = set()
    for row, line in enumerate(screen.splitlines()):
        # The Huawei badge is narrower than the smallest hero rectangle.
        if line.count(PLACEHOLDER) <= 12:
            continue
        column = 0
        for character in line:
            if unicodedata.combining(character):
                continue
            if character == PLACEHOLDER:
                positions.add((row, column))
            column += 2 if unicodedata.east_asian_width(character) in ("W", "F") else 1
    if not positions:
        return None
    top = min(row for row, _ in positions)
    bottom = max(row for row, _ in positions) + 1
    left = min(column for _, column in positions)
    right = max(column for _, column in positions) + 1
    width, height = right - left, bottom - top
    assert len(positions) == width * height, ("fragmented artwork", width, height, len(positions))
    return {"column": left, "row": top, "width": width, "height": height}


def validate_geometry(sample):
    rect = sample["hero"]
    if rect is None:
        return
    columns, rows = sample["grid"]
    left, top = rect["column"], rect["row"]
    width, height = rect["width"], rect["height"]
    assert 0 <= left < left + width <= columns, sample
    assert 0 <= top < top + height <= rows, sample
    assert abs(left - (columns - left - width)) <= 2, ("not centered", sample)
    source_width, source_height = SOURCE_ASPECT
    assert (abs(width * CELL_WIDTH * source_height - height * CELL_HEIGHT * source_width)
            <= CELL_WIDTH * source_height + CELL_HEIGHT * source_width), (
                "artwork aspect ratio distorted beyond cell rounding", sample,
            )

    def div_ceil(numerator, denominator):
        return (numerator + denominator - 1) // denominator

    # The exact demand snaps one axis; the other expands by at most one
    # cell in the observed footprint. Derive both admissible limiting cases.
    width_px, height_px = width * CELL_WIDTH, height * CELL_HEIGHT
    width_limited_height = div_ceil(width_px * source_height, source_width)
    height_limited_width = div_ceil(height_px * source_width, source_height)
    demands = []
    if div_ceil(width_limited_height, CELL_HEIGHT) == height:
        demands.append((width_px, width_limited_height))
    if div_ceil(height_limited_width, CELL_WIDTH) == width:
        demands.append((height_limited_width, height_px))
    expected = {
        next((raster for raster in SOURCE_RASTERS
              if raster[0] >= demand[0] and raster[1] >= demand[1]), SOURCE_RASTERS[-1])
        for demand in demands
    }
    assert tuple(sample["source_png_pixels"]) in expected, (
        "source raster does not match observed display demand", sample, expected,
    )


def artwork_signature(sample):
    hero = sample["hero"]
    return (tuple(hero[key] for key in ("column", "width", "height")) if hero else None,
            sample["source_png_pixels"], sample["copy"])


def validate_sweep(samples, growing):
    # Size by itself must not bring back a layer as space gets smaller.
    for name in ("hero", "copy"):
        flags = [bool(sample[name]) for sample in samples]
        assert flags == sorted(flags, reverse=not growing), (name, samples)
    sizes = [(sample["hero"]["width"], sample["hero"]["height"])
             for sample in samples if sample["hero"]]
    for axis in (0, 1):
        dimensions = [size[axis] for size in sizes]
        assert dimensions == sorted(dimensions, reverse=not growing), (
            "artwork dimension must scale monotonically", axis, dimensions,
        )
    width_step = ((CELL_HEIGHT * SOURCE_ASPECT[0])
                  + (CELL_WIDTH * SOURCE_ASPECT[1]) - 1) // (CELL_WIDTH * SOURCE_ASPECT[1])
    for before, after in pairwise(sizes):
        assert abs(after[0] - before[0]) <= width_step + 1, ("abrupt artwork width", before, after)
        assert abs(after[1] - before[1]) <= 1, ("abrupt artwork height", before, after)
    raster_widths = [sample["source_png_pixels"][0] for sample in samples if sample["hero"]]
    assert raster_widths == sorted(raster_widths, reverse=not growing), (
        "cached raster selection must scale monotonically", raster_widths,
    )
    return sizes


def review(directory, app, binary, tmux, cache, settle):
    config = directory / "tmux.conf"
    config.write_text(
        "set -g allow-passthrough all\nset -g status off\nset -g remain-on-exit on\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    env = {
        key: value for key, value in os.environ.items()
        if key not in ("TMUX", "TMUX_PANE", "NO_COLOR")
    }
    env["TERM"] = "xterm-ghostty"
    env["COLORTERM"] = "truecolor"
    env["PATH"] = str(tmux.parent) + os.pathsep + env["PATH"]
    prefix = [str(tmux), "-S", str(directory / "socket"), "-f", str(config)]
    ready = directory / "ready"
    launch = [str(binary.resolve()), app]
    if cache is not None:
        launch.extend(["--cache", str(cache.resolve())])
    start = directory / "start.sh"
    start.write_text(
        f"while [ ! -e {shlex.quote(str(ready))} ]; do sleep .05; done\n"
        "printf '\\033[0m'\n"
        + shlex.join(launch)
        + "\nsleep 5\n"
    )

    def run(*tokens):
        return subprocess.check_output(prefix + list(tokens), env=env, text=True, timeout=5)

    pane = run("new-session", "-d", "-s", "sweep", "-P", "-F", "#{pane_id}",
               "-c", str(ROOT), shlex.join(["/bin/sh", str(start)])).strip()
    pid, descriptor = pty.fork()
    if pid == 0:
        fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("HHHH", 70, 89, 89 * CELL_WIDTH,
                                                    70 * CELL_HEIGHT))
        os.execve(prefix[0], prefix + ["attach", "-t", "sweep"], env)

    wire_tail = b""
    uploads = {}

    def observe_uploads(data):
        nonlocal wire_tail
        chunk = wire_tail + data
        for match in UPLOAD_HEAD.finditer(chunk):
            fields = dict(pair.split(b"=", 1) for pair in match[1].split(b",") if b"=" in pair)
            if (fields.get(b"U") != b"1" or fields.get(b"f") != b"100"
                    or not fields.get(b"c", b"").isdigit() or not fields.get(b"r", b"").isdigit()):
                continue
            header = base64.b64decode(match[2], validate=True)
            if header[:8] == b"\x89PNG\r\n\x1a\n":
                cell_dimensions = (int(fields[b"c"]), int(fields[b"r"]))
                uploads[cell_dimensions] = struct.unpack_from(">II", header, 16)
        wire_tail = chunk[-256:]

    def drain(seconds):
        deadline = time.monotonic() + seconds
        while (remaining := deadline - time.monotonic()) > 0:
            if select.select([descriptor], [], [], min(remaining, .04))[0]:
                observe_uploads(os.read(descriptor, 65536))

    def resize(height):
        run("resize-pane", "-t", pane, "-y", str(height))

    def capture(height):
        columns, rows = map(int, run("display-message", "-p", "-t", pane,
                                     "#{pane_width} #{pane_height}").split())
        assert rows == height, (height, rows)
        screen = run("capture-pane", "-p", "-t", pane)
        screen_rows = screen.splitlines()
        hero = placeholder_rect(screen)
        copy_lines = (*COPY[app], "盤古大模型 · 昇騰計算平台")
        copy_rows = [next((row for row, text in enumerate(screen_rows) if line in text), None)
                     for line in copy_lines]
        copy_shown = all(row is not None for row in copy_rows)
        if copy_shown:
            assert hero and all(row >= hero["row"] + hero["height"] for row in copy_rows), (
                "native copy overlaps artwork", hero, copy_rows,
            )
        source = uploads.get((hero["width"], hero["height"])) if hero else None
        if hero:
            assert source, ("no observed PNG upload for this artwork footprint", hero, uploads)
            assert source[0] * SOURCE_ASPECT[1] == source[1] * SOURCE_ASPECT[0], (
                "cached raster changed canonical aspect ratio", source,
            )
        app_rows = [row for row, text in enumerate(screen_rows)
                    if text.strip() and PLACEHOLDER not in text and row not in copy_rows]
        sample = {"height": height, "grid": [columns, rows], "hero": hero,
                  "source_png_pixels": source, "copy": copy_shown, "app_rows": app_rows}
        validate_geometry(sample)
        return sample

    try:
        deadline = time.monotonic() + 5
        while not run("list-clients").strip():
            assert time.monotonic() < deadline, "private tmux client did not attach"
            drain(.05)
        run("split-window", "-v", "-d", "-t", pane, "-l", "10", "sleep 180")
        resize(FIRST)
        drain(.35)
        ready.touch()
        drain(5)
        initial = capture(FIRST)
        assert initial["hero"] and initial["copy"], "real CLI did not enter themed welcome"

        def sweep(sizes):
            samples = []
            for size in sizes:
                resize(size)
                drain(settle)
                samples.append(capture(size))
            return samples

        descending = sweep(range(FIRST, LAST - 1, -1))
        ascending = sweep(range(LAST, FIRST + 1))
        desc_sizes = validate_sweep(descending, growing=False)
        asc_sizes = validate_sweep(ascending, growing=True)
        origin_changes = []
        for left, right in zip(descending, reversed(ascending)):
            assert left["height"] == right["height"]
            assert artwork_signature(left) == artwork_signature(right), (
                "asymmetric footprint, raster or copy", left, right,
            )
            if left["hero"] and left["hero"]["row"] != right["hero"]["row"]:
                assert left["app_rows"] != right["app_rows"], (
                    "asymmetric coordinates with unchanged application layout", left, right,
                )
                origin_changes.append({
                    "height": left["height"],
                    "down_row": left["hero"]["row"],
                    "up_row": right["hero"]["row"],
                    "down_app_rows": left["app_rows"],
                    "up_app_rows": right["app_rows"],
                })
        for sample in (descending[FIRST - RAPID_MIN], descending[FIRST - RAPID_FINAL]):
            assert sample["hero"] and sample["copy"], sample

        for size in [*range(FIRST - 1, RAPID_MIN - 1, -1), *range(RAPID_MIN + 1, RAPID_FINAL + 1)]:
            resize(size)
            drain(.004)
        expected = descending[FIRST - RAPID_FINAL]
        final = None
        for _ in range(20):
            drain(.1)
            try:
                candidate = capture(RAPID_FINAL)
            except AssertionError:
                # A live transition may still contain a partial write.
                continue
            if (artwork_signature(candidate) == artwork_signature(expected)
                    and (candidate["app_rows"] != expected["app_rows"]
                         or candidate["hero"] == expected["hero"])):
                final = candidate
                break
        assert final, ("artwork and copy did not recover after rapid resize", expected)
        raster_sizes = sorted({sample["source_png_pixels"] for sample in ascending if sample["hero"]})
        assert len(raster_sizes) > 1, ("height sweep did not cross a cached raster transition", raster_sizes)
        assert len(set(desc_sizes)) > len(raster_sizes) and len(set(asc_sizes)) > len(raster_sizes), (
            "geometry tracks raster tier instead of available pane height", desc_sizes, asc_sizes,
        )
        first_copy = next(sample for sample in ascending if sample["copy"])
        return {"app": app, "cell_pixels": [CELL_WIDTH, CELL_HEIGHT],
                "descending": descending, "ascending": ascending, "first_copy": first_copy,
                "raster_sizes": raster_sizes, "origin_changes": origin_changes,
                "rapid_final": final}
    finally:
        subprocess.run(prefix + ["kill-server"], env=env, check=True, timeout=5)
        os.close(descriptor)
        os.waitpid(pid, 0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", choices=COPY)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--settle", type=float, default=.45,
                        help="seconds to allow each resized pane to settle")
    args = parser.parse_args()
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    if args.settle <= 0:
        parser.error("settle duration must be positive")
    with tempfile.TemporaryDirectory(prefix="paneskin-height-") as path:
        result = review(Path(path), args.app, args.binary, Path(tmux).resolve(),
                        args.cache, args.settle)
    print(json.dumps(result))
