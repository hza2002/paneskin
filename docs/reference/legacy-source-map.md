# Legacy source map

Old repository: `/Users/ghot/repo/archives/agent-bloom`

**Read only on demand.** It is a dirty, uncommitted, experimental worktree. Its
current theme/runtime behavior is evidence, not the v2 baseline. Do not copy
code or protocol structure from it.

## Public presentation

The archived README pairs a real terminal screenshot with installation instructions.
The [published theme gallery](https://hza2002.github.io/agent-bloom/zh/) lets visitors
select a theme before installing. PaneSkin pairs each opening and idle preview
with its launch command and shares the installation guide with the website.
The previews use shipped theme frames in an illustrative terminal layout.

## Documents

| Path | Read when | Caveat |
|---|---|---|
| `docs/terminal-animation-prior-art.md` | You need the full terminal-animation survey | Long; read sections 3, 5 and 8 first |
| `docs/terminal-image-animation-reference.md` | You need old KGP/tmux constraints | Old architecture context |
| `docs/theme-runtime-architecture.md` | You need the old runtime's stated boundaries | Not the v2 target |
| `docs/theme-protocol-v1.md` | You need to understand legacy constraints | Do not revive as-is |
| `docs/architecture.md` | You need the old project's broader architecture | Historical |
| `docs/theme-layout-architecture-handoff.md` | You need layout-priority background | Partly outdated |

## Prototypes and measurements

| Path | Read when | Caveat |
|---|---|---|
| `prototypes/high-ref-animation/README.md` | You need high-reference scaling/frame budgets | One theme, three sizes |
| `prototypes/high-ref-animation/out/` | You need contact sheets/results | Generated artifacts |
| `prototypes/multi-placement/README.md` | You need multi-placement/resize evidence | One Ghostty/tmux observation |
| `prototypes/terminal-graphics-probe/README.md` | You need terminal/KGP probe behavior | Manual/visual caveats |
| `prototypes/high-ref-animation/fps_probe.py` | You need the current manual FPS probe | Prototype only |

## Tests and code references

| Path | Read when | Caveat |
|---|---|---|
| `tests/test_theme_kgp.py` | You need two-slot/KGP regression semantics | Old protocol |
| `tests/test_clip_cache.py` | You need cache eviction semantics | Old cache |
| `tests/test_prepared_animation.py` | You need prepared-intro playback evidence | Old theme behavior |
| `tests/test_theme_frame_limits.py` | You need the controller limit override evidence | Foundation only |
| `agent_theme/runtime/kgp.py` | You need the old KGP sink/two-slot implementation | Do not copy |
| `agent_theme/runtime/session.py` | You need old limits/scheduler behavior | Do not copy |
| `agent_theme/runtime/clip_cache.py` | You need old content-addressed cache behavior | Do not copy |
| `examples/themes/huawei/theme.py` | You need the experimental theme evidence | Not a clean template |

## Test environment note

The old full suite is sensitive to the developer's terminal environment. The
known-good invocation at capture time was:

```sh
env -u TMUX -u TERM_PROGRAM -u AGENT_THEME_DEBUG -u AGENT_THEME_GLYPHS \
    -u AGENT_THEME_PALETTE -u AGENT_THEME_CELL_RATIO \
    .venv/bin/python -m unittest discover -s tests
```

761 tests passed on 2026-10-31. This does not validate PaneSkin.

## Rules

- If a needed file is not listed, search the old repository by topic with `rg`
  and read only the matching file. Do not browse the tree wholesale.
- Never read `.env` or secrets from the old repository.
- Prefer the condensed evidence docs in this repository; go to the old source
  only for a specific unresolved question.
- Validate any old behavior against current code before citing it.
- The old worktree may change; record the exact path and date when using it as
  evidence.
