# Huawei — first built-in theme, migration in progress

Selected by the owner on 2026-11-25. The intended PaneSkin ID is `huawei`.
The offline renderer and PNG source generator are bundled with the Python prebuilder.
Integration with `paneskin run` is pending. Completing the theme includes both Claude and
Codex integration, prebuilt intro/idle playback, native text and visual review.

## Source baseline

The comparison is Agent Bloom's built-in `huawei` and its standalone
`examples/themes/huawei` (`huawei-pixels` 0.3.0). The old repository is read-only.
Its working-tree files, not its HEAD alone, establish the captured source.
The bundled [source provenance](../../tools/prebuild/paneskin_prebuild_data/huawei/source/provenance.json) records exact file hashes and the original provenance.

The 1600×1272 flower, 1520×256 wordmark and 800×800 badge masters were rasterized
directly from the existing polygon artwork. Low-resolution character-reference
PNGs are not used as production sources. `motion.json` preserves the normalized
petals, origin and full motion bounds. No legacy runtime or protocol code is
copied. The bundled [presentation record](../../tools/prebuild/paneskin_prebuild_data/huawei/source/presentation.json) is a source-content record, **not** a new public
PaneSkin configuration format; its legacy window-title entries are not enabled.

## Preserve

- Entrance: 2.95 seconds. Red cursor from 0–0.30s, off during 0.11–0.19s;
  petals open from the inside outward with code condensing at their edges.
  Petal starts use 0.36 + 0.075 × rank seconds, with 0.82-second back easing.
  The flower is settled by 1.62s.
- Wordmark: seeded left-to-right locking (`Random(7)`), start 1.15 + 0.62 ×
  normalized x + uniform(0,0.1) seconds; complete by 2.10s. Diagonal light pass
  from 2.02–2.72s. Entrance finishes with the prepared settled artwork.
- Idle: eight quiet seconds after entrance, then a two-second light pass every
  eight seconds, including a short word decode during its first 0.9s. Preserve
  the six-second quiet interval and the separate initial quiet interval.
- Native three-line copy reveals over 1.1s starting at 2.95s. Keep bold slogan,
  tracked muted tagline and accented platform line with thin rules. Do not bake
  native copy, application title or badge into the hero bitmap.
- Traditional Chinese default, Simplified Chinese variant, both app-specific
  titles/copy and light/dark palettes. The source record retains exact strings.
- Default material density: flower and wordmark independently 2×4 samples per
  reference cell; badge 8×16. Preserve the full petal motion envelope. At reduced
  space remove copy first, then wordmark, then hide if the flower cannot fit.

These observations come from the theme renderer and content declarations. They
are not proof of new terminal rendering, supported language selection or timing.

## Adapt to PaneSkin

All image drawing, pixelation and PNG encoding move to explicit prebuild. Both
intro and idle must be cached; no live idle rendering or per-window-size rebuild.
Use finite source/layout tiers and the existing cache contract. Layout-tier sizes
and sampling must be checked against static previews and measured frame budgets.
The old renderer's 33,334µs sample interval is evidence, not a replacement for
PaneSkin's confirmed intro/idle frame-rate policy.

Bindings use `logo`, `title` and adapter-confirmed `decoration`. No arbitrary blank
region or terminal window-title replacement is allowed. Shared artwork must not
couple the two applications' binding progress. Normal hiding/resizing resumes
logical playback rather than restarting the entrance.

## Remaining verification

Offline generation, deterministic keyframes and installed cold/warm cache checks
are implemented. Remaining work includes display-tier selection and comparing
representative sizes, palette/locale variants and motion keyframes with the source
baseline in a real terminal. Verify the actual Rust path in both applications,
including input, resize, pause/resume, target invalidation and cleanup. Static PNG
inspection does not replace real-terminal visual acceptance.

Huawei and its logo are trademarks of Huawei; no affiliation or endorsement is
implied. Artwork is inherited from the existing project's polygon asset. Public
redistribution rights and project licensing remain release gates; this migration
does not assert independent permission from the trademark owner.

## Build-time implementation

The renderer uses Pillow and the packaged artwork. Its drawing formulas and glyphs
derive from the audited renderer. The Python package preserves the original MIT notice. Occupancy births use a fixed
60 Hz build-time timeline, making frames deterministic across sampling order.
[Renderer](../../tools/prebuild/paneskin_prebuild_data/huawei/render.py) · [Source license](../../tools/prebuild/paneskin_prebuild_data/huawei/SOURCE-LICENSE)

