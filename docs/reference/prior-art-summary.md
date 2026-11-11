# Terminal animation prior art — condensed

Full research: `/Users/ghot/repo/own/agent-bloom/docs/terminal-animation-prior-art.md`
(2026-10-31). This page is the short, decision-oriented version.

## Main finding

Terminal animation is not one capability. It is a combination of display
primitive (cells/images), time ownership (host/terminal), composition, geometry
and transport. No mature project provides a complete portable solution for
large, high-quality, high-fps images around an existing TUI.

## Projects worth referencing

- **dsh-TUI**: precomputed ANSI/PNG frames, pure time selection, fixed cell
  boxes, PTY backlog and bounded image caches. It avoids per-size artifacts by
  fixing logical boxes, not by solving exact-size animation.
- **notcurses**: client-driven planes/sprixels, KGP/Sixel, FFmpeg video; strong
  rendering reference, too heavy as a runtime dependency.
- **chafa**: protocol selection, tmux/terminal probing, two-placement rotation;
  no backpressure; LGPL.
- **timg**: bounded write queue, writer thread, absolute timeline, stale-frame
  skipping, control-frame priority; GPL, design reference only.
- **mpv terminal output**: in-flight swapchain, blocking acquire, whole-frame
  writes; GPL, design reference only.
- **ratatui / ratatui-image**: cell diff, protocol picker, stale encode request
  handling; not an image animation engine.
- **Textual/Ink/Bubble Tea**: UI animation frameworks; do not use as the hero
  player or terminal owner.

## Protocol facts

- KGP supports animation frames and terminal-side control, but support is
  uneven. Native framesets store decoded frames and are memory-heavy.
- Ghostty's current development version supports KGP animation; older versions
  cannot be assumed.
- tmux 3.8's native KGP path is a static subset: it rejects `a=f`, `a=a`,
  `a=c` and non-zero unicode-placeholder/relative-placement fields. These need
  passthrough.
- iTerm2 has static KGP and animated GIF, not arbitrary KGP animation.
- Sixel has no native timing; it is a client-driven static raster format.

## Patterns to borrow

- one writer and bounded output queue;
- absolute monotonic deadlines;
- drop stale animation frames, never control frames;
- whole-frame writes;
- content-addressed caches with bounded eviction;
- explicit capability probes and fallback;
- precompute frames, pure time selection;
- fixed logical composition/contain scaling.

## Patterns to avoid

- large native framesets;
- image+placement swap as the primary player;
- Sixel for high-fps large animation;
- TUI frameworks as the runtime;
- copying GPL/LGPL implementations;
- silent degradation.

## Implication for PaneSkin

Use a Rust-owned, host-driven two-slot KGP stream of prebuilt lossless frames;
bound terminal memory per animated layer; treat multi-placement as a scene
transaction; keep geometry high-reference with contain scaling; make remote a
conservative profile. Reuse protocols and engineering patterns, not complete
frameworks.
