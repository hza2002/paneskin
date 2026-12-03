# Confirmed decisions

Captured 2026-10-31. Product-owner decisions are marked **LOCKED**. Engineering
consequences derived from evidence are marked **DERIVED** and may be revised by
the architect only with evidence and an explicit note.

## A. Product and scope

| ID | Decision | Status |
|---|---|---|
| D1 | PaneSkin is an outer display/theme layer around an existing TUI; the wrapped application keeps ownership of input, cursor, selection and functional content. | LOCKED |
| D2 | V1 targets known Claude Code/Codex adapters **and** a generic stable-blank-space fallback. | SUPERSEDED by D60 |
| D3 | Only decorative slots may be themed/replaced. Input, prompts, status, errors and menus are protected. | LOCKED |
| D4 | The project is a new repository; the old Agent Bloom repository is reference/fallback, not the target. | LOCKED |
| D5 | Working name: **PaneSkin**. Final naming still needs GitHub/domain/trademark checks. | LOCKED (working) |
| D6 | One project name is sufficient; theme packages are named by their own brand. A separate theme-family brand is not required. | LOCKED (direction) |
| D7 | V1 terminal/transport scope: Ghostty + tmux locally, SSH with automatic downgrade and explicit notice. Other terminals are later. | LOCKED |
| D8 | V1 runtime uses multiple independent placements (layers), not only a single composed image. | LOCKED |

## B. Stack and boundaries

| ID | Decision | Status |
|---|---|---|
| D9 | Rust owns the runtime: PTY, terminal state, scheduling, scene/layer lifecycle, KGP, playback. | LOCKED |
| D10 | Python is an independent prebuild/authoring tool only. It is not a runtime dependency. | LOCKED |
| D11 | Themes may execute Python during prebuild. Runtime reads declarative manifests and prebuilt caches; it does not execute theme code. | LOCKED |
| D12 | Prebuilt frames are generated locally; they are not required inside every theme package. | LOCKED |
| D13 | Theme code is trusted at prebuild time; third-party themes remain a trust boundary to document. | LOCKED |

## C. Geometry and assets

| ID | Decision | Status |
|---|---|---|
| D14 | Use high-reference masters and `contain` scaling for display; do not prebuild one sequence per exact pane size. | LOCKED |
| D15 | Resize must not trigger per-size theme generation. Placement/scale changes only. | LOCKED |
| D16 | Accept letterboxing rather than stretch or crop. | LOCKED |
| D17 | The theme data model contains independent components; V1 runtime renders them as independent layers. | LOCKED |
| D18 | Finite composition/layout tiers are allowed as a fallback or simplification; they are not the only data model. | DERIVED |

## D. Playback and frame rate

| ID | Decision | Status |
|---|---|---|
| D19 | Prebuild lossless PNG frames; do not use lossy compression for the primary path. | LOCKED |
| D20 | Playback is host-driven: write the non-current KGP slot, then select it. | LOCKED |
| D21 | Do not use a full native frameset for large hero animation. | LOCKED |
| D22 | Do not use image+placement swapping as the primary path; it flashed in testing. | DERIVED |
| D23 | Each animated layer retains at most two terminal frames; total memory is bounded by animated-layer count. | DERIVED |
| D24 | Frame-rate defaults: intro 60, idle 30. Themes declare `native_fps` and `recommended_fps`; users may override within the native ceiling. | LOCKED |
| D25 | Effective frame rate is the minimum of requested, theme/source, terminal/display capability and host/transport capability. | LOCKED |
| D26 | Do not silently degrade. If the requested rate/size cannot be met, report it and ask the user to change configuration. | LOCKED |
| D27 | 120Hz displays cap at 120; 144 is only meaningful on a supporting display. | OBSERVED / LOCKED direction |
| D28 | A warm prebuild must play without runtime theme rendering, PNG encoding or generation. | LOCKED |

## E. Transport and failure

