"""Explicit Huawei PNG source generation; never used by the Rust runtime."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

from PIL import Image, __version__ as PILLOW_VERSION

from .render import Renderer, material

ROOT = Path(__file__).resolve().parent
HERO_ASPECT = (10, 9)
RETINA_REFERENCE = (1218, 1120)
retina_scale = max(
    (extent + unit - 1) // unit for extent, unit in zip(RETINA_REFERENCE, HERO_ASPECT)
)
VARIANTS = (
    ("small", 320, 288),
    ("large", 640, 576),
    ("retina", *(unit * retina_scale for unit in HERO_ASPECT)),
)

# 8×16 samples per reference cell. The 2×1 and 9×3 target boxes contain
# square artwork occupying 2×1 and 6×3 reference cells, respectively.
BADGE_VARIANTS = (("small", 16, 16), ("large", 72, 48))
TMUX_BADGE_VARIANTS = (("small", 28, 28), ("large", 144, 96))


def title_clips(output, presentation, scheme):
    source = ROOT / "source"
    masks = json.loads((source / "title-masks.json").read_text(encoding="utf-8"))["masks"]
    palette = presentation["colours"][scheme]
    for name, title in masks.items():
        app = title["app"]
        label = presentation["locales"][title["locale"]][app]["header"]
        if title["text"] != label:
            raise ValueError("Huawei title mask differs from the authored header")
        cells = {"claude": 11, "codex": 12}[app]
        size = (14 * cells, 32)
        with Image.open(source / title["asset"]) as mask:
            if mask.mode != "L" or mask.size != size or mask.getbbox() is None:
                raise ValueError("invalid Huawei title mask")
            image = Image.new("RGB", size, tuple(palette["bg"]))
            image.paste(tuple(palette["ink"]), (0, 0, *size), mask)
        relative = f"{name}.png"
        image.save(output / relative, compress_level=9)
        yield {
            "id": name,
            "native_fps": {"num": 1, "den": 1},
            "durations_us": [1_000_000],
            "variants": [{"id": "native", "frames": [relative]}],
        }


def schedule(duration_us, fps):
    """Exact integer microsecond intervals, including the final partial interval."""
    starts = [i * 1_000_000 // fps for i in range((duration_us * fps + 999_999) // 1_000_000)]
    return [(start, end - start) for start, end in zip(starts, starts[1:] + [duration_us])]


def generate(output: Path, *, scheme="dark", layout="full", frame_compression=9):
    if scheme not in {"dark", "light"} or layout not in {"full", "mark"}:
        raise ValueError("unsupported palette or layout")
    # A new destination prevents accidental overwrites of authored or cached files.
    # On error it remains an incomplete source tree, without a recipe commit marker.
    output.mkdir(parents=False, exist_ok=False)
    source_paths = [
        ROOT / "build.py",
        ROOT / "render.py",
        *sorted((ROOT / "source").glob("*")),
    ]
    hashes = {
        str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in source_paths
    }
    intro = schedule(2_950_000, 60)
    idle = schedule(2_000_000, 30)
    clips = [
        {
            "id": "intro",
            "native_fps": {"num": 60, "den": 1},
            "durations_us": [duration for _, duration in intro] + [8_000_000],
            "variants": [],
        },
        {
            "id": "idle",
            "native_fps": {"num": 30, "den": 1},
            "durations_us": [duration for _, duration in idle] + [6_000_000],
            "variants": [],
        },
        {
            "id": "static",
            "native_fps": {"num": 1, "den": 1},
            "durations_us": [1_000_000],
            "variants": [],
        },
    ]
    for identity, width, height in VARIANTS:
        renderer = Renderer(
            width,
            height,
            scheme,
            wordmark=layout == "full",
            columns=87 if identity == "retina" else 44,
        )
        folder = output / identity
        folder.mkdir()
        renderer.settled().save(folder / "settled.png", compress_level=frame_compression)
        for clip, times, draw in [
            (clips[0], intro, renderer.render_intro),
            (clips[1], idle, renderer.render_idle),
        ]:
            frames = []
            for index, (time_us, _) in enumerate(times):
                name = f"{identity}/{clip['id']}-{index:04d}.png"
                draw(time_us).save(output / name, compress_level=frame_compression)
                frames.append(name)
            frames.append(f"{identity}/settled.png")
            clip["variants"].append({"id": identity, "frames": frames})
        clips[2]["variants"].append({"id": identity, "frames": [f"{identity}/settled.png"]})
    presentation = json.loads((ROOT / "source" / "presentation.json").read_text(encoding="utf-8"))
    background = presentation["colours"][scheme]["bg"]
    badge_variants = []
    for identity, width, height in BADGE_VARIANTS:
        relative = f"{identity}/badge.png"
        source = material(ROOT / "source" / "badge-master.png", (height, height), (height, height))
        opaque = Image.new("RGB", (width, height), tuple(background))
        opaque.paste(source, ((width - height) // 2, 0), source.getchannel("A"))
        opaque.save(output / relative, compress_level=9)
        badge_variants.append({"id": identity, "frames": [relative]})
    clips.append(
        {
            "id": "badge",
            "native_fps": {"num": 1, "den": 1},
            "durations_us": [1_000_000],
            "variants": badge_variants,
        }
    )
    tmux_badge = []
    with Image.open(ROOT / "source" / "badge-master.png") as master:
        source = master.convert("RGBA")
        for identity, width, height in TMUX_BADGE_VARIANTS:
            # Preserve individual petal gaps at the common two-cell size.
            # tmux placeholders expose the terminal background through alpha.
            flower = source.resize((height, height), Image.Resampling.LANCZOS)
            canvas = Image.new("RGBA", (width, height))
            canvas.paste(flower, ((width - height) // 2, 0))
            relative = f"{identity}/badge-tmux.png"
            canvas.save(output / relative, compress_level=9)
            tmux_badge.append({"id": identity, "frames": [relative]})
    clips.append(
        {
            "id": "badge-tmux",
            "native_fps": {"num": 1, "den": 1},
            "durations_us": [1_000_000],
            "variants": tmux_badge,
        }
    )
    clips.extend(title_clips(output, presentation, scheme))
    if any(
        hashlib.sha256((ROOT / name).read_bytes()).hexdigest() != digest
        for name, digest in hashes.items()
    ):
        raise RuntimeError("Huawei source changed during generation; discard incomplete output")
    (output / "build-info.json").write_text(
        json.dumps(
            {
                "source_sha256": hashes,
                "pillow": PILLOW_VERSION,
                "scheme": scheme,
                "layout": layout,
                "visual_intro_us": 2_950_000,
                "initial_settled_hold_us": 8_000_000,
                "note": "intro clip includes the initial quiet hold; idle starts with the light pass",
            },
            indent=2,
        )
        + "\n"
    )
    (output / "recipe.json").write_text(json.dumps({"clips": clips}, indent=2) + "\n")
    return output / "recipe.json"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="new source directory (parent must exist)",
    )
    parser.add_argument("--scheme", choices=["dark", "light"], default="dark")
    parser.add_argument("--layout", choices=["full", "mark"], default="full")
    args = parser.parse_args()
    try:
        recipe = generate(args.output, scheme=args.scheme, layout=args.layout)
    except (OSError, ValueError, RuntimeError) as error:
        parser.exit(1, f"Huawei generation failed: {error}\n")
    print(
        json.dumps(
            {
                "recipe": str(recipe.resolve()),
                "scheme": args.scheme,
                "layout": args.layout,
            }
        )
    )


if __name__ == "__main__":
    main()
