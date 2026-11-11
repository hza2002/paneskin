#!/usr/bin/env python3
"""Regression for the old synthetic +4,+2 full/tight two-frame experiment."""
import json
import os
from PIL import Image, ImageChops

BASE = "/tmp/paneskin-followup/frames/components-924"
OUT = "/tmp/paneskin-followup/visual"
SUMMARY = "/tmp/paneskin-followup/summary"


def diff(a, b):
    d = ImageChops.difference(a, b)
    return d.getbbox() is None


def main():
    full1 = Image.open(os.path.join(BASE, "main-full-1.png")).convert("RGBA")
    full2 = Image.open(os.path.join(BASE, "main-full-2.png")).convert("RGBA")
    b1, b2 = full1.getchannel("A").getbbox(), full2.getchannel("A").getbbox()
    union = (min(b1[0], b2[0]), min(b1[1], b2[1]),
             max(b1[2], b2[2]), max(b1[3], b2[3]))
    t1, t2 = full1.crop(union), full2.crop(union)
    r1 = Image.new("RGBA", full1.size)
    r2 = Image.new("RGBA", full1.size)
    r1.paste(t1, union[:2])
    r2.paste(t2, union[:2])
    old1 = Image.open(os.path.join(BASE, "main-tight-1.png")).convert("RGBA")
    old2 = Image.open(os.path.join(BASE, "main-tight-2.png")).convert("RGBA")
    # The old tight pair has no shared origin; place both at (0,0) as a host
    # that only knows image dimensions would, and measure the lost motion.
    loss1 = Image.new("RGBA", full1.size)
    loss2 = Image.new("RGBA", full1.size)
    loss1.paste(old1, (0, 0))
    loss2.paste(old2, (0, 0))
    sheet = Image.new("RGB", (924, 814 * 2 + 20), (30, 30, 32))
    sheet.paste(Image.alpha_composite(Image.new("RGBA", full1.size, (14, 15, 18, 255)),
                                      loss1).convert("RGB"), (0, 0))
    sheet.paste(Image.alpha_composite(Image.new("RGBA", full1.size, (14, 15, 18, 255)),
                                      loss2).convert("RGB"), (0, 834))
    sheet.save(os.path.join(OUT, "synthetic-old-tight-lost-motion.png"))
    sheet2 = Image.new("RGB", (924, 814 * 2 + 20), (30, 30, 32))
    sheet2.paste(Image.alpha_composite(Image.new("RGBA", full1.size, (14, 15, 18, 255)),
                                       r1).convert("RGB"), (0, 0))
    sheet2.paste(Image.alpha_composite(Image.new("RGBA", full1.size, (14, 15, 18, 255)),
                                       r2).convert("RGB"), (0, 834))
    sheet2.save(os.path.join(OUT, "synthetic-union-bbox-fixed.png"))
    meta = {
        "full_bboxes": [b1, b2],
        "union_bbox": union,
        "union_size": [union[2] - union[0], union[3] - union[1]],
        "old_tight_sizes": [list(old1.size), list(old2.size)],
        "old_tight_origins_differ": b1[:2] != b2[:2],
        "old_pair_placed_at_same_origin_loses_motion": not diff(
            loss1, Image.new("RGBA", full1.size)),
        "union_rebuild_exact_1": diff(full1, r1),
        "union_rebuild_exact_2": diff(full2, r2),
    }
    with open(os.path.join(SUMMARY, "synthetic-regression.json"), "w") as fh:
        json.dump(meta, fh, indent=2)
    print(json.dumps(meta, indent=2))


if __name__ == "__main__":
    main()
