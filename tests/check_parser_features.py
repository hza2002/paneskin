"""Reject Cargo feature unification that enables unbounded VT string buffers."""

import json
from pathlib import Path
import subprocess
import sys


def check(metadata):
    packages = {p["id"]: p for p in metadata["packages"] if p["name"] == "vtparse"}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    if len(packages) != 1:
        return [
            "expected exactly one reviewed vtparse package in the all-features graph"
        ]
    errors = []
    for identity, package in packages.items():
        node = nodes.get(identity)
        if node is None:
            errors.append("vtparse has no resolved feature node")
            continue
        features = set(node["features"])
        if package["version"] != "0.7.0":
            errors.append(
                "vtparse version changed; repeat framing and buffer admission review"
            )
        if features != {"no_std"}:
            errors.append(
                f"vtparse must use bounded no_std buffers: {sorted(features)}"
            )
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
        print("PASS: vtparse 0.7.0 uses bounded no_std buffers; std/alloc absent")
    return int(bool(errors))


if __name__ == "__main__":
    raise SystemExit(main())
