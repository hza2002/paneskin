"""Built-in cache publication and reuse with tiny generated PNG sources."""

from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
from itertools import permutations
import json
import os
from pathlib import Path
from threading import Barrier
from typing import NamedTuple, Callable
import uuid

from PIL import Image
import pytest

import paneskin_builtin as builtin
import paneskin_prebuild as prebuild
from paneskin_prebuild_data.huawei import build as huawei


class FixtureTheme(NamedTuple):
    profiles: tuple[str, ...]
    generate: Callable


@pytest.fixture
def workspace(tmp_path, monkeypatch):
    cache = tmp_path.resolve() / "cache"
    calls = []
    stamp = ["a" * 64]
    toolchain = ["b" * 64]

    def tiny(output, profile):
        scheme, layout = profile.split("_")
        calls.append((scheme, layout))
        output.mkdir()
        Image.new("RGBA", (4, 4), (255, 0, 0, 255)).save(output / "frame.png")
        recipe = output / "recipe.json"
        recipe.write_text(
            json.dumps(
                {
                    "clips": [
                        {
                            "id": "static",
                            "native_fps": {"num": 1, "den": 1},
                            "durations_us": [1_000_000],
                            "variants": [{"id": "small", "frames": ["frame.png"]}],
                        }
                    ]
                }
            )
        )
        (output / "profile").write_text(f"{scheme}_{layout}")
        return recipe

    monkeypatch.setitem(
        builtin.BUILTINS, "huawei", FixtureTheme(builtin.BUILTINS["huawei"].profiles, tiny)
    )
    monkeypatch.setattr(builtin, "source_stamp", lambda name: stamp[0])
    monkeypatch.setattr(builtin, "_toolchain_fingerprint", lambda: toolchain[0])
    return cache, calls, stamp, toolchain


def test_installed_source_stamp_matches_canonical_encoding():
    root = Path(builtin.__file__).resolve().parent
    listing = (root / "paneskin_prebuild_data/huawei-inputs.txt").read_bytes()
    fields = [b"format", b"paneskin-builtin-source-v1", b"source-list", listing]
    for name in listing.splitlines():
        fields.extend([b"path", name, b"content", (root / os.fsdecode(name)).read_bytes()])
    expected = hashlib.sha256(b"".join(len(v).to_bytes(8, "big") + v for v in fields))
    assert builtin.source_stamp("huawei") == expected.hexdigest()


@pytest.mark.parametrize("name", ["huawei", "deepseek"])
def test_shared_still_recipes_are_part_of_each_source_stamp(name):
    data = Path(builtin.__file__).resolve().parent / "paneskin_prebuild_data"
    inputs = (data / f"{name}-inputs.txt").read_text().splitlines()
    assert "paneskin_prebuild_data/stills.py" in inputs


@pytest.mark.parametrize("scheme", ["dark", "light"])
def test_huawei_title_masks_are_opaque_and_fit_the_authored_targets(tmp_path, scheme):
    source = huawei.ROOT / "source"
    presentation = json.loads((source / "presentation.json").read_text(encoding="utf-8"))
    clips = {clip["id"]: clip for clip in huawei.title_clips(tmp_path, presentation, scheme)}
    assert set(clips) == {
        f"title-{app}-{locale}" for app in ("claude", "codex") for locale in ("hant", "hans")
    }
    for app, width in [("claude", 154), ("codex", 168)]:
        faces = []
        for locale in ("hant", "hans"):
            variants = clips[f"title-{app}-{locale}"]["variants"]
            assert len(variants) == 1 and variants[0]["id"] == "native"
            with Image.open(tmp_path / variants[0]["frames"][0]) as rendered:
                assert rendered.mode == "RGB" and rendered.size == (width, 32)
                assert rendered.getpixel((0, 0)) == tuple(presentation["colours"][scheme]["bg"])
                assert len(rendered.getcolors()) > 1
                faces.append(rendered.tobytes())
        assert faces[0] != faces[1]


def test_matching_selection_verifies_and_skips_generation(workspace, monkeypatch):
    cache, calls, stamp, _ = workspace
    first = builtin.build_builtin("huawei", cache, expected_stamp=stamp[0])
    assert not first["reused"]
    assert len(calls) == 4
    assert set(first["profiles"]) == {"dark_full", "dark_mark", "light_full", "light_mark"}

    def forbidden(*args, **kwargs):
        pytest.fail("warm build generated frames")

    monkeypatch.setitem(
        builtin.BUILTINS, "huawei", FixtureTheme(builtin.BUILTINS["huawei"].profiles, forbidden)
    )
    assert builtin.build_builtin("huawei", cache, expected_stamp=stamp[0]) == {
        **first,
        "reused": True,
    }


