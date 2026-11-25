"""Frame timing and non-overwrite contracts of the author-time generator."""

import pytest

from paneskin_prebuild_data.huawei import build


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
        def __init__(self, width, height, _scheme, *, wordmark):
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
    assert badge["durations_us"] == [1_000_000]
    assert badge["native_fps"] == {"num": 1, "den": 1}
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
            size = {"small": 16, "large": 48}[variant["id"]]
            assert image.size == (size, size)
            assert image.mode == "RGBA"
            assert set(image.getchannel("A").tobytes()) == {0, 255}
            colors = {
                (red, green, blue)
                for red, green, blue, alpha in image.get_flattened_data()
                if alpha == 255
            }
            assert len(colors) > 10
            assert all(red > green and red > blue for red, green, blue in colors)
