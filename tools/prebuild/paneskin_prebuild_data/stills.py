"""Shared raster sizes and single-frame recipes for the built-in themes."""

# Direct badges use 8×16 samples per reference cell. The larger tmux
# variants preserve detail when scaled into terminal placeholders.
BADGE_VARIANTS = (("small", 16, 16), ("large", 72, 48))
TMUX_BADGE_VARIANTS = (("small", 28, 28), ("large", 144, 96))
TITLE_SIZES = {"claude": (154, 32), "codex": (168, 32)}


def static_clip(name: str, frames: list[tuple[str, str]]) -> dict:
    return {
        "id": name,
        "native_fps": {"num": 1, "den": 1},
        "durations_us": [1_000_000],
        "variants": [{"id": identity, "frames": [path]} for identity, path in frames],
    }