@pytest.mark.parametrize("index", [2, 3])
def test_source_or_toolchain_change_rebuilds(workspace, index):
    cache, calls, *_ = workspace
    before = builtin.build_builtin("huawei", cache)
    workspace[index][0] = "c" * 64
    after = builtin.build_builtin("huawei", cache)
    assert len(calls) == 8
    assert not after["reused"]
    assert after != before


def test_mismatch_refuses_before_cache_creation(workspace):
    cache, calls, *_ = workspace
    with pytest.raises(prebuild.BuildError, match="does not match PaneSkin") as error:
        builtin.build_builtin("huawei", cache, expected_stamp="f" * 64)
    assert error.value.code == "THEME_SOURCE_MISMATCH"
    assert not cache.exists()
    assert calls == []


def test_second_profile_failure_preserves_selection(workspace, monkeypatch):
    cache, _, stamp, _ = workspace
    builtin.build_builtin("huawei", cache)
    selection = cache / "themes/huawei.json"
    before = selection.read_bytes()
    original = builtin.BUILTINS["huawei"].generate
    stamp[0] = "f" * 64

    def fail_second(output, profile):
        if profile == "dark_mark":
            raise OSError("generator failure")
        return original(output, profile)

    monkeypatch.setitem(
        builtin.BUILTINS,
        "huawei",
        FixtureTheme(builtin.BUILTINS["huawei"].profiles, fail_second),
    )
    with pytest.raises(OSError, match="generator failure"):
        builtin.build_builtin("huawei", cache)
    assert selection.read_bytes() == before


def test_corrupt_selection_and_ref_can_be_repaired(workspace):
    cache, calls, *_ = workspace
    first = builtin.build_builtin("huawei", cache)
    path = cache / "themes/huawei.json"
    path.write_bytes(b"broken")
    assert not builtin.build_builtin("huawei", cache)["reused"]
    ref = cache / "refs" / (first["profiles"]["light_full"] + ".json")
    ref.write_bytes(b"broken")
    rebuilt = builtin.build_builtin("huawei", cache)
    assert not rebuilt["reused"]
    assert rebuilt["profiles"] == first["profiles"]
    assert len(calls) == 12
    assert builtin.build_builtin("huawei", cache)["reused"]


@pytest.mark.parametrize("target", ["themes/huawei.json", "locks/theme-huawei.lock"])
def test_refuses_symlink_without_touching_target(workspace, target):
    cache, calls, *_ = workspace
    builtin.build_builtin("huawei", cache)
    file = cache / target
    file.unlink()
    victim = cache / "victim"
    victim.write_bytes(b"unrelated")
    file.symlink_to(victim)
    with pytest.raises(OSError):
        builtin.build_builtin("huawei", cache)
    assert victim.read_bytes() == b"unrelated"
    assert file.is_symlink()
    assert len(calls) == 4


@pytest.mark.parametrize("symlink", [False, True])
def test_selection_cleanup_preserves_colliding_temporary_name(tmp_path, monkeypatch, symlink):
    collision = uuid.uuid4()
    monkeypatch.setattr(uuid, "uuid4", lambda: collision)
    path = tmp_path / f".{collision.hex}.json"
    if symlink:
        path.symlink_to("absent")
    else:
        path.write_text("keep this file")
    before = path.lstat()
    with prebuild._fd(prebuild._root(tmp_path.resolve())[1]) as directory:
        with pytest.raises(FileExistsError):
            builtin._publish_selection(directory, "huawei.json", {})
    assert path.lstat().st_ino == before.st_ino


def test_post_replace_sync_error_reports_uncertain_durability(workspace, monkeypatch):
    cache, _, stamp, _ = workspace
    builtin.build_builtin("huawei", cache)
    selection = cache / "themes/huawei.json"
    stamp[0] = "f" * 64
    original = os.fsync
    directory = selection.parent.stat()

    def fail_selection_sync(fd):
        value = os.fstat(fd)
        if (value.st_dev, value.st_ino) == (directory.st_dev, directory.st_ino):
            raise OSError("sync failure")
        return original(fd)

    monkeypatch.setattr(os, "fsync", fail_selection_sync)
    with pytest.raises(prebuild.BuildError) as error:
        builtin.build_builtin("huawei", cache)
    assert error.value.code == "THEME_SELECTION_DURABILITY_UNCERTAIN"
    assert json.loads(selection.read_text())["source_stamp"] == stamp[0]


def test_concurrent_builds_generate_only_once(workspace):
    cache, calls, *_ = workspace
    start = Barrier(2, timeout=10)

    def build():
        start.wait()
        return builtin.build_builtin("huawei", cache)

    with ThreadPoolExecutor(2) as executor:
        first, second = executor.submit(build), executor.submit(build)
        outcomes = [first.result(timeout=30), second.result(timeout=30)]
    assert sorted(row["reused"] for row in outcomes) == [False, True]
    assert outcomes[0]["profiles"] == outcomes[1]["profiles"]
    assert len(calls) == 4


