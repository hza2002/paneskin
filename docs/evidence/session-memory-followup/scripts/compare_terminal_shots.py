#!/usr/bin/env python3
"""Compare full and tight terminal window screenshots after content alignment."""
import argparse
import json
import os
from PIL import Image, ImageChops


def content_bbox(image):
    rgb = image.convert("RGB")
    pixels = rgb.load()
    xs, ys = [], []
    for y in range(rgb.height):
        for x in range(rgb.width):
            r, g, b = pixels[x, y]
            if max(r, g, b) - min(r, g, b) > 18 or max(r, g, b) > 90:
                xs.append(x)
                ys.append(y)
    if not xs:
        return None
    return min(xs), min(ys), max(xs) + 1, max(ys) + 1


def compare(full_path, tight_path):
    full = Image.open(full_path).convert("RGB")
    tight = Image.open(tight_path).convert("RGB")
    bf, bt = content_bbox(full), content_bbox(tight)
    out = {"full": full_path, "tight": tight_path,
           "full_size": list(full.size), "tight_size": list(tight.size),
           "full_content_bbox": bf, "tight_content_bbox": bt}
    if bf and bt:
        f = full.crop(bf)
        t = tight.crop(bt)
        out["content_sizes"] = [list(f.size), list(t.size)]
        if f.size == t.size:
            diff = ImageChops.difference(f, t)
            hist = diff.convert("L").histogram()
            total = sum(hist)
            changed = total - hist[0]
            mean = sum(i * count for i, count in enumerate(hist)) / max(1, total)
            out["aligned"] = True
            out["changed_pixels"] = changed
            out["changed_fraction"] = changed / max(1, total)
            out["mean_abs_channel"] = mean
        else:
            out["aligned"] = False
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("full")
    parser.add_argument("tight")
    parser.add_argument("--out")
    args = parser.parse_args()
    result = compare(args.full, args.tight)
    text = json.dumps(result, ensure_ascii=False, indent=2)
    if args.out:
        with open(args.out, "w") as fh:
            fh.write(text)
    print(text)


if __name__ == "__main__":
    main()