The generator emits full or flower-only layout sources at 320×288, 640×576,
and 1250×1125, with dark/light palette selection. All three have a 10:9 canvas
and share one timeline. The largest canvas covers the original 1218×1120
sampling target while retaining the high-density artwork grid. The entrance
clip has 177 samples at 60 Hz covering exactly 2.95 seconds, followed by one
8-second settled sample. Idle has 60 samples at 30 Hz plus one 6-second settled
sample. Thus visual entrance duration remains 2.95 seconds even though the cached
intro timeline includes the initial quiet interval. Native copy must still begin
at 2.95 seconds during integration; it must not wait for the idle phase.
[Generator](../../tools/prebuild/paneskin_prebuild_data/huawei/build.py)

With all tiers aspect-fit into the same 640×576 pixel viewport, the settled
large-to-retina transition keeps the same left and right contour edges.
The previous retina tier inset them by five and six pixels, respectively.
Settled alpha-mask overlap increased from 0.840 to 0.934 (intersection over
union, alpha threshold 128). The entrance cursor now occupies identical
pixels across those two tiers. Petal motion keeps independent detail sampling,
so individual opening pixels vary with source density while composition and
timing remain shared. The comparison uses CPU projections.


Both badge clips use the same square master. The dedicated-window `badge`
clip has an opaque matte to cover the application's original glyphs. Its
small frame is 16×16 and its large frame is 72×48. In tmux PaneSkin replaces
the original cells reversibly, so the `badge-tmux` clip uses transparent
28×28 and 144×96 frames. Antialiased sampling preserves the gaps between
petals at the two-cell Codex size. Both clips are included in all four
profiles. Placement uses the measured client cell size and the adapter's
verified target. [Two-cell transfer and restoration evidence](../../docs/evidence/tmux-pane-2026-11-28/README.md)

The generator creates a new directory and refuses existing output. Failure may
leave partial source files; only a completed build writes `recipe.json`. This is
an authoring helper, not cache publication: the shared prebuilder owns validation,
locking and atomic cache publication. The standalone drawing helper always generates
sources. The integrated `paneskin build huawei` entry checks source/toolchain
identities first and skips drawing on a fully verified warm hit. Build identity includes generator,
renderer, artwork and presentation hashes via `build-info.json`.

Complete developer command (creates only a private temporary workspace):

```sh
cd /Users/ghot/repo/own/paneskin &&
huawei_workspace="$(mktemp -d /private/tmp/paneskin-huawei.XXXXXX)" &&
uv run --project tools/prebuild --locked python -m paneskin_prebuild_data.huawei.build \
  --output "$huawei_workspace/source" --scheme dark --layout full &&
uv run --project tools/prebuild --locked paneskin-prebuild build \
  --source "$huawei_workspace/source/recipe.json" --cache "$huawei_workspace/cache"
```

Repeat the final prebuild command to validate and reuse the cache without drawing.
Use `--scheme light` or `--layout mark` with a new generator output directory for
other candidates. Neither command activates terminal output or a user theme.

Verification covers both palettes/layouts outside the checkout, cold/warm cache
reuse, complete PNG checks and Rust inspection of all four generated artifacts.
Keyframe tests cover cursor timing, settled joins, active sheen, palette, scale,
random-access sampling and returned-frame isolation. The evidence includes a
[contact sheet](../../docs/evidence/huawei-prebuild-2026-11-25/intro-contact.png).
The sheet omits native copy and application UI; full terminal acceptance remains.

## Native copy integration checkpoint

The experimental Rust content module reads the packaged presentation record for
both applications, both languages and both palettes. It uses `header` for the
interface title and does not change the terminal window title. The native copy
sampler produces plain style spans without terminal commands. Source tracking,
bold slogan, accented platform rules and per-line reveal delays are retained.

Copy uses the same paused logical time as artwork. It first reveals after 2.95 s,
is complete at 4.05 s and begins its first sheen at 10.95 s. With intro disabled,
copy is complete immediately and the first sheen begins at 8 s. Quiet periods
schedule only their next meaningful transition. A late callback schedules the
next original sample boundary; this corrects deadline drift in the source helper
without changing the sampled colors. Overwide copy is rejected as one group.

These are internal content/timing components. CLI locale/palette selection,
layout-tier admission, terminal width agreement and actual native text drawing
are still pending. The returned widths do not prove how a terminal displays
ambiguous-width characters such as `·` and `─`.
[Verification](../../docs/evidence/huawei-content-2026-11-25/verification.json)