def test_source_change_during_generation_does_not_publish(workspace, monkeypatch):
    cache, _, stamp, _ = workspace
    builtin.build_builtin("huawei", cache)
    selection = cache / "themes/huawei.json"
    before = selection.read_bytes()
    original = builtin.BUILTINS["huawei"].generate
    stamp[0] = "c" * 64

    def change_source(output, profile):
        stamp[0] = "f" * 64
        return original(output, profile)

    monkeypatch.setitem(
        builtin.BUILTINS,
        "huawei",
        FixtureTheme(builtin.BUILTINS["huawei"].profiles, change_source),
    )
    with pytest.raises(prebuild.BuildError) as error:
        builtin.build_builtin("huawei", cache)
    assert error.value.code == "SOURCE_CHANGED"
    assert selection.read_bytes() == before


def test_builtin_cli_forwards_expected_stamp_and_reports_selection(workspace, capsys):
    cache, _, stamp, toolchain = workspace
    assert (
        prebuild.main(
            [
                "build",
                "--theme",
                "huawei",
                "--cache",
                str(cache),
                "--expected-source-stamp",
                stamp[0],
            ]
        )
        == 0
    )
    result = json.loads(capsys.readouterr().out)
    assert result["version"] == 1 and "profile_checksums" not in result
    assert result["theme"] == "huawei"
    assert result["cache"] == str(cache)
    assert result["selection"] == "themes/huawei.json"
    expected_selection = {
        "version": 2,
        "source_stamp": stamp[0],
        "toolchain_fingerprint": toolchain[0],
        "profiles": result["profiles"],
    }
    expected_selection["profile_checksums"] = builtin._profile_checksums(
        "huawei", expected_selection
    )
    assert json.loads((cache / result["selection"]).read_text()) == expected_selection


def test_profile_checksum_matches_rust_store_fixture():
    selection = {
        "source_stamp": "a" * 64,
        "toolchain_fingerprint": "b" * 64,
        "profiles": {"default": "1" * 64},
    }
    assert builtin._profile_checksums("test", selection) == {
        "default": "3740244bc1603e00b86afbe473675889417e043651a98004f384023cbf07291a"
    }


def test_publication_excludes_catalog_readers(workspace, monkeypatch):
    cache, _, _, _ = workspace
    original = builtin._publish_selection
    seen = []

    def publish(directory, filename, selection):
        with (cache / "catalog.lock").open("rb") as reader:
            with pytest.raises(BlockingIOError):
                fcntl.flock(reader.fileno(), fcntl.LOCK_SH | fcntl.LOCK_NB)
        seen.append(selection)
        original(directory, filename, selection)

    monkeypatch.setattr(builtin, "_publish_selection", publish)
    builtin.build_builtin("huawei", cache)
    assert len(seen) == 1
    with (cache / "catalog.lock").open("rb") as reader:
        fcntl.flock(reader.fileno(), fcntl.LOCK_SH | fcntl.LOCK_NB)


@pytest.mark.parametrize("directory", ["root", "themes"])
def test_replaced_cache_directory_does_not_publish(workspace, monkeypatch, directory):
    cache, _, stamp, _ = workspace
    builtin.build_builtin("huawei", cache)
    selection = cache / "themes/huawei.json"
    original_bytes = selection.read_bytes()
    stamp[0] = "f" * 64
    original = builtin.BUILTINS["huawei"].generate
    replaced = cache if directory == "root" else cache / "themes"
    old = replaced.with_name(replaced.name + "-old")

    def swap_directory(output, profile):
        if not old.exists():
            replaced.rename(old)
            replaced.mkdir()
        return original(output, profile)

    monkeypatch.setitem(
        builtin.BUILTINS,
        "huawei",
        FixtureTheme(builtin.BUILTINS["huawei"].profiles, swap_directory),
    )
    with pytest.raises(prebuild.BuildError) as error:
        builtin.build_builtin("huawei", cache)
    assert error.value.code == "THEME_CACHE_CHANGED"
    assert not selection.exists()
    old_selection = old / selection.relative_to(replaced)
    assert old_selection.read_bytes() == original_bytes


def test_repeated_build_key_selection_is_repaired(workspace):
    cache, _, _, _ = workspace
    initial = builtin.build_builtin("huawei", cache)
    path = cache / "themes/huawei.json"
    selection = json.loads(path.read_bytes())
    same = selection["profiles"]["dark_full"]
    selection["profiles"] = dict.fromkeys(selection["profiles"], same)
    path.write_text(json.dumps(selection))
    repaired = builtin.build_builtin("huawei", cache)
    assert not repaired["reused"]
    assert repaired["profiles"] == initial["profiles"]
    assert len(set(repaired["profiles"].values())) == 4
    assert builtin.build_builtin("huawei", cache)["reused"]