| ID | Decision | Status |
|---|---|---|
| D29 | tmux passthrough is the primary KGP path. Native tmux static subset is a fallback; do not auto-change user tmux config. | LOCKED |
| D30 | SSH defaults to lower frame rate/static and must notify. No large-image high-fps promise over WAN. | LOCKED |
| D31 | A theme or layer failure must not affect agent input/output; fallback or disable with a clear notice. | LOCKED |
| D32 | Per-layer failure should hide that layer rather than corrupt the whole scene, where feasible. | DERIVED |
| D33 | Do not assume a terminal supports a KGP action from its name; probe/verify. | DERIVED |
| D34 | Multi-placement resize must be transactional: withdraw, settle, then re-place as one scene. Immediate per-layer re-placement is not acceptable. | OBSERVED / DERIVED |

## F. Follow-up product decisions

Confirmed in the design discussion following the cache-build investigation.
These clarify the earlier contract; implementation has not been approved.

| ID | Decision | Status |
|---|---|---|
| D35 | When local rate/size capability cannot meet the request, pause the affected animation and prompt for configuration changes; keep the application running. SSH retains the automatic conservative profile and notice in D30. | LOCKED |
| D36 | Accept master-space code-condensation pattern differences after scaling, subject to visual acceptance. A display-space overlay is not required. | LOCKED |
| D37 | Unstable multi-placement may fall back to a prebuilt finite composition/layout tier. If no usable fallback cache exists, hide decoration and notify. No runtime composition/rendering is introduced. | LOCKED |
| D38 | An interrupted intro pauses its playback time. After visibility and a stable safe region return, resume from the paused position; do not restart or skip to idle. Resize does not regenerate frames. | LOCKED |
| D39 | Prepare static components, intro and idle during theme installation/update. Normal application startup only validates and plays existing caches. Resize and lower playback fps reuse the same native-frame cache. | LOCKED |
| D40 | If a usable theme cache is missing or invalid at application startup, run the application normally, hide the theme and report how to repair it. Do not automatically build synchronously or in the background during application use. | LOCKED |
| D41 | Provide a health-check command and a one-command prebuild/repair entry point. Playback remains independent of Python; building may require the separate Python toolchain. Exact command spelling and diagnostic schema belong to the design. | LOCKED |
| D42 | Themes declare component priorities, finite layout tiers and minimum readable display sizes. The host selects a tier for the approved safe region, hides lower-priority components as space decreases, and hides the whole theme if the main component cannot fit at its minimum size. Scale proportionally within a tier; never crop, occupy protected content or build caches when changing tiers. | LOCKED |
| D43 | Diagnostics must not delay application startup or destabilize its running display. Users must receive clearly identified, concise and actionable failure summaries; details belong in persistent logs. Reporting after application exit is accepted. Define safe reporting points without injecting diagnostic text into the running TUI. | LOCKED |
| D44 | Provide structured, bounded local logging and fast human/agent investigation tools. Brief errors should identify the problem and next action and link to detailed session diagnostics. | LOCKED |
| D45 | Prefer established, maintained libraries/frameworks for CLI, logging and other standard infrastructure instead of custom equivalents. Design commands around established CLI conventions. Evaluate license, suitability and dependency cost; this does not override the existing restrictions on TUI frameworks, terminal emulators, codecs or heavy native dependencies. | LOCKED |
| D46 | Preserve high-reference masters and prebuild a finite set of playback-resolution variants per component/clip. Runtime selects the smallest suitable existing variant for the display and quality requirements; it does not generate or resample pixels. Resize may switch variants while preserving playback time, but never builds an exact-size cache. This clarifies D14/D15/D39: reuse the prebuilt cache set, not necessarily a single raster size. | LOCKED |
| D47 | Resolution variants and layout tiers are distinct. Placement/pixel alignment and component-specific clarity rules remain required; variants do not guarantee pixel-perfect output under arbitrary scaling. Pixel-art components should prefer 1:1/integer scaling, ordinary illustrations may use proportional contain scaling, and host-native text follows the terminal cell grid. Exact variant dimensions and selection thresholds require visual/resource validation; inability to meet quality or resource requirements follows D35/D43 rather than silent degradation. | LOCKED |

Evidence: `cache-build-investigation-report.md` and its raw artifacts. Those
measurements concern the old Python pipeline, not PaneSkin runtime performance.
The PTY proxy's separate-process `build_seconds` includes time until the test
window ends; it is not a valid build-completion timing measurement.

