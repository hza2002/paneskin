#!/usr/bin/env python3
"""Exercise cache hit/miss transitions without touching any user cache."""
import json
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common

ROOT = Path('/tmp/paneskin-cache-investigation/invalidation')
BASE = common.THEME


def copy_theme(name):
    target = ROOT / 'variants' / name
    if target.exists():
        shutil.rmtree(target)
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(BASE, target, ignore=shutil.ignore_patterns('__pycache__'))
    return target


def corrupt_frame(cache):
    manifests = list(Path(cache).glob('themes/*/clips/v1/*.json'))
    if len(manifests) != 1:
        raise SystemExit('expected one clip manifest, found %d' % len(manifests))
    manifest = manifests[0]
    data = json.loads(manifest.read_text())
    payload = manifest.parent / data['file']
    raw = bytearray(payload.read_bytes())
    raw[min(100, len(raw) - 1)] ^= 0xFF
    payload.write_bytes(bytes(raw))
    return dict(manifest=str(manifest), payload=str(payload), bytes=len(raw))


def change_manifest_version(cache):
    manifests = list(Path(cache).glob('themes/*/clips/v1/*.json'))
    if len(manifests) != 1:
        raise SystemExit('expected one clip manifest, found %d' % len(manifests))
    manifest = manifests[0]
    data = json.loads(manifest.read_text())
    data['version'] = 2
    manifest.write_text(json.dumps(data, separators=(',', ':')))
    return dict(manifest=str(manifest), payload=str(manifest.parent / data['file']))


def delete_clip(cache):
    manifests = list(Path(cache).glob('themes/*/clips/v1/*.json'))
    if len(manifests) != 1:
        raise SystemExit('expected one clip manifest, found %d' % len(manifests))
    manifest = manifests[0]
    data = json.loads(manifest.read_text())
    payload = manifest.parent / data['file']
    removed = [str(manifest), str(payload)]
    manifest.unlink()
    payload.unlink(missing_ok=True)
    return dict(removed=removed)


def attempt(name, cache, *, theme=BASE, scheme='dark', pixels='924x814', fps=30,
            forbid=False, note=''):
    session = common.Session(cache, theme=theme, scheme=scheme)
    width, height = (int(value) for value in pixels.lower().split('x'))
    try:
        result = session.clip(common.surface((width, height)), fps, allow_render=not forbid)
        record = dict(name=name, note=note, hit=result['render_calls'] == 0, **result)
    except Exception as exc:  # a forbidden render means a miss
        record = dict(name=name, note=note, hit=False, error=type(exc).__name__ + ': ' + str(exc))
    finally:
        session.close()
    record['cache_bytes'] = common.cache_stats(cache)['bytes']
    record['loadavg'] = os.getloadavg()
    print(json.dumps({key: record[key] for key in record if key not in ('layout_key',)},
                     ensure_ascii=False), flush=True)
    return record


def main():
    if ROOT.exists():
        shutil.rmtree(ROOT)
    ROOT.mkdir(parents=True, exist_ok=True)
    records = []

    # Shared cache: normal transitions.
    cache = ROOT / 'shared-cache'
    cache.mkdir(parents=True, exist_ok=True)
    records.append(attempt('cold-dark-30', cache, note='first build'))
    records.append(attempt('repeat-dark-30', cache, forbid=True, note='unchanged repeat'))
    records.append(attempt('resize-600x528', cache, pixels='600x528', note='different canvas'))
    records.append(attempt('back-924x814', cache, forbid=True, note='original layout'))
    records.append(attempt('fps-120', cache, fps=120, note='120fps requested'))
    records.append(attempt('fps-60', cache, fps=60, note='60fps requested; 120fps cache exists'))
    records.append(attempt('fps-120-again', cache, fps=120, forbid=True, note='120fps repeat'))
    records.append(attempt('scheme-light-30', cache, scheme='light', note='colour scheme changed'))
    records.append(attempt('scheme-dark-30-again', cache, forbid=True, note='back to dark'))

    # Code and asset identity.
    code_theme = copy_theme('code-change')
    with (code_theme / 'theme.py').open('a') as handle:
        handle.write('\n# investigation: generation code changed\n')
    records.append(attempt('theme-code-change-30', cache, theme=code_theme,
                           note='theme.py bytes changed'))
    records.append(attempt('theme-code-back-original', cache, forbid=True,
                           note='original theme still cached'))
    asset_theme = copy_theme('asset-change')
    from PIL import Image
    logo = asset_theme / 'assets/logo-master.png'
    with Image.open(logo) as image:
        image = image.convert('RGBA')
        image.putpixel((0, 0), (1, 2, 3, 4))
        image.save(logo, format='PNG')
    records.append(attempt('logo-asset-change-30', cache, theme=asset_theme,
                           note='logo-master.png bytes changed'))
    records.append(attempt('logo-asset-back-original', cache, forbid=True,
                           note='original theme still cached'))

    # Lower fps without an existing lower-fps entry.
    fps_cache = ROOT / 'fps-cache'
    fps_cache.mkdir(parents=True, exist_ok=True)
    records.append(attempt('fps-only-120', fps_cache, fps=120, note='fresh cache'))
    records.append(attempt('fps-only-60', fps_cache, fps=60, note='no 60 entry yet'))
    records.append(attempt('fps-only-30', fps_cache, fps=30, note='no 30 entry yet'))
    records.append(attempt('fps-only-120-repeat', fps_cache, fps=120, forbid=True))

    # Corruption / version / missing entry, each in a dedicated cache.
    for case, mutate, expect_hit in (
            ('corrupt-payload', corrupt_frame, False),
            ('manifest-version-2', change_manifest_version, False),
            ('missing-manifest-and-payload', delete_clip, False)):
        case_cache = ROOT / case
        case_cache.mkdir(parents=True, exist_ok=True)
        base = attempt(case + '-base', case_cache, note='build before mutation')
        records.append(base)
        mutation = mutate(case_cache)
        records.append(attempt(case + '-after', case_cache, note=json.dumps(mutation)))
        if expect_hit:
            records.append(attempt(case + '-repeat', case_cache, forbid=True))

    (Path(__file__).resolve().parents[1] / 'raw' / 'invalidation.json').write_text(
        json.dumps(records, ensure_ascii=False, indent=2, sort_keys=True))
    print('wrote raw/invalidation.json')


if __name__ == '__main__':
    main()
