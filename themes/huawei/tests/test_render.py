"""Keyframes derived from the archived Huawei motion and presentation."""

import json

from PIL import Image, ImageOps, ImageChops
import pytest

from paneskin_prebuild_data.huawei import build, render


def same_pixels(a, b):
    return a.mode == b.mode and a.size == b.size and a.tobytes() == b.tobytes()


@pytest.fixture(scope="module")
def dark():
    return render.Renderer(320, 288)


def test_intro_cursor_and_bloom(dark):
    start = dark.render_intro(0)
    assert start.getbbox() is not None
    assert (215, 23, 24, 255) in start.get_flattened_data()
    assert same_pixels(start, dark.render_intro(100_000))
    assert dark.render_intro(150_000).getbbox() is None
    assert same_pixels(start, dark.render_intro(250_000))

    bloom = dark.render_intro(950_000)
    assert bloom.mode == "RGBA"
    assert bloom.getbbox() is not None
    assert (
        bloom.getchannel("A").histogram()[255] > start.getchannel("A").histogram()[255]
    )
    assert not same_pixels(bloom, dark.settled())


def test_settled_joins_intro_and_idle(dark):
    settled = dark.settled()
    assert same_pixels(settled, dark.render_intro(2_950_000))
    assert same_pixels(settled, dark.render_intro(2_900_000))
    assert same_pixels(settled, dark.render_idle(0))
    sweeping = dark.render_idle(1_000_000)
    assert not same_pixels(settled, sweeping)
    assert (
        ImageChops.difference(
            settled.getchannel("A"), sweeping.getchannel("A")
        ).getbbox()
        is None
    )
    assert same_pixels(settled, dark.render_idle(6_000_000))


def test_glyph_only_wordmark_frames_do_not_rescan_the_artwork(dark, monkeypatch):
    def unexpected_crop(*args):
        pytest.fail("a glyph-only sample cropped the wordmark")

    monkeypatch.setattr(dark.word, "crop", unexpected_crop)
    assert dark.word_decode(1.1).getbbox() is not None
    assert dark.word_decode(0, ambient=True).getbbox() is not None


def test_motion_is_repeatable_when_sampling_out_of_order():
    forward = render.Renderer(320, 288)
    backward = render.Renderer(320, 288)
    times = (520_000, 970_000, 1_440_000, 2_300_000)
    expected = {t: forward.render_intro(t) for t in times}
    for t in reversed(times):
        assert same_pixels(expected[t], backward.render_intro(t))


def test_returned_frames_are_isolated_from_later_samples():
    reference = render.Renderer(320, 288)
    renderer = render.Renderer(320, 288)
    samples = (
        ("render_idle", 1_000_000),
        ("render_intro", 600_000),
        ("render_idle", 6_000_000),
        ("render_intro", 2_950_000),
        ("render_idle", 100_000),
    )
    for name, time_us in samples:
        frame = getattr(renderer, name)(time_us)
        assert same_pixels(frame, getattr(reference, name)(time_us))
        frame.paste((1, 2, 3, 255), (0, 0, *frame.size))
        assert same_pixels(renderer.settled(), reference.settled())
        assert same_pixels(
            getattr(renderer, name)(time_us), getattr(reference, name)(time_us)
        )


def test_resolutions_preserve_composition_and_palette(dark):
    low = dark.settled()
    large = render.Renderer(640, 576).settled()
    light = render.Renderer(320, 288, scheme="light").settled()
    assert low.size == (320, 288)
    assert large.size == (640, 576)
    assert all(abs(2 * a - b) <= 8 for a, b in zip(low.getbbox(), large.getbbox()))
    assert (
        ImageChops.difference(low.getchannel("A"), light.getchannel("A")).getbbox()
        is None
    )
    palettes = json.loads((render.SOURCE / "presentation.json").read_text())["colours"]
    assert tuple(palettes["dark"]["ink"]) + (255,) in low.get_flattened_data()
    assert tuple(palettes["light"]["ink"]) + (255,) in light.get_flattened_data()
    assert not same_pixels(low, light)


def test_projected_retina_framing_matches_the_large_variant():
    # Project into the same display pixels. The original narrower retina
    # canvas shifted these contours at the tier boundary.
    _, width, height = build.VARIANTS[2]
    large = render.Renderer(640, 576)
    retina = render.Renderer(width, height, columns=87)

    def projected_mask(frame):
        target = (640, 576)
        projected = ImageOps.contain(frame, target, Image.Resampling.BILINEAR)
        canvas = Image.new("RGBA", target)
        canvas.paste(projected, ((target[0] - projected.width) // 2, 0))
        return canvas.getchannel("A").point(lambda alpha: 255 if alpha >= 128 else 0)

    a, b = (projected_mask(renderer.settled()) for renderer in (large, retina))
    assert all(abs(a.getbbox()[edge] - b.getbbox()[edge]) <= 2 for edge in (0, 2))
    intersection = ImageChops.darker(a, b).histogram()[255]
    union = ImageChops.lighter(a, b).histogram()[255]
    assert intersection / union >= 0.9

    a, b = (projected_mask(renderer.render_intro(0)) for renderer in (large, retina))
    assert same_pixels(a, b)


def test_optional_wordmark_leaves_flower():
    renderer = render.Renderer(320, 288, wordmark=False)
    flower = renderer.settled()
    assert flower.getbbox() is not None
    ink = (238, 233, 228, 255)
    assert ink not in flower.get_flattened_data()
    sweeping = renderer.render_idle(1_000_000)
    assert not same_pixels(flower, sweeping)
    assert (
        ImageChops.difference(
            flower.getchannel("A"), sweeping.getchannel("A")
        ).getbbox()
        is None
    )
