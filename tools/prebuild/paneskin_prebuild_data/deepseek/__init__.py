"""Prepare the accepted transparent Whale Girl clips for playback."""

import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

from .. import frame_jobs
from ..stills import static_clip
from . import brand, opening

profiles = ("transparent", "idle_actions")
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


def _save_frame(directory, number, hero):
    # Pillow's RGBA Lanczos path premultiplies the full canvas on every
    # resize. Share that conversion, always sampling the same master.
    premultiplied = hero.convert("RGBa")
    for variant, width in SIZES.items():
        raster = hero
        if width != hero.width:
            size = (width, width * hero.height // hero.width)
            raster = premultiplied.resize(size, Image.Resampling.LANCZOS).convert("RGBA")
        # The 960px tier is near the inline transaction ceiling. Preserve
        # its exact level-9 stream, including for tmux relayouts.
        level = 9 if variant == "retina" else 4
        raster.save(directory / variant / f"{number:03d}.png", compress_level=level)


def _clip(output, clip, filename, count):
    directory = output / clip
    for variant in SIZES:
        (directory / variant).mkdir(parents=True)
    variants = [{"id": variant, "frames": []} for variant in SIZES]
    wordmark = brand.wordmark_for_stage(max(SIZES.values()))
    lead = INTRO_LEAD_FRAMES if clip in ("intro", "intro-wave") else 0
    with frame_jobs() as submit:
        frames = _source_frames(output, clip, filename, count, lead)
        for number, (index, source) in enumerate(frames):
            lettering_time = None
            if lead:
                source = opening.character_frame(source, number / FPS)
                lettering_time = index / FPS - (2.25 if clip == "intro-wave" else 0)
            hero = brand.welcome_frame(source, wordmark, lettering_time)
            submit(_save_frame, directory, number, hero)
            for variant in variants:
                variant["frames"].append(f"{clip}/{variant['id']}/{number:03d}.png")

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
    # The optional idle actions have their own bounded pack, preserving all
    # five resolution tiers. Both packs are prepared in one theme build.
    if profile == "idle_actions":
        clips = [
            _clip(output, "idle-action", "turn.mkv", 124),
            _clip(output, "idle-action-shy", "shy.mkv", 120),
        ]
    else:
        clips = _base_clips(output)
    recipe = output / "recipe.json"
    recipe.write_text(json.dumps({"clips": clips}))
    return recipe


def _base_clips(output):
    intro, idle = (_clip(output, *master) for master in MASTERS)
    wave = _clip(output, "intro-wave", "wave.mkv", 124)
    static = static_clip("static", [(v["id"], v["frames"][0]) for v in idle["variants"]])
    return [intro, wave, idle, static, *brand.clips(output)]
