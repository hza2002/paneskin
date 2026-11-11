# Architecture constraints

Required properties for the v2 design. This is not a final module layout.

## Boundary

```
wrapped TUI ──PTY──► Rust session / terminal state / single writer
                         ├── safe region + app adapter
                         ├── scene and layer layout
                         ├── prebuilt frame cache
                         └── playback → KGP backend → terminal
```

The wrapped application executable is not modified. PaneSkin observes output,
forwards input, applies adapter-scoped icon/text replacement (D49), and injects
only approved theme output. Non-target bytes remain intact.

## Invariants

1. **One writer.** Agent output, theme graphics and capability replies share one
   serialized path.
2. **Agent priority.** Application responsiveness takes priority. Bound theme
   queues and non-preemptible work; measure added latency against a same-path
   baseline (D61). Stale theme frames may be dropped; application bytes may not.
3. **Host owns the terminal.** Themes provide manifests, assets and scene plans;
   they never write terminal bytes or KGP commands.
4. **Safe region.** Layers are clipped to adapter-identified, Session-validated space.
   Functional content is never covered.
5. **Prebuild/runtime split.** Runtime does not execute theme code, render
   pixels or encode PNG frames.
6. **No per-size generation.** Resize changes layout/placement/scale and may
   select an existing prebuilt resolution variant while preserving playback
   time. It never generates an exact-size sequence or resamples pixels in the
   runtime. Resolution variants are distinct from composition/layout tiers.
7. **Bounded resources.** Terminal frames, host queues, caches and layer count
   have explicit limits.
8. **Fail open.** Theme/layer failure cannot break input, output, cursor,
   alternate screen or the application.
9. **Capability honesty.** Unsupported behavior is reported, not silently
   substituted.
10. **No terminal-name assumptions.** Probe the actual capability path.

## Session

Required:

- PTY proxy with exact input forwarding and output observation;
- minimal VT state: cells, cursor, erase, scroll, alternate screen,
  synchronized updates, resize;
- region ownership and blank/stability tracking;
- visibility/pause/detach handling;
- single-writer queue with control-frame priority;
- query ownership: consume only replies reliably attributable to PaneSkin;
  preserve replies to application queries and do not guess ambiguous input;
- tmux detection and passthrough/native transport choice.

VT model selection is open.

## Scene and layers

```text
Scene
  canvas
  layers[]: id, source, source_rect, dest_rect, z, visible
  copy: host-native text
  fallback: static scene or hidden
```

- Host validates bounds, z-order, overlap, resource ownership and budgets.
- Each animated layer owns at most two terminal frames; each static layer one.
- Theme components map to layers; the theme does not position outside the
  approved scene.
- A layer failure hides that layer, not unrelated layers.
- Resize is a scene transaction: withdraw affected layers, wait for a stable
  region, then re-place.
- Use synchronized update and a settle window where supported; otherwise hide
  during resize.
- A composed single-image fallback is allowed where multi-placement is unstable.

Z-order, alpha and overlap rules are specified in architecture §6; candidate layer
budgets in §9 require measurements before becoming resource guarantees.

## Theme and prebuild

```text
theme.toml        # proposed author format; generated cache remains JSON
  components
  clips { frames, durations, native_fps, recommended_fps }
  layout priorities/tiers
  native copy
assets/high-ref PNG
build.py          # optional, trusted, prebuild only
```

Prebuild output:

```text
cache/<content-hash>/
  manifest.json   # version, master size, components, clips, offsets/hashes
  frames.bin      # lossless PNG frames
```

Runtime validates version, dimensions, hashes and budgets. It never runs
`build.py`. Caches are local and content-addressed.

## Playback and geometry

- High-reference master per component/clip; host `contain` scaling; no stretch
  or crop by default.
- Finite composition tiers may express layout states; not one per exact size.
- Host-driven playback: prebuilt frame → non-current slot → select.
- No large native frameset; no image+placement swap as primary.
- Per clip: `native_fps` hard ceiling, `recommended_fps` default.
- Type defaults: intro 60, idle 30.
- Effective fps = min(user request, clip native, terminal capability,
  host/transport capability).
- Lowering fps selects fewer frames; it does not regenerate.
- Requests above the ceiling produce a visible notice.

Cache publication/versioning and configuration precedence follow architecture
§7/§9 and D50; finite prebuilt composition fallback follows D37. Schema details
are engineering review work, not a new product-policy decision.

## Transport and failure

- V1: Ghostty + tmux locally; SSH with conservative profile and notice.
- Do not send passthrough-only KGP actions into tmux's native parser.
- Do not change `allow-passthrough` automatically.
- Theme failure → disable/fallback; agent unaffected.
- Layer failure → hide layer; report once.
- Capability failure → fallback/no art; report reason.
- Diagnostics: effective fps, drops, cache hits, layer count, memory.
- No secrets, no global image deletion, no automatic tmux config.
