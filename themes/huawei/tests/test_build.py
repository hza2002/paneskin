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
