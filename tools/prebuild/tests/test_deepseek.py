import json

from PIL import Image, ImageDraw

from paneskin_prebuild_data import deepseek


def test_deepseek_recipe_preserves_the_approved_opening_and_handoff(tmp_path, monkeypatch):
    width = 320
    prelude_frames = 28
    curtsy_frames = 108
    idle_frames = 48
    monkeypatch.setattr(deepseek, "SIZES", {"retina": width, "small": 96})

    def master_frame(filename, index):
        image = Image.new("RGBA", (width, width))
        draw = ImageDraw.Draw(image)
        draw.rectangle((53, 21, 266, 294), fill=(60, 80, 150, 128))
        draw.point((160, 100), fill=(index, 170, 210, 255))
        if filename == "steady.mkv":
            draw.point((161, 100), fill=(200, 150, 100, 255))
        elif filename == "shy.mkv":
            draw.point((161, 100), fill=(100, 150, 200, 255))
        return image

    def decode(filename, destination, count):
        for index in range(count):
            master_frame(filename, index).save(destination / f"{index:03d}.png")

    monkeypatch.setattr(deepseek, "_decode_master", decode)
    recipes = {
        profile: deepseek.generate(tmp_path / profile, profile) for profile in deepseek.profiles
    }
    clips = {}
    for profile, recipe in recipes.items():
        for clip in json.loads(recipe.read_text())["clips"]:
            assert clip["id"] not in clips
            clips[clip["id"]] = (profile, clip)
    assert {name for name, (profile, _) in clips.items() if profile == "idle_actions"} == {
        "idle-action",
        "idle-action-shy",
    }
    for name, count in (
        ("intro", prelude_frames + curtsy_frames),
        ("idle", idle_frames),
        ("idle-action", 124),
        ("idle-action-shy", 120),
        ("intro-wave", 152),
    ):
        _, clip = clips[name]
        assert clip["native_fps"] == {"num": 24, "den": 1}
        assert len(clip["durations_us"]) == count
        elapsed = 0
        for frame, duration in enumerate(clip["durations_us"], start=1):
            elapsed += duration
            assert elapsed == (frame * 1_000_000 + 12) // 24
        for variant in clip["variants"]:
            assert len(set(variant["frames"])) == count

    def frame(clip, index, variant="retina"):
        profile, spec = clips[clip]
        paths = next(v["frames"] for v in spec["variants"] if v["id"] == variant)
        with Image.open(tmp_path / profile / paths[index]) as rendered:
            return rendered.copy()

    def lettering(image):
        return image.getchannel("A").crop((0, 300, image.width, image.height))

    first = frame("intro", 0)
    first_alpha = first.getchannel("A")
    assert first.mode == "RGBA"
    assert first.size == (320, 360)
    # The opening starts with a distinct, transparent whale layer.
    left, _, right, _ = first_alpha.getbbox()
    assert right - left >= 0.28 * width
    assert first_alpha.getpixel((160, 100)) == 0
    assert lettering(first).getbbox() is None
    assert frame("intro", 0, "small").size == (96, 108)

    assert lettering(frame("intro", prelude_frames + 24)).getbbox() is None
    partial_left, _, partial_right, _ = lettering(frame("intro", prelude_frames + 34)).getbbox()
    idle = frame("idle", 0)
    settled = lettering(idle)
    left, _, right, _ = settled.getbbox()
    assert left < partial_left < width / 2 < partial_right < right
    assert right - left == round(width * 0.70)

    # After the reveal, the source frames continue in order at their original
    # speed, while the wordmark stays settled across the handoff into the loop.
    for index in (24, curtsy_frames - 1):
        intro = frame("intro", prelude_frames + index)
        assert (
            intro.crop((0, 0, width, 300)).tobytes()
            == master_frame("curtsy.mkv", index).crop((0, 0, width, 300)).tobytes()
        )
    assert lettering(intro).tobytes() == settled.tobytes()
    assert frame("static", 0).tobytes() == idle.tobytes()
    for index in (0, 119):
        shy = frame("idle-action-shy", index)
        assert (
            shy.crop((0, 0, width, 300)).tobytes()
            == master_frame("shy.mkv", index).crop((0, 0, width, 300)).tobytes()
        )
        assert lettering(shy).tobytes() == settled.tobytes()

    presentation = deepseek.ROOT / "brand" / "presentation.json"
    copy_motion = json.loads(presentation.read_text())["copy_motion"]
    assert copy_motion["intro_start_us"] == round(prelude_frames * 1_000_000 / 24) + 2_950_000
    assert copy_motion["intro_end_us"] == sum(clips["intro"][1]["durations_us"])