## G. Concurrent application and decoration updates

| ID | Decision | Status |
|---|---|---|
| D48 | Application updates and decorative animation may continue concurrently while the approved region remains safe and transport performance is sufficient. Application activity alone is not a pause condition. Use bounded, fair scheduling that prioritizes application responsiveness without indefinitely starving animation during continuous output; transient congestion may discard stale animation frames. Region invalidation withdraws affected decoration; sustained capability shortfall follows D35. Numeric latency limits and automatic recovery after sustained shortfall remain open. | LOCKED |

## H. Adapter-scoped content replacement

| ID | Decision | Status |
|---|---|---|
| D49 | Application icon and text replacement is a core capability, alongside decorative overlays. Application adapters identify explicit targets and context; users/themes supply replacement content. Replacement and region decoration are decoupled and independently disableable. Non-target output and all application input remain intact; uncertain matches preserve the original. This clarifies D1/D3: explicitly authorized display targets may be replaced, while unrelated functional content remains protected. It supersedes the earlier blanket interpretation that all application text is immutable; it does not authorize arbitrary global transcript replacement. | LOCKED |

## I. Unified user interface

| ID | Decision | Status |
|---|---|---|
| D50 | Expose one target-to-content binding model for icon/text replacement and region decoration. Layout is optional configuration, not separate user modes or APIs. Adapters identify targets and constraints; users/themes choose content; the host chooses execution mechanisms. Themes provide default bindings, and user overrides use the same interface. Precedence is user override > theme default > adapter default layout; safety/protocol constraints are validated separately and cannot be overridden by precedence. Bindings follow application targets by default. Unavailable targets retain their configuration and activate when reliably identified; diagnostics explain inactive bindings. Public field names/serialization remain subject to schema review. | LOCKED |

## J. Application-independent core

| ID | Decision | Status |
|---|---|---|
| D51 | Application-specific recognition belongs to adapters outside the generic core. Adapters supply target contracts (identity, allowed changes, geometry, constraints, validity); themes independently supply content and layout intent. The host connects both through the shared contract, without direct theme↔adapter calls or dependencies. Core validates and composes generic text/image/animation content into presentation plans; composition is layout, not an application-specific render type. Neither core nor transport contains Claude/Codex-specific branches. | LOCKED |

## K. Theme applicability and selection

| ID | Decision | Status |
|---|---|---|
| D52 | Each supported TUI has an adapter. A theme may support one or several adapters through application-specific bindings while sharing assets; cross-application support is optional. Themes declare adapter-contract compatibility, not application-version matching rules. Generic bindings are optional and must not be inferred from another application's layout. | LOCKED |
| D53 | Select adapter candidates from the executable and arguments, including interactive versus help/version/machine-output modes. Actual interface recognition is required before modifying targets. Ambiguous wrappers/custom executable names may use an explicit adapter override; do not interpret arbitrary shell scripts to guess intent. | LOCKED |
| D54 | Theme candidates are the intersection of the user's requested scope, adapter/contract compatibility and valid required caches. Explicit theme selection never silently substitutes another theme; random selection chooses once per session from eligible candidates. An empty set leaves the application running and reports why no theme is active. Temporary target absence or insufficient space is not a selection failure. Resize/pause/resume or later capability failure does not reroll the theme. Selection/cache work does not gate application startup (D40/D43). | LOCKED |

On 2026-12-03 the owner chose random selection as the launch default.
Omitting `--theme` gives every eligible built-in theme an equal chance.
`--theme <name>` pins that launch to one theme.

## L. Initial coverage and extension boundary

| ID | Decision | Status |
|---|---|---|
| D55 | The first release supports both Claude and Codex; the product owner considers their requirements sufficiently similar to develop together. Internal validation may be staged, but one application is not deferred out of first-release scope. | LOCKED |
| D56 | First-release adapters are built in. Layering must keep themes independently installable and make future external adapters feasible without rewriting core. No external adapter ABI/loading mechanism is approved yet; implementation language, trust boundary and compatibility costs require design before claiming easy externalization. | LOCKED |

