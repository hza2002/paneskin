# V1 acceptance

These are the minimum conditions for a useful v2 vertical slice. They are not a
complete product roadmap. Each item needs evidence in the new repository, not a
reference to old behavior alone.

## A. Coexistence

- [ ] Wrap Claude Code or Codex through a PTY without changing input or non-target
      output; only explicitly authorized adapter targets may be replaced (D49).
- [ ] Theme work is bounded and added application latency meets validated limits
      against the same-path baseline (D61); stale theme frames may be dropped.
- [ ] Visible animation pacing, flicker and pause/resume transitions meet native-feeling
      visual acceptance; host-sent fps alone is insufficient evidence.
- [ ] Unsuitable tmux configuration uses verified static fallback or hides decoration,
      preserves user configuration and reports the reason/action after exit (D62).
- [ ] Cursor, selection, scroll, alternate screen and synchronized updates
      remain correct.
- [ ] Replies reliably attributable to PaneSkin queries are consumed by PaneSkin;
      application-query replies reach the application. Ambiguous input is not stolen.
- [ ] Hide/restore, pane switch, detach/attach and resize do not corrupt content.

## B. Safe space

- [ ] Adapter identifies Claude/Codex decorative slots and protected content.
- [ ] Unsupported applications or failed recognition do not activate generic decoration.
- [ ] A test adapter can use the existing contract without application-specific changes
      to Session, Presentation, Assets or transport; Claude/Codex remain the only V1 applications.
- [ ] If no stable safe region exists, no theme is shown and the app is normal.
- [ ] Theme layers are clipped to the approved region and never cover input,
      prompt, status, errors or menus.

## C. Theme and scene

- [ ] Multi-layer scene with independent components, z-order and visibility.
- [ ] High-reference masters; contain scaling; no per-size generation.
- [ ] Static component, intro and idle playback.
- [ ] Warm prebuild has no runtime theme rendering, PNG encoding or generation.
- [ ] Resize is generation-free and uses a settled scene transaction.
- [ ] A composed single-image fallback exists for unstable multi-placement.

## D. Playback

- [ ] Two-slot host-driven playback, writing the non-current slot then selecting.
- [ ] No visible residual/ghosting at accepted rates in the target environment.
- [ ] 60fps accepted; 120fps accepted only where measured stable.
- [ ] Effective fps is min(requested, native, terminal, host/transport).
- [ ] Requests above the effective ceiling produce a visible notice, not silent
      degradation.
- [ ] Intro 60 / idle 30 defaults; theme/user override works within native caps.

## E. Transport and failure

- [ ] Ghostty + tmux passthrough path works; native tmux path does not receive
      unsupported KGP actions.
- [ ] `allow-passthrough` is not changed automatically.
- [ ] SSH selects a conservative profile and notifies.
- [ ] Theme failure, layer failure and capability failure leave the app usable.
- [ ] Failure notice is visible or reported after exit without corrupting agent
      output.
- [ ] No global image deletion; only owned image/placement IDs are removed.

## F. Resources and quality

- [ ] Terminal memory bounded by two frames per animated layer plus static
      layers; measured.
- [ ] Host queue and cache bounded; no unbounded frame accumulation.
- [ ] Long-running idle does not leak images, placements or memory.
- [ ] Visual acceptance: static, intro, idle, resize, small/large panes,
      extreme aspect, light/dark, tmux/direct.
- [ ] Code condensation is either display-space-correct or its pattern change
      is explicitly accepted.

## G. Prebuild and recovery

- [ ] Theme installation/update prepares static, intro and idle assets.
- [ ] With a valid cache, playback works without Python or theme-code execution.
- [ ] Missing/invalid cache leaves the application usable, hides the theme and
      reports a repair command; application startup never triggers a build.
- [ ] Health checking reports cache validity and missing build prerequisites
      without running theme code or automatically changing configuration.
- [ ] One explicit command prepares/repairs a theme cache; failure is reported
      without publishing a partial cache. Repeating it reuses valid results.
- [ ] Resize and lower playback fps cause no frame generation or encoding.
- [ ] Interrupted intro resumes its paused timeline after safe space stabilizes.
- [ ] Composition fallback uses prebuilt assets; unavailable fallback hides
      decoration with a notice, without runtime rendering.
- [ ] Shrinking safe space selects declared layout tiers and hides components
      by priority. Below the main component's minimum readable size, the whole
      theme is hidden. Tier changes neither generate frames nor cover protected
      content; remaining components preserve their aspect ratios.

## H. Diagnostics and CLI

- [ ] Theme checks and diagnostics do not gate wrapped-application startup or
      inject diagnostic text into the running TUI.
- [ ] After terminal restoration, outstanding theme failures produce a clearly
      identified summary with a next action and session log reference.
- [ ] Standalone diagnostic/build commands report actionable errors directly;
      detailed causes are available in bounded structured local logs.
