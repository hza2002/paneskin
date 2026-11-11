"""Reject Cargo feature unification that enables unbounded VT string buffers."""

import json
from pathlib import Path
import subprocess
import sys


REVIEWED = {
    "vtparse": ("0.7.0", {"no_std"}),
    "vt100": ("0.18.1", set()),
    "vte": ("0.15.0", set()),
}


def check(metadata):
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    errors = []
    for name, (version, admitted_features) in REVIEWED.items():
        packages = [p for p in metadata["packages"] if p["name"] == name]
        if len(packages) != 1:
            errors.append(f"expected exactly one reviewed {name} package")
            continue
        package = packages[0]
        node = nodes.get(package["id"])
        if node is None:
            errors.append(f"{name} has no resolved feature node")
            continue
        if package["version"] != version:
            errors.append(f"{name} version changed; repeat buffer/semantic review")
        features = set(node["features"])
        if features != admitted_features:
            errors.append(f"{name} has unreviewed buffer features: {sorted(features)}")
    return errors


def main():
    root = Path(__file__).resolve().parents[1]
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"],
        cwd=root,
        capture_output=True,
        text=True,
        timeout=120,
    )
    if result.returncode:
        print(
            "cargo metadata failed; parser features were not verified", file=sys.stderr
        )
        return 1
    errors = check(json.loads(result.stdout))
    for error in errors:
        print(error, file=sys.stderr)
    if not errors:
        print(
            "PASS: vtparse/vt100/vte use reviewed fixed-buffer profiles; std/alloc absent"
        )
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
