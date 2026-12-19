"""Frame timing and non-overwrite contracts of the author-time generator."""

import itertools

import pytest

from paneskin_prebuild_data.huawei import build


def test_hero_tiers_cover_their_reference_dimensions_at_one_aspect():
    assert build.VARIANTS == (
        ("small", 320, 288),
        ("large", 640, 576),
        ("retina", 1250, 1125),
    )
    for _, width, height in build.VARIANTS:
        assert width * build.HERO_ASPECT[1] == height * build.HERO_ASPECT[0]
    _, width, height = build.VARIANTS[-1]
    assert width >= build.RETINA_REFERENCE[0] and height >= build.RETINA_REFERENCE[1]
    assert height - build.HERO_ASPECT[1] < build.RETINA_REFERENCE[1]


@pytest.mark.parametrize(
    "duration,fps,count", [(2_950_000, 60, 177), (2_000_000, 30, 60)]
)
def test_sample_intervals_exactly_cover_motion(duration, fps, count):
    intervals = build.schedule(duration, fps)
    assert len(intervals) == count
    assert intervals[0][0] == 0
    assert sum(length for _, length in intervals) == duration
    for i, (start, length) in enumerate(intervals):
        assert length > 0
        assert 0 <= i * 1_000_000 - start * fps < fps
        if i + 1 < len(intervals):
            assert start + length == intervals[i + 1][0]
        else:
            assert start + length == duration


def test_generation_never_overwrites_existing_directory(tmp_path):
    target = tmp_path / "authored"
    target.mkdir()
    sentinel = target / "recipe.json"
    sentinel.write_bytes(b"keep authored source")
    with pytest.raises(FileExistsError):
        build.generate(target)
    assert sentinel.read_bytes() == b"keep authored source"
    assert list(target.iterdir()) == [sentinel]


def test_badge_is_a_separate_static_clip_preserving_master(tmp_path, monkeypatch):
    import json

    from PIL import Image

    # Build a short hero fixture while exercising the real badge source.
    class FixtureRenderer:
        def __init__(self, width, height, _scheme, *, wordmark, columns):
            self.size = width, height

        def settled(self):
            return Image.new("RGBA", self.size)

        def render_intro(self, _time):
            return self.settled()

        render_idle = render_intro

    monkeypatch.setattr(build, "Renderer", FixtureRenderer)
    monkeypatch.setattr(build, "schedule", lambda duration, _fps: [(0, duration)])
    output = tmp_path / "generated"
    recipe = json.loads(
        build.generate(output, scheme="light", layout="mark").read_text()
    )
    clips = {clip["id"]: clip for clip in recipe["clips"]}
    badge = clips.pop("badge")
    tmux_badge = clips.pop("badge-tmux")
    for clip in [badge, tmux_badge]:
        assert clip["durations_us"] == [1_000_000]
        assert clip["native_fps"] == {"num": 1, "den": 1}
    hero_frames = {
        frame
        for clip in clips.values()
        for variant in clip["variants"]
        for frame in variant["frames"]
    }

    assert {variant["id"] for variant in badge["variants"]} == {"small", "large"}
    for variant in badge["variants"]:
        (frame,) = variant["frames"]
        assert frame not in hero_frames
        with Image.open(output / frame) as image:
            size = {"small": (16, 16), "large": (72, 48)}[variant["id"]]
            assert image.size == size
            assert image.mode == "RGB"
            assert image.getpixel((0, 0)) == (250, 250, 250)
            assert any(
                red > green and red > blue
                for red, green, blue in image.get_flattened_data()
            )

    assert {variant["id"] for variant in tmux_badge["variants"]} == {"small", "large"}
    for variant in tmux_badge["variants"]:
        (frame,) = variant["frames"]
        assert frame not in hero_frames
        with Image.open(output / frame) as image:
            size = {"small": (28, 28), "large": (144, 96)}[variant["id"]]
            assert image.size == size
            assert image.mode == "RGBA"
            alpha = image.getchannel("A")
            assert alpha.getextrema() == (0, 255)
            assert len(set(alpha.tobytes())) > 16
            assert alpha.getpixel((0, 0)) == 0
            if variant["id"] == "small":
                legacy = (
                    build.material(
                        build.ROOT / "source" / "badge-master.png", (16, 16), (16, 16)
                    )
                    .resize((28, 28), Image.Resampling.BILINEAR)
                    .getchannel("A")
                )

                # A 28×32 box aspect-fits the square at 28×28. The old low-
                # density coverage joined these petals into a single run.
                def coverage_runs(sample):
                    values = (sample.getpixel((x, 16)) >= 128 for x in range(28))
                    return sum(covered for covered, _ in itertools.groupby(values))

                assert coverage_runs(legacy) == 1
                assert coverage_runs(alpha) >= 5


def test_switching_rasters_preserves_contain_geometry():
    from fractions import Fraction

    def contain(variant, bounds):
        _, width, height = variant
        scale = min(Fraction(bounds[0], width), Fraction(bounds[1], height))
        return width * scale, height * scale

    for bounds in itertools.product([320, 641, 1218], [288, 577, 1120]):
        sizes = {contain(variant, bounds) for variant in build.VARIANTS}
        assert len(sizes) == 1, (bounds, sizes)