## M. Original content as a source (2026-11-02)

| ID | Decision | Status |
|---|---|---|
| D57 | Recognized original application content is a source in the same content model as theme assets, not a separate movement/rendering interface. Adapters return supported structured content plus source scope and validity; themes choose content and layout, and core validates/presents it. Do not replay arbitrary captured ANSI. Initially validate explicit title text and character icons, not arbitrary screen-region relocation. Reuse preserves the source; moving additionally requires authorized source suppression and redraw handling. Generic application reflow is not part of this decision. | LOCKED |

Source-suppression mechanics and the exact supported structured-content subset
remain design/verification gates. Accepting this model does not authorize implementation
or promise arbitrary relocation of interactive application controls.

## N. Target identity and lifecycle (2026-11-11)

| ID | Decision | Status |
|---|---|---|
| D58 | Bindings address stable semantic target names, not screen coordinates. Adapters identify logical continuity and report current instances, original content and geometry; Session validates authority and rejects stale commits. Temporary absence preserves configuration and pauses associated animation; reliable return of the same target resumes its progress using fresh authorization. Unknown target names are configuration diagnostics, not temporary absence. Original-content updates invalidate pending stale content. Recognition and content references use the original application view, never themed output. Themes do not manage epochs, revocation tokens or lifecycle scripts. | LOCKED |

Acceptance of this behavior does not authorize implementation.

## O. Playback synchronization scope (2026-11-11)

| ID | Decision | Status |
|---|---|---|
| D59 | Independent target bindings retain independent playback progress and pause/resume independently. Components within one composite binding share effective playback time: shorter intros hold their final frame until the longest intro finishes, then enter idle together, with each idle using its own period. Whole-session hiding or resize pauses all affected playback. Shared time does not imply shared failure: optional failed components may be hidden independently; a missing necessary component that invalidates the composition hides the composition under D42. V1 adds no public clock names, synchronization groups or cross-target dependency configuration. | LOCKED |

## P. Supported applications and reusable core (2026-11-11)

| ID | Decision | Status |
|---|---|---|
| D60 | V1 supports only Codex CLI and Claude Code CLI. There is no generic blank-space fallback for unsupported applications or failed recognition. The core remains application-independent: additional applications should integrate through their own adapters using the existing observation, target/content, presentation and safety contracts, without application-specific changes to core or transport. Shared blank-space/geometry checks remain reusable adapter support, not independent semantic authorization. This supersedes D2 and removes generic bindings from V1 scope in D52; independently authored themes still declare compatible adapters. | LOCKED |

Extension acceptance checks adapter-only integration within the supported terminal
and content capabilities. A new terminal protocol or rendering primitive is a
separate capability extension, not an application-specific core branch. D56's
external adapter loading/ABI boundary remains unchanged.

## Q. Responsiveness, fallback and native-feeling motion (2026-11-11)

| ID | Decision | Status |
|---|---|---|
| D61 | Application responsiveness takes priority; theme queues and non-preemptible transport work must be bounded and added latency measured against the same-path baseline. This replaces absolute zero-added-delay wording in constraints and acceptance. Candidate acceptance targets are p95 added latency ≤5ms and p99 ≤16ms, pending measurement and final thresholds, not measured guarantees. The experience should feel native: assess visible motion pacing, flicker, input response and pause/resume transitions, not host-sent fps alone. | LOCKED |
| D62 | When tmux configuration does not meet verified animation requirements, do not change user configuration automatically. Use only a verified safe static fallback; otherwise hide decoration. Explain the limitation and corrective action after application exit. Animation requires the relevant validated conditions. This is an explicit configuration/capability fallback, not permission for silent adaptive frame-rate reduction under D35. | LOCKED |

## R. Sustained performance failure and defaults (2026-11-11)

| ID | Decision | Status |
|---|---|---|
| D63 | Transient congestion drops stale animation frames and continues without treating each missed frame as a fault. Sustained local inability to meet requested rate/quality pauses the affected animation for the current session, with actionable diagnostics; no automatic performance-recovery retries or silent frame-rate/quality reduction in V1. Users adjust configuration and run again. Ordinary visibility/target/resize pauses still resume under D38/D58/D59, but those events must not clear a performance-failure pause. Defaults must be validated for stable normal use in the target environment: frequent pauses under representative default workloads indicate a default/implementation failure, not acceptable routine user tuning. Sustained-failure thresholds require new-runtime measurements. | LOCKED |

