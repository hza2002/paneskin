# Huawei — first built-in theme, migration in progress

Selected by the owner on 2026-11-25. The intended PaneSkin ID is `huawei`.
This directory currently preserves source assets and the migration baseline;
it is not yet a runnable theme. Completing the theme includes both Claude and
Codex integration, prebuilt intro/idle playback, native text and visual review.

## Source baseline

The comparison is Agent Bloom's built-in `huawei` and its standalone
`examples/themes/huawei` (`huawei-pixels` 0.3.0). The old repository is read-only.
Its working-tree files, not its HEAD alone, establish the captured source.
`source/provenance.json` records exact file hashes and the original provenance.

The 1600×1272 flower, 1520×256 wordmark and 800×800 badge masters were rasterized
directly from the existing polygon artwork. Low-resolution character-reference
PNGs are not used as production sources. `motion.json` preserves the normalized
petals, origin and full motion bounds. No legacy runtime or protocol code is
copied. `source/presentation.json` is a source-content record, **not** a new public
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

Build self-contained frames and verify deterministic output, cold/warm reuse,
finite tier selection, complete motion bounds and entrance-to-idle continuity.
Compare representative sizes, palette/locale variants and motion keyframes with
the source baseline. Then verify the actual Rust path in both applications,
including input, resize, pause/resume, target invalidation and cleanup. Static PNG
inspection does not replace real-terminal visual acceptance.

Huawei and its logo are trademarks of Huawei; no affiliation or endorsement is
implied. Artwork is inherited from the existing project's polygon asset. Public
redistribution rights and project licensing remain release gates; this migration
does not assert independent permission from the trademark owner.
