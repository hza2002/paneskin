"""Shared helpers for the cache-build investigation (read-only on agent-bloom)."""
import importlib.util
import math
import os
import resource
import sys
import time
from pathlib import Path

REPO = Path('/Users/ghot/repo/own/agent-bloom')
THEME = REPO / 'examples/themes/huawei'
if str(REPO) not in sys.path:
    sys.path.insert(0, str(REPO))

INTRO_US = 2_950_000
IDLE_PERIOD_US = 8_000_000
IDLE_DURATION_US = 2_000_000


def surface(pixels, cells=(77, 33), scheme='dark', intro=True):
    width, height = pixels
    cols, rows = cells
    return dict(
        cells=dict(cols=cols, rows=rows),
        pixels=dict(width=width, height=height),
        cell_aspect=dict(value=(height / rows) / (width / cols), source='measured'),
        capabilities=['images', 'dynamic_png', 'exact_pixel_size', 'preparation'],
    )


def frame_times(fps):
    """Match the theme's integer-microsecond sampling at 30fps, nominal elsewhere."""
    if fps == 30:
        return tuple(range(0, INTRO_US, 33_334))
    count = math.ceil(INTRO_US / 1_000_000 * fps)
    return tuple(round(index * 1_000_000 / fps) for index in range(count))


def load_theme_module(theme=THEME):
    theme = Path(theme)
    spec = importlib.util.spec_from_file_location('investigation_huawei', theme / 'theme.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Session:
    def __init__(self, cache_root, theme=THEME, scheme='dark', intro=True):
        from agent_theme.runtime.manifest import load_manifest
        from agent_theme.configuration.appearance import resolve_appearance
        from agent_theme.runtime.sdk import ThemeAPI

        self.theme_path = Path(theme)
        self.cache_root = Path(cache_root)
        self.manifest = load_manifest(self.theme_path)
        self.api = ThemeAPI(
            lambda kind, response, **fields: {'id': fields['id']},
            root=self.theme_path,
            limits={},
            capabilities=['images', 'dynamic_png', 'exact_pixel_size', 'preparation'],
            theme_id=self.manifest.id,
        )
        self.api.configure_appearance(
            resolve_appearance(self.manifest.appearance), str(self.cache_root))
        module = load_theme_module(self.theme_path)
        self.theme = module.create({}, 0, api=self.api)
        self.theme.on_context(dict(environment=dict(
            app='codex', language='zh-Hant', color_scheme=scheme, intro_enabled=intro)))

    def prepare(self, surf):
        started = time.perf_counter()
        self.theme.prepare(surf)
        return time.perf_counter() - started

    def clip(self, surf, fps, *, allow_render=True):
        """Build or load the production clip path; returns timing and metadata."""
        prepare_seconds = self.prepare(surf)
        theme = self.theme
        key = (theme.source_digest, theme.material_digest, theme.layout_key,
               theme.code_cell, theme.word_visible)
        times = frame_times(fps)
        renderer = None
        render_seconds = []
        rendered = [0]
        if allow_render:
            import copy
            renderer = copy.copy(theme)
            renderer.environment = dict(theme.environment)
            renderer.born = {}
            renderer.last_motion_time = -1

        def render(instant):
            if renderer is None:
                raise AssertionError('warm load must not render')
            started = time.perf_counter()
            image = renderer.render(instant)
            render_seconds.append(time.perf_counter() - started)
            rendered[0] += 1
            return image

        started = time.perf_counter()
        job = self.api.prepare_clip(key, times, render)
        while not job.ready:
            time.sleep(.002)
        clip = job.result()
        clip_seconds = time.perf_counter() - started
        result = dict(
            prepare_seconds=prepare_seconds,
            clip_seconds=clip_seconds,
            total_seconds=prepare_seconds + clip_seconds,
            render_seconds=sum(render_seconds),
            encode_pack_seconds=clip_seconds - sum(render_seconds),
            render_calls=rendered[0],
            frames=clip.length,
            width=clip.width,
            height=clip.height,
            clip_bytes=clip.total_bytes,
            canvas=dict(theme.canvas),
            layout_key=repr(theme.layout_key),
            source_digest=theme.source_digest,
            material_digest=theme.material_digest,
            times_first_last=(times[0], times[-1]),
        )
        clip.close()
        return result

    def close(self):
        try:
            self.theme.close('investigation')
        finally:
            self.api.close_preparations()
            if self.api._clip_executor:
                self.api._clip_executor.shutdown(wait=True, cancel_futures=True)


def usage():
    self_usage = resource.getrusage(resource.RUSAGE_SELF)
    child_usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return dict(
        self_maxrss= self_usage.ru_maxrss,
        self_utime=self_usage.ru_utime,
        self_stime=self_usage.ru_stime,
        child_maxrss=child_usage.ru_maxrss,
        child_utime=child_usage.ru_utime,
        child_stime=child_usage.ru_stime,
    )


def cache_stats(cache_root):
    root = Path(cache_root)
    stats = dict(bytes=0, files=0, clips=[], styles=dict(bytes=0, files=0))
    if not root.exists():
        return stats
    for base, dirs, names in os.walk(root):
        for name in names:
            path = Path(base) / name
            try:
                size = path.stat().st_size
            except FileNotFoundError:
                continue
            stats['bytes'] += size
            stats['files'] += 1
            if path.suffix == '.json' and path.parent.name == 'v1':
                try:
                    import json
                    data = json.loads(path.read_text())
                    stats['clips'].append(dict(
                        manifest=str(path), bytes=sum(frame['size'] for frame in data['frames']),
                        frames=len(data['frames']), width=data['width'], height=data['height']))
                except (OSError, ValueError, KeyError):
                    pass
            if 'styles' in path.parts:
                stats['styles']['bytes'] += size
                stats['styles']['files'] += 1
    return stats


def load_csv(path):
    import csv
    with open(path, newline='') as handle:
        return list(csv.DictReader(handle))