def test_legacy_selection_is_upgraded_only_by_an_explicit_build(workspace):
    cache, _, _, _ = workspace
    first = builtin.build_builtin("huawei", cache)
    path = cache / first["selection"]
    legacy = json.loads(path.read_bytes())
    legacy.pop("profile_checksums")
    legacy["version"] = 1
    path.write_text(json.dumps(legacy))
    repaired = builtin.build_builtin("huawei", cache)
    assert not repaired["reused"]
    assert repaired["profiles"] == first["profiles"]
    assert json.loads(path.read_bytes())["version"] == 2
    assert builtin.build_builtin("huawei", cache)["reused"]


@pytest.mark.parametrize(
    "theme,first,second",
    [("huawei", "dark_full", "dark_mark"), ("deepseek", "transparent", "idle_actions")],
)
def test_swapping_valid_profile_keys_forces_repair(workspace, monkeypatch, theme, first, second):
    cache, _, _, _ = workspace
    if theme == "deepseek":
        generate = builtin.BUILTINS["huawei"].generate
        monkeypatch.setitem(
            builtin.BUILTINS,
            theme,
            FixtureTheme(
                (first, second),
                lambda output, profile: generate(
                    output, "dark_full" if profile == first else "dark_mark"
                ),
            ),
        )
    initial = builtin.build_builtin(theme, cache)
    path = cache / initial["selection"]
    data = json.loads(path.read_bytes())
    keys = data["profiles"]
    with prebuild._fd(prebuild._root(path.parent)[1]) as directory:
        for values in permutations(keys.values()):
            mapping = dict(zip(keys, values, strict=True))
            path.write_text(json.dumps({**data, "profiles": mapping}))
            read = builtin._read_selection(directory, path.name, keys)
            assert read == (data if mapping == keys else None)
    keys[first], keys[second] = keys[second], keys[first]
    path.write_text(json.dumps(data))
    repaired = builtin.build_builtin(theme, cache)
    assert not repaired["reused"]
    assert repaired["profiles"] == initial["profiles"]
    assert builtin.build_builtin(theme, cache)["reused"]


def test_registered_themes_have_independent_selections(workspace, monkeypatch):
    cache, calls, _, _ = workspace
    monkeypatch.setitem(
        builtin.BUILTINS,
        "fixture",
        FixtureTheme(("one_mark",), builtin.BUILTINS["huawei"].generate),
    )
    monkeypatch.setattr(
        builtin, "source_stamp", lambda name: ("c" if name == "fixture" else "a") * 64
    )
    first = builtin.build_builtin("huawei", cache)
    with ThreadPoolExecutor(2) as executor:
        warm = executor.submit(builtin.build_builtin, "huawei", cache)
        other = executor.submit(builtin.build_builtin, "fixture", cache).result()
        assert warm.result() == {**first, "reused": True}
    assert other["selection"] == "themes/fixture.json"
    assert set(other["profiles"]) == {"one_mark"}
    assert other["source_stamp"] != first["source_stamp"]
    assert set(other["profiles"].values()).isdisjoint(first["profiles"].values())
    assert builtin.build_builtin("fixture", cache) == {**other, "reused": True}
    assert len(calls) == 5


@pytest.mark.parametrize(
    "name,profiles",
    [
        ("../escape", ("small",)),
        ("valid", ()),
        ("valid", ("../escape",)),
        ("valid", ("small", "small")),
        ("valid", tuple(f"p{i}" for i in range(33))),
    ],
)
def test_invalid_registration_rejected_before_cache_creation(tmp_path, monkeypatch, name, profiles):
    monkeypatch.setitem(builtin.BUILTINS, name, FixtureTheme(profiles, pytest.fail))
    cache = tmp_path / "cache"
    with pytest.raises(prebuild.BuildError) as error:
        builtin.build_builtin(name, cache)
    assert error.value.code == "THEME_REGISTRATION"
    assert not cache.exists()


def test_only_identity_permutation_can_reuse_a_profile_selection(workspace):
    from itertools import permutations

    cache, *_ = workspace
    initial = builtin.build_builtin("huawei", cache)
    path = cache / initial["selection"]
    selection = json.loads(path.read_bytes())
    profiles = initial["profiles"]
    for keys in permutations(profiles.values()):
        changed = dict(zip(profiles, keys, strict=True))
        path.write_text(json.dumps({**selection, "profiles": changed}))
        result = builtin.build_builtin("huawei", cache)
        assert result["reused"] == (changed == profiles), changed
        assert result["profiles"] == profiles
        assert json.loads(path.read_bytes()) == selection