## S. V1 target names and text overflow (2026-11-12)

| ID | Decision | Status |
|---|---|---|
| D64 | V1 exposes `logo` for the application mark, `title` for the in-interface application name, and `decoration` for adapter-confirmed decorative space. V1 does not modify the terminal window title. Replacement text that does not fit retains the original text, disables only that binding and produces an actionable post-exit notice with diagnostic details; no automatic truncation or encroachment on protected content. Recognition and runtime safety gates remain required. | LOCKED |

The owner explicitly accepted the recommended rules in
`reference/adapter-target-review.md`. This freezes these user-visible semantics,
not the complete theme serialization or unmeasured terminal capabilities.

## T. Animation end and original-content style (2026-11-25)

| ID | Decision | Status |
|---|---|---|
| D65 | An intro-only animation holds its final frame after playback ends. Normal hiding, invalidation and resource-release rules still apply; finishing an intro does not grant continued display authority. | LOCKED |
| D66 | Original-content reuse preserves text and supported basic styles by default; a theme may explicitly override styles. Content remains structured, never replayed captured ANSI. The supported style subset and unsupported-style handling require engineering specification and validation, not a promise of arbitrary terminal-effect reproduction. Source invalidation prevents stale reuse, and reuse does not erase the original. | LOCKED |

The owner accepted both recommendations in `reference/theme-format-review.md` §6.
This confirms visible behavior, not the complete public author format.

## U. First built-in theme (2026-11-25)

| ID | Decision | Status |
|---|---|---|
| D67 | Huawei is the first built-in PaneSkin theme. Preserve its existing artwork, entrance/idle identity and application-specific presentation while adapting execution to the accepted prebuild/runtime architecture. It must support both Claude and Codex; this choice does not waive safety, resource or visual acceptance gates. | LOCKED |

## V. Owned-window experience checkpoint (2026-11-25)

| ID | Decision | Status |
|---|---|---|
| D68 | Add an explicit experimental entry in a fresh, exclusively owned direct Ghostty window to validate Huawei with real Claude/Codex. The owner accepted this real-test path. It may reset that dedicated surface before application startup; ordinary wrapping keeps its transparent startup. This is an additional validation path, not a reduction of final Ghostty + tmux support or the animation/replacement requirements. | LOCKED |

### Verified title overlay in the dedicated window (2026-11-28)

| ID | Decision | Status |
|---|---|---|
| D69 | In the explicitly owned direct Ghostty window, a separately verified overlay may display the authored interface title over the recognized application title. Preserve the original content underneath and the native window title. Require proof of the target, fit and safe withdrawal. If any proof is missing, show the original. | LOCKED |

### Image IDs in a shared tmux client

| ID | Decision | Status |
|---|---|---|
| D70 | Enable themes by default in supported tmux panes once the pane renderer passes its acceptance checks. Coordinate live IDs among local PaneSkin sessions and randomly choose nonzero 32-bit image IDs. The owner accepts the residual risk of accidental collisions with unrelated graphics programs sharing a terminal. Keep image IDs stable across animation frames. All existing input, region and cleanup rules still apply. | LOCKED |

### Verified interface titles in shared tmux panes (2026-11-28)

| ID | Decision | Status |
|---|---|---|
| D71 | Extend D69 to ordinary supported tmux panes for both Codex and Claude. Show the theme's interface title only while the adapter identifies the original title, the replacement fits inside that target, and the renderer can restore the original cells and their styles. Preserve the native window title. | LOCKED |

## W. Explicitly rejected

- Arbitrary content replacement across TUIs.
- Full native frameset for large animations.
- Image+placement swap as the main playback path.
- Sixel for high-fps large animation.
- Per-exact-size prebuilt videos.
- Silent capability downgrade.
- TUI frameworks, Textual/Ink/Bubble Tea as the runtime.
- Copying GPL/LGPL code into the runtime.
