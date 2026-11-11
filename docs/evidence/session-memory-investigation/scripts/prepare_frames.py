#!/usr/bin/env python3
"""Offline frame preparation for the session-memory investigation.

Reads existing Agent Bloom artifacts read-only; writes only to the temp
experiment directory. No product code is imported.
"""
import glob
import json
import os
import shutil

from PIL import Image

CACHE = "/tmp/paneskin-cache-investigation"
REPO = "/Users/ghot/repo/own/agent-bloom"
OUT = "/tmp/paneskin-session-memory/frames"


def ensure(path):
    os.makedirs(path, exist_ok=True)
    return path


def png_size(path):
    with open(path, "rb") as fh:
        raw = fh.read(24)
    return Image.open(path).size


def find_clip_cache(width, group):
    for path in sorted(glob.glob(CACHE + "/matrix/%s/cold-1/themes/*/clips/v1/*.json" % group)):
        try:
            with open(path) as fh:
                meta = json.load(fh)
        except (OSError, ValueError):
            continue
        if meta.get("width") == width:
            bin_path = os.path.join(os.path.dirname(path), meta["file"])
            if os.path.exists(bin_path):
                return meta, bin_path
    raise RuntimeError("no clip cache for width %s in %s" % (width, group))


def extract_clip(width, dest, group, stride=1):
    meta, bin_path = find_clip_cache(width, group)
    ensure(dest)
    names = []
    with open(bin_path, "rb") as fh:
        for index, frame in enumerate(meta["frames"]):
            if index % stride:
                continue
            fh.seek(frame["offset"])
            raw = fh.read(frame["size"])
            if len(raw) != frame["size"]:
                raise RuntimeError("short frame %s" % index)
            name = os.path.join(dest, "%03d.png" % (index // stride))
            with open(name, "wb") as out:
                out.write(raw)
            names.append(name)
    return names


def copy_pack(src_glob, dest, stride=1, limit=None):
    ensure(dest)
    srcs = sorted(glob.glob(src_glob))
    names = []
    for index, src in enumerate(srcs[::stride][:limit]):
        name = os.path.join(dest, "%03d.png" % index)
        shutil.copyfile(src, name)
        names.append(name)
    return names


def resize_image(src, dest, size):
    im = Image.open(src).convert("RGBA")
    im = im.resize(size, Image.Resampling.LANCZOS)
    im.save(dest)


def component_layers():
    logo = Image.open(REPO + "/examples/themes/huawei/assets/logo-master.png").convert("RGBA")
    word = Image.open(REPO + "/examples/themes/huawei/assets/wordmark-master.png").convert("RGBA")
    badge = Image.open(REPO + "/examples/themes/huawei/assets/badge-master.png").convert("RGBA")

    for suffix, canvas, main_size, main_at, word_size, word_at, badge_size, badge_at in [
        ("924", (924, 814), (600, 477), (162, 150), (380, 64), (272, 690), (160, 160), (740, 80)),
        ("1848", (1848, 1628), (1200, 954), (324, 300), (760, 128), (544, 1380), (320, 320), (1480, 160)),
    ]:
        out = ensure(os.path.join(OUT, "components-" + suffix))
        main = logo.resize(main_size, Image.Resampling.LANCZOS)
        word_im = word.resize(word_size, Image.Resampling.LANCZOS)
        badge_im = badge.resize(badge_size, Image.Resampling.LANCZOS)

        full1 = Image.new("RGBA", canvas, (0, 0, 0, 0))
        full1.alpha_composite(main, main_at)
        full2 = Image.new("RGBA", canvas, (0, 0, 0, 0))
        shifted = main.crop((0, 0, main.width, main.height))
        # Small deterministic motion keeps content identical apart from offset.
        full2.alpha_composite(shifted, (main_at[0] + 4, main_at[1] + 2))
        full1.save(os.path.join(out, "main-full-1.png"))
        full2.save(os.path.join(out, "main-full-2.png"))

        tight1 = main.crop(main.getbbox())
        tight2 = shifted.crop(shifted.getbbox())
        tight1.save(os.path.join(out, "main-tight-1.png"))
        tight2.save(os.path.join(out, "main-tight-2.png"))
        with open(os.path.join(out, "main-tight-offset.json"), "w") as fh:
            json.dump({"tight_bbox_1": main.getbbox(), "tight_bbox_2": shifted.getbbox(),
                       "main_at": main_at, "main_size": main_size}, fh)

        wf = Image.new("RGBA", canvas, (0, 0, 0, 0))
        wf.alpha_composite(word_im, word_at)
        wf.save(os.path.join(out, "word-full.png"))
        word_im.crop(word_im.getbbox()).save(os.path.join(out, "word-tight.png"))

        bf = Image.new("RGBA", canvas, (0, 0, 0, 0))
        bf.alpha_composite(badge_im, badge_at)
        bf.save(os.path.join(out, "badge-full.png"))
        badge_im.crop(badge_im.getbbox()).save(os.path.join(out, "badge-tight.png"))

        # A small animated decoration layer, tight only.
        spark = Image.new("RGBA", (120 if suffix == "924" else 240,
                                   120 if suffix == "924" else 240), (0, 0, 0, 0))
        from PIL import ImageDraw
        d = ImageDraw.Draw(spark)
        r = 18 if suffix == "924" else 36
        d.ellipse((60 - r, 60 - r, 60 + r, 60 + r), fill=(255, 210, 90, 255))
        d.ellipse((60 - r // 2, 60 - r // 2, 60 + r // 2, 60 + r // 2), fill=(255, 255, 255, 255))
        spark.save(os.path.join(out, "spark-tight-1.png"))
        shifted_spark = spark.crop((4, 2, spark.width, spark.height))
        shifted_spark.save(os.path.join(out, "spark-tight-2.png"))


def main():
    ensure(OUT)
    static_master = REPO + "/prototypes/high-ref-animation/out/924x814/static-master.png"
    resize_image(static_master, OUT + "/static924.png", (924, 814))
    shutil.copyfile(static_master, OUT + "/static1848.png")

    copy_pack(CACHE + "/pack/pack-30fps-2-fps30-zaznqsz0/frames/*.png",
              OUT + "/intro924-30")
    copy_pack(CACHE + "/pack/pack-120fps-1-fps120-jlzvfu53/frames/*.png",
              OUT + "/intro924-60", stride=2)
    extract_clip(1848, OUT + "/intro1848-30", "master-30", stride=1)
    extract_clip(1848, OUT + "/intro1848-60", "master-60", stride=1)
    component_layers()

    summary = {}
    for name in sorted(os.listdir(OUT)):
        path = os.path.join(OUT, name)
        if os.path.isdir(path):
            files = sorted(glob.glob(path + "/*.png"))
            sizes = [os.path.getsize(f) for f in files]
            if files:
                with Image.open(files[0]) as im:
                    dims = im.size
                summary[name] = {"count": len(files), "size": dims,
                                 "bytes_min": min(sizes), "bytes_max": max(sizes),
                                 "bytes_mean": round(sum(sizes) / len(sizes), 1)}
    for name in ["static924.png", "static1848.png"]:
        with Image.open(os.path.join(OUT, name)) as im:
            summary[name] = {"count": 1, "size": im.size,
                             "bytes": os.path.getsize(os.path.join(OUT, name))}
    with open("/tmp/paneskin-session-memory/frames-summary.json", "w") as fh:
        json.dump(summary, fh, indent=2)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
