"""Prepare the accepted transparent Whale Girl clips for playback."""

import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

from . import brand, opening

profiles = ("transparent",)
ROOT = Path(__file__).parent
SIZES = {"original": 1440, "retina": 960, "native": 720, "medium": 320, "small": 96}
FPS = 24
INTRO_LEAD_FRAMES = 28
MASTERS = (("intro", "curtsy.mkv", 108), ("idle", "steady.mkv", 48))


def _decode_master(filename, destination, count):
    # One extra frame catches a mismatched master and bounds staging work.
    try:
        subprocess.run(
            [
                "ffmpeg",
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-i",
                str(ROOT / filename),
                "-map",
                "0:v:0",
                "-an",
                "-pix_fmt",
                "rgba",
                "-fps_mode",
                "passthrough",
                "-frames:v",
                str(count + 1),
                "-start_number",
                "0",
                "-compression_level",
                "3",
                str(destination / "%03d.png"),
            ],
            check=True,
        )
    except FileNotFoundError as error:
        raise RuntimeError("install FFmpeg to build the DeepSeek theme") from error
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"failed to decode the bundled DeepSeek master {filename}") from error


def _source_frames(output, clip, filename, count, lead):
    # Released on each clip, independently of when the composed PNGs are packed.
    with TemporaryDirectory(dir=output) as scratch:
        directory = Path(scratch)
        _decode_master(filename, directory, count)
        frames = sorted(directory.glob("*.png"))
        if len(frames) != count:
            raise ValueError(f"unexpected DeepSeek {clip} frame count")
        for index, frame in enumerate(frames):
            with Image.open(frame) as source:
                if source.mode != "RGBA" or source.size != (max(SIZES.values()),) * 2:
                    raise ValueError(f"unexpected DeepSeek {clip} master dimensions or format")
                if source.getchannel("A").getextrema() != (0, 255):
                    raise ValueError(f"missing or incomplete alpha channel in DeepSeek {clip}")
                # The whale swims in front of the first pose; the curtsy then runs at 24 fps.
                for _ in range(lead + 1 if index == 0 else 1):
                    yield index, source


def _clip(output, clip, filename, count):
    directory = output / clip
    for variant in SIZES:
        (directory / variant).mkdir(parents=True)
    variants = [{"id": variant, "frames": []} for variant in SIZES]
    wordmark = brand.wordmark_for_stage(max(SIZES.values()))
    lead = INTRO_LEAD_FRAMES if clip == "intro" else 0
    for number, (index, source) in enumerate(_source_frames(output, clip, filename, count, lead)):
        if clip == "intro":
            source = opening.character_frame(source, number / FPS)
        hero = brand.welcome_frame(source, wordmark, index / FPS if clip == "intro" else None)
        for variant in variants:
            width = SIZES[variant["id"]]
            path = directory / variant["id"] / f"{number:03d}.png"
            raster = hero
            if width != hero.width:
                # Filter the complete RGBA composition in premultiplied space.
                raster = hero.resize(
                    (width, width * hero.height // hero.width), Image.Resampling.LANCZOS
                )
            raster.save(path, compress_level=3)
            variant["frames"].append(str(path.relative_to(output)))

    def boundary(frame):
        return (frame * 1_000_000 + FPS // 2) // FPS

    return {
        "id": clip,
        "native_fps": {"num": FPS, "den": 1},
        "durations_us": [boundary(i + 1) - boundary(i) for i in range(count + lead)],
        "variants": variants,
    }


def generate(output, profile):
    if profile not in profiles:
        raise ValueError("unknown DeepSeek profile")
    output.mkdir()
    intro, idle = (_clip(output, *master) for master in MASTERS)
    static = {
        "id": "static",
        "native_fps": {"num": 1, "den": 1},
        "durations_us": [1_000_000],
        "variants": [
            {"id": variant["id"], "frames": variant["frames"][:1]} for variant in idle["variants"]
        ],
    }
    recipe = output / "recipe.json"
    recipe.write_text(json.dumps({"clips": [intro, idle, static, *brand.clips(output)]}))
    return recipe
