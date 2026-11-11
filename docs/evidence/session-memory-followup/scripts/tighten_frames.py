#!/usr/bin/env python3
"""Crop a clip to one fixed union-alpha canvas and verify exact equivalence.

The bbox is the union over all frames, so every frame keeps the same canvas and
origin. Verification compares alpha/RGB exactly and after compositing on light
and dark backgrounds. The contact sheet is offline evidence only.
"""
import argparse
import glob
import json
import os
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw


def diff_stats(a, b):
    d = ImageChops.difference(a, b)
    box = d.getbbox()
    if box is None:
        return {"mismatch_pixels": 0, "bbox": None, "max_channel": 0}
    hist = d.convert("RGB").histogram()
    max_channel = max(i % 256 for i, count in enumerate(hist) if count)
    # Count pixels whose RGBA tuple differs.
    pa, pb = a.load(), b.load()
    count = 0
    for y in range(a.height):
        for x in range(a.width):
            if pa[x, y] != pb[x, y]:
                count += 1
    return {"mismatch_pixels": count, "bbox": list(box), "max_channel": max_channel}


def composite(frame, color):
    bg = Image.new("RGBA", frame.size, color)
    return Image.alpha_composite(bg, frame)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--contact", required=True)
    parser.add_argument("--label", required=True)
    args = parser.parse_args()
    src = Path(args.input)
    out = Path(args.output)
    out.mkdir(parents=True, exist_ok=True)
    paths = sorted(glob.glob(str(src / "*.png")))
    if not paths:
        raise SystemExit("no frames in " + str(src))
    images = []
    boxes = []
    for path in paths:
        im = Image.open(path).convert("RGBA")
        images.append(im)
        box = im.getchannel("A").getbbox()
        if box:
            boxes.append(box)
    x0 = min(b[0] for b in boxes)
    y0 = min(b[1] for b in boxes)
    x1 = max(b[2] for b in boxes)
    y1 = max(b[3] for b in boxes)
    bbox = (x0, y0, x1, y1)
    canvas = images[0].size
    tight_size = (x1 - x0, y1 - y0)

    records = []
    worst = {"mismatch_pixels": 0, "max_channel": 0}
    for index, (path, image) in enumerate(zip(paths, images)):
        crop = image.crop(bbox)
        name = "%03d.png" % index
        crop.save(out / name)
        rebuilt = Image.new("RGBA", canvas, (0, 0, 0, 0))
        rebuilt.paste(crop, (x0, y0))
        exact = diff_stats(image, rebuilt)
        light = diff_stats(composite(image, (255, 255, 255, 255)),
                           composite(rebuilt, (255, 255, 255, 255)))
        dark = diff_stats(composite(image, (14, 15, 18, 255)),
                          composite(rebuilt, (14, 15, 18, 255)))
        ok = (exact["mismatch_pixels"] == 0 and light["mismatch_pixels"] == 0
              and dark["mismatch_pixels"] == 0)
        worst["mismatch_pixels"] = max(worst["mismatch_pixels"],
                                       exact["mismatch_pixels"],
                                       light["mismatch_pixels"],
                                       dark["mismatch_pixels"])
        worst["max_channel"] = max(worst["max_channel"], exact["max_channel"],
                                   light["max_channel"], dark["max_channel"])
        records.append({"index": index, "source": path, "tight": str(out / name),
                        "tight_size": list(tight_size), "exact": exact,
                        "light": light, "dark": dark, "ok": ok})

    # Contact sheet: full frame and reconstructed tight frame, 5 sample frames.
    sample = sorted(set([0, len(images) // 4, len(images) // 2,
                         (3 * len(images)) // 4, len(images) - 1]))
    thumb = (462, 407)
    pad = 8
    sheet = Image.new("RGB", (thumb[0] * 2 + pad * 3,
                              (thumb[1] + 24) * len(sample) + pad),
                      (30, 30, 32))
    draw = ImageDraw.Draw(sheet)
    for row, index in enumerate(sample):
        image = images[index]
        rebuilt = Image.new("RGBA", canvas, (0, 0, 0, 0))
        rebuilt.paste(image.crop(bbox), (x0, y0))
        y = pad + row * (thumb[1] + 24)
        for col, (label, frame) in enumerate((("full", image), ("tight-rebuilt", rebuilt))):
            x = pad + col * (thumb[0] + pad)
            bg = Image.new("RGBA", canvas, (14, 15, 18, 255))
            composed = Image.alpha_composite(bg, frame).convert("RGB").resize(
                thumb, Image.Resampling.LANCZOS)
            sheet.paste(composed, (x, y + 20))
            draw.text((x, y + 3), "%s frame %d (%s)" % (args.label, index, label),
                      fill=(235, 235, 235))
    sheet.save(args.contact)

    # Difference amplification on one representative frame.
    mid = images[len(images) // 2]
    rebuilt = Image.new("RGBA", canvas, (0, 0, 0, 0))
    rebuilt.paste(mid.crop(bbox), (x0, y0))
    diff = ImageChops.difference(mid, rebuilt)
    diff = diff.point(lambda value: min(255, value * 32)).convert("RGB")
    diff.save(str(Path(args.contact).with_name(Path(args.contact).stem + "-diff.png")))

    meta = {"label": args.label, "source": str(src), "output": str(out),
            "frames": len(images), "canvas": list(canvas), "bbox": list(bbox),
            "tight_size": list(tight_size),
            "cropped_area_pct": round(100 * (1 - (tight_size[0] * tight_size[1])
                                             / (canvas[0] * canvas[1])), 3),
            "kept_area_pct": round(100 * tight_size[0] * tight_size[1]
                                   / (canvas[0] * canvas[1]), 3),
            "worst": worst, "all_ok": all(r["ok"] for r in records),
            "records": records}
    Path(args.manifest).write_text(json.dumps(meta, ensure_ascii=False, indent=2))
    print(json.dumps({k: v for k, v in meta.items() if k != "records"}, indent=2))
    if not meta["all_ok"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