- [ ] Human-readable and machine-readable diagnostics identify the same failure
      and session. Logging excludes application input/output and secrets by
      default; log saturation or storage failure does not block application I/O.
- [ ] Wrapping preserves the application's exit status despite theme failure;
      standalone commands use documented exit codes and output streams.

## I. Playback resolution variants

- [ ] High-reference masters produce a finite prebuilt variant set; runtime
      selects a suitable existing variant without rendering/resampling pixels.
- [ ] Resize can change source variant without building caches or restarting
      the clip. Near-boundary resize does not cause repeated variant switching.
- [ ] Visual checks cover pixel-art alignment/scaling, illustration contain
      scaling and text readability independently of resolution-tier selection.
- [ ] Variant selection and resource estimates use decoded source dimensions,
      not compressed PNG bytes or only the on-screen placement dimensions.
- [ ] Unmet quality/resource requirements produce the agreed failure behavior
      and diagnostics; no silent quality downgrade.

## Out of scope for V1 acceptance

- Every terminal and every TUI.
- Arbitrary content replacement.
- Large native frameset.
- 144fps on a 120Hz display.
- Sixel/WezTerm/iTerm2 coverage unless the architect adds it with a measured
  need.
- Automatic tmux configuration changes.

## Evidence artifacts

- test output and environment;
- terminal probe logs and visual observations;
- frame-rate and memory measurements;
- failure/fallback recordings;
- cached scene and prebuild artifacts with version/hash.

## J. Adapter-scoped replacement (D49)

- [ ] Claude/Codex icon and header-text targets can use user/theme replacements;
      ordinary transcript mentions and unrelated functional content remain intact.
- [ ] Replacement and image decoration can be enabled/disabled independently.
- [ ] Split sequences, UTF-8, wide/combining characters, redraws, and ambiguous
      matches preserve cursor/layout correctness; unsupported replacements report
      a useful reason and preserve the original target.
- [ ] Recognition observes original application semantics; decoration safety also
      accounts for the actual transformed display and its occupied cells.
- [ ] Candidate matching has bounded storage and waiting time; timeout/failure/EOF
      forwards held original bytes exactly once, without blocking on image work.
- [ ] Noninteractive/machine output bypasses visual replacement by default.
- [ ] Exact target inventory, terminal-title scope and overlong-content behavior
      receive format/product review before implementation. D64 confirms
      `logo`/`title`/`decoration`, excludes window-title changes and preserves
      original text on overflow; full author-format review remains separate.

## K. Unified bindings (D50)

- [ ] Text/icon replacement and image/animation decoration use the same public
      target-to-content configuration; layout is optional, not a mode selector.
- [ ] Theme defaults and user overrides use the same structure and documented
      precedence; safety/protocol validation remains independent of precedence.
- [ ] Bindings follow identified application targets through redraw/resize;
      unavailable targets retain configuration and expose an inactive reason.
- [ ] Unsupported target/content combinations report a specific conflict;
      simple text changes do not require image caches or graphics capability.

## L. Application-independent core (D51)

- [ ] Application recognition is outside generic core/platform; adapters and
      themes have no direct calls or dependencies on each other.
- [ ] Shared target contracts express allowed replacement, geometry, constraints
      and validity; generic content alone never grants modification authority.
- [ ] A third TUI fixture adapter can use existing capabilities without adding
      application-specific branches to core, cache, playback or transport.

## M. Adapter and theme selection (D52–D54)

- [ ] Executable/argument matching selects adapter candidates; help/version and
      machine-output modes bypass visual changes, and explicit adapter selection
      still requires actual target recognition.
- [ ] Single-application and multi-application themes use the same package model;
      shared assets are reused without forcing shared application layouts.
- [ ] Explicit selection never substitutes another theme. Random selection stays
      inside the eligible requested set and happens once per session.
- [ ] Empty candidates, incompatible contracts and missing required caches leave
      the application running with actionable diagnostics; selection does not
      gate application startup or execute a builder.
- [ ] Temporary target absence, resize, pause/resume and later capability/frame
      failures do not reroll the theme; text-only bindings need no image cache.

## N. Original-content references (D57, D66)

- [ ] Theme assets and supported original text/character-icon content use the same
      binding model; adapters extract content, themes specify layout, core presents.
- [ ] Original-content references resolve against original application observation,
      carry validity, and never execute arbitrary captured terminal control sequences.
- [ ] Reuse preserves the source. Relocation requires separately validated source
      suppression/redraw handling; no readable target implicitly grants erase rights.
- [ ] Reuse preserves supported basic styles by default; explicit theme overrides
      take precedence without replaying captured ANSI (D66).
- [ ] Source updates/invalidation, partial redraw, stale references and failed
      destination validation preserve unrelated application content and input.

## O. Intro-only completion (D65)

- [ ] Intro-only playback holds its final frame without advancing or restarting;
      hiding, invalidation and resource release still apply.
