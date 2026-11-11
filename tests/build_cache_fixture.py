"""Reproduce private cross-language blob-reader fixtures; not a theme builder."""

import argparse
import hashlib
import json
from pathlib import Path


def generate():
    fixtures = Path(__file__).parent / "fixtures"
    pack = bytearray()
    blobs = []
    for name in ("red", "green"):
        data = (fixtures / "graphics" / f"{name}.png").read_bytes()
        blobs.append({"offset": len(pack), "length": len(data),
                      "sha256": hashlib.sha256(data).hexdigest(),
                      "width": 16, "height": 16})
        pack.extend(data)
    index = {"fixture_format": 1, "pack_bytes": len(pack),
             "pack_sha256": hashlib.sha256(pack).hexdigest(), "blobs": blobs}
    return {"frames.bin": bytes(pack),
            "index.json": (json.dumps(index, indent=2) + "\n").encode("utf-8")}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check committed bytes without writing")
    args = parser.parse_args()
    destination = Path(__file__).parent / "fixtures" / "cache"
    for name, expected in generate().items():
        path = destination / name
        if args.check:
            if path.read_bytes() != expected:
                raise SystemExit(f"fixture differs: {path.name}")
        else:
            destination.mkdir(parents=True, exist_ok=True)
            path.write_bytes(expected)
    print("Cache blob fixtures match Python hashlib output" if args.check else "Cache blob fixtures generated")


if __name__ == "__main__":
    main()
