"""Regression checks for built-in frame encoding and full pack verification."""

import hashlib
import io
import json
import os
import random
import zlib

from PIL import Image, PngImagePlugin
import pytest

import paneskin_prebuild as cache
from paneskin_prebuild_data import deepseek
from paneskin_prebuild_data.stills import static_clip


def png(image, **options):
    output = io.BytesIO()
    image.save(output, format="PNG", **options)
    return output.getvalue()


def test_only_clean_builtin_frames_avoid_reencoding(tmp_path, monkeypatch):
    source = tmp_path.resolve() / "source"
    source.mkdir()
    image = Image.new("RGBA", (64, 64), (50, 80, 90, 0))
    raw = png(image, compress_level=4)
    (source / "still.png").write_bytes(raw)
    recipe = source / "recipe.json"
    recipe.write_text(json.dumps({"clips": [static_clip("still", [("one", "still.png")])]}))
    store = source.parent / "store"
    with monkeypatch.context() as patch:
        patch.setattr(Image.Image, "save", lambda *a, **k: pytest.fail("unexpected encoding"))
        result = cache.build(recipe, store, _builtin=True)
        assert cache.build(recipe, store, _builtin=True)["reused"]
        assert cache.check(store, build_key=result["build_key"])["checked"]
    assert (store / "objects" / result["artifact_id"] / "frames.bin").read_bytes() == raw

    metadata = PngImagePlugin.PngInfo()
    metadata.add_text("note", "remove this")
    expected = png(image, compress_level=9)
    assert raw != expected
    assert cache._png(raw)[0] == expected
    assert cache._png(png(image, pnginfo=metadata), builtin=True)[0] == expected
    assert cache._png(png(image.convert("RGB")), builtin=True)[0] == png(
        image.convert("RGB").convert("RGBA"), compress_level=9
    )
    uncompressed = png(image, compress_level=0)
    monkeypatch.setattr(cache, "MAX_FRAME", len(expected))
    assert cache._png(uncompressed, builtin=True)[0] == expected
    monkeypatch.setattr(cache, "MAX_FRAME", len(expected) - 1)
    with pytest.raises(cache.BuildError) as error:
        cache._png(uncompressed, builtin=True)
    assert error.value.code == "PNG_BUDGET"


def test_ready_frame_still_needs_all_crcs_and_decodable_pixels():
    raw = png(Image.new("RGBA", (8, 8)))
    offset = 8
    while offset < len(raw):
        end = offset + 12 + int.from_bytes(raw[offset : offset + 4], "big")
        bad = bytearray(raw)
        bad[end - 1] ^= 1
        with pytest.raises(cache.BuildError) as error:
            cache._png(bytes(bad), builtin=True)
        assert error.value.code == "PNG_CRC"
        if raw[offset + 4 : offset + 8] == b"IDAT":
            bad[offset + 8] = 0  # invalid zlib header with a valid chunk CRC
            bad[end - 4 : end] = zlib.crc32(bad[offset + 4 : end - 4]).to_bytes(4, "big")
            with pytest.raises(cache.BuildError) as error:
                cache._png(bytes(bad), builtin=True)
            assert error.value.code == "PNG_DECODE"
        offset = end


def test_one_pass_checks_physical_order_and_unused_pixels(tmp_path, monkeypatch):
    # The last blob in physical order is unreferenced. Its worker must finish
    # even if both hashes are correct and all referenced pixels are valid.
    rng = random.Random(73)
    size = (256, 256)
    frames = [png(Image.frombytes("RGBA", size, rng.randbytes(256**2 * 4))) for _ in range(5)]
    source = tmp_path.resolve() / "source"
    source.mkdir()
    for i, data in enumerate(frames):
        (source / f"{i}.png").write_bytes(data)
    recipe = source / "recipe.json"
    clip = static_clip("still", [(f"v{i}", f"{i}.png") for i in range(len(frames))])
    recipe.write_text(json.dumps({"clips": [clip]}))
    store = source.parent / "store"
    result = cache.build(recipe, store, _builtin=True)
    obj = store / "objects" / result["artifact_id"]
    manifest = json.loads((obj / "manifest.json").read_bytes())
    manifest["blobs"].reverse()
    for variant in manifest["clips"][0]["variants"]:
        variant["frame_blob_indices"] = [1]

    def check():
        raw = cache._json_bytes(manifest)
        (tmp_path / "manifest").write_bytes(raw)
        with (tmp_path / "manifest").open("rb") as index, (tmp_path / "pack").open("rb") as pack:
            artifact = hashlib.sha256(raw).hexdigest()
            cache._check_opened(artifact, index.fileno(), pack.fileno(), None)

    offsets = []
    original = os.pread

    def short_read(fd, size, offset):
        offsets.append(offset)
        return original(fd, min(size, 8192), offset)

    monkeypatch.setattr(os, "pread", short_read)
    data = bytearray(b"".join(frames))
    (tmp_path / "pack").write_bytes(data)
    check()
    assert offsets == sorted(set(offsets))
    data[-1] ^= 1
    (tmp_path / "pack").write_bytes(data)
    manifest["pack"]["sha256"] = hashlib.sha256(data).hexdigest()
    with pytest.raises(cache.BuildError) as error:
        check()
    assert error.value.code == "FRAME_HASH"
    last = manifest["blobs"][0]
    last["sha256"] = hashlib.sha256(data[last["offset"] :]).hexdigest()
    with pytest.raises(cache.BuildError) as error:
        check()
    assert error.value.code == "PNG_CRC"


def test_deepseek_resizes_from_full_rgba_and_preserves_inline_tier(tmp_path, monkeypatch):
    monkeypatch.setattr(deepseek, "SIZES", {"original": 144, "retina": 96, "small": 32})
    hero = Image.frombytes("RGBA", (144, 162), random.Random(29).randbytes(144 * 162 * 4))
    for name in deepseek.SIZES:
        (tmp_path / name).mkdir()
    deepseek._save_frame(tmp_path, 1, hero)
    for name, width in deepseek.SIZES.items():
        expected = hero.resize((width, width * 9 // 8), Image.Resampling.LANCZOS)
        path = tmp_path / name / "001.png"
        with Image.open(path) as actual:
            assert actual.tobytes() == expected.tobytes()
        if name == "retina":
            assert path.read_bytes() == png(expected, compress_level=9)


def test_failed_encoder_cannot_finish_a_recipe(tmp_path, monkeypatch):
    monkeypatch.setattr(deepseek, "SIZES", {"original": 64})

    def sources(output, clip, filename, count, lead):
        for i in range(count):
            yield i, Image.new("RGBA", (64, 64))

    def fail_last(directory, number, hero):
        if number == 123:
            raise OSError("failed final frame")

    monkeypatch.setattr(deepseek, "_source_frames", sources)
    monkeypatch.setattr(deepseek, "_save_frame", fail_last)
    destination = tmp_path / "actions"
    with pytest.raises(OSError, match="failed final frame"):
        deepseek.generate(destination, "idle_actions")
    assert not (destination / "recipe.json").exists()
