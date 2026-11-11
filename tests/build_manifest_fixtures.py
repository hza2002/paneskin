"""Reproduce shared valid/invalid experimental asset-index fixtures."""

import argparse
import copy
import json
from pathlib import Path


def generate():
    index = json.loads(
        (Path(__file__).parent / "fixtures/cache/index.json").read_text()
    )
    valid = {
        "format": "paneskin-assets",
        "version": {"major": 0, "minor": 1},
        "required_features": [],
        "png_profile": "rgba8",
        "build_key": "1" * 64,
        "builder": {"name": "fixture", "version": "1"},
        "pack": {"bytes": index["pack_bytes"], "sha256": index["pack_sha256"]},
        "blobs": index["blobs"],
        "clips": [
            {
                "id": "main",
                "native_fps": {"num": 60, "den": 1},
                "durations_us": [16667, 16667],
                "variants": [
                    {
                        "id": "small",
                        "width": 16,
                        "height": 16,
                        "frame_blob_indices": [0, 1],
                    }
                ],
            }
        ],
    }
    cases = [{"name": "valid", "valid": True, "manifest": valid}]
    changes = [
        ("unordered_blobs", True, ("blobs",), list(reversed(valid["blobs"]))),
        ("digest_newline", False, ("pack", "sha256"), valid["pack"]["sha256"] + "\n"),
        ("builder_id_newline", False, ("builder", "name"), "fixture\n"),
        (
            "repeated_blob",
            True,
            ("clips", 0, "variants", 0, "frame_blob_indices"),
            [0, 0],
        ),
        (
            "rational_rate",
            True,
            ("clips", 0, "native_fps"),
            {"num": 30000, "den": 1001},
        ),
        ("zero_duration", False, ("clips", 0, "durations_us"), [0, 1]),
        ("duration_overflow", False, ("clips", 0, "durations_us"), [2**64 - 1, 1]),
        ("float_duration", False, ("clips", 0, "durations_us"), [1.0, 1]),
        ("bool_rate", False, ("clips", 0, "native_fps", "num"), True),
        ("version", False, ("version", "major"), 1),
        ("required_feature", False, ("required_features",), ["unknown"]),
        ("duplicate_clip", False, ("clips",), valid["clips"] * 2),
        ("overlap", False, ("blobs", 1, "offset"), 81),
        ("gap", False, ("blobs", 1, "offset"), 83),
        ("digest", False, ("blobs", 0, "sha256"), "A" * 64),
        (
            "bad_blob_index",
            False,
            ("clips", 0, "variants", 0, "frame_blob_indices"),
            [0, 2],
        ),
        ("sample_count", False, ("clips", 0, "variants", 0, "frame_blob_indices"), [0]),
        ("variant_dimensions", False, ("clips", 0, "variants", 0, "width"), 17),
        ("source_budget", False, ("blobs", 0, "width"), 2**32 - 1),
        ("unknown_field", False, ("unexpected",), 1),
    ]
    for name, accepted, path, value in changes:
        manifest = copy.deepcopy(valid)
        target = manifest
        for key in path[:-1]:
            target = target[key]
        target[path[-1]] = value
        cases.append({"name": name, "valid": accepted, "manifest": manifest})
    return {"valid.json": valid, "cases.json": cases}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    root = Path(__file__).parent / "fixtures/assets"
    for name, value in generate().items():
        expected = (json.dumps(value, indent=2) + "\n").encode()
        if args.check:
            if (root / name).read_bytes() != expected:
                raise SystemExit(f"fixture differs: {name}")
        else:
            root.mkdir(parents=True, exist_ok=True)
            (root / name).write_bytes(expected)
    print(
        "Shared asset manifests match"
        if args.check
        else "Shared asset manifests generated"
    )


if __name__ == "__main__":
    main()
