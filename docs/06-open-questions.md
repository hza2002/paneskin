# Open questions

These are not decisions. The architect must investigate and propose; the
product owner decides only where user-visible behavior or scope changes.

The integrated 2026-11-07 proposal is in `07-v2-architecture.md`; its section 13
is the current review-gate summary. Earlier options below are research history,
not instructions to introduce custom terminal models or plugin systems.

## 1. Terminal state model

Options: `vte` plus a minimal shadow grid; `avt`; `wezterm-term`; a custom
model. Need to establish license, maintenance, alternate-screen/clear/scroll
fidelity, performance and what is actually required for safe regions. Do not
build a full terminal emulator by default.

## 2. Scene/layer protocol

How are layers identified, ordered, clipped, hidden and replaced? What are the
z/opacity/overlap semantics? How does a scene transaction remain atomic during
resize? D37 fixes the fallback policy: prebuilt finite composition tiers, or
hide and notify when unavailable. D42 fixes space reduction behavior: declared
priorities, finite tiers and minimum readable sizes. Define their schema,
validation and stable tier-selection rules.

## 3. Multi-placement lifecycle

How many animated layers are allowed? Does each animated layer own a two-slot
stream, or can layers share a compositor? What are the resource limits and
failure isolation rules? How are old placements withdrawn without flashing?

## 4. Generic blank-space detection — removed from V1

D60 supersedes the generic fallback requirement. V1 supports Claude Code CLI and
Codex CLI only. Shared geometry/damage checks support application adapters; they
do not independently activate decoration on an unsupported application.

## 5. Adapter boundary

D49/D50 lock a unified target-to-content interface for replacement and decoration.
See `reference/target-binding-contract.md` for proposed semantic targets, built-in
adapter responsibilities, binding merge semantics and lifecycle. Finalize the
public schema, application-scoped overrides and target inventory with fixtures.
No dynamic third-party adapter ABI or executable theme matcher is implied.

## 6. Cache format and versioning

Define the Python→Rust contracts: manifest schema, frame durations, hashes,
dimensions, native/recommended fps, component/layer metadata, cache version and
incompatibility behavior. Decide compression/indexing and eviction policy.
Include the finite resolution variants accepted in D46/D47: shared logical
geometry/timeline, per-variant source dimensions and hashes, and quality rules.
Choose variant sizes, selection thresholds and resize hysteresis from visual
and resource evidence; do not confuse source-resolution tiers with layout tiers.

## 7. Prebuild tooling

D39–D41 fix the workflow: install/update prebuild; missing startup cache hides
the theme with a repair notice, without automatic builds. Provide health-check
and explicit one-command build/repair entry points. Theme code is trusted only
at prebuild time (D13). Define command spelling, prerequisite discovery,
validation, atomic publication and concurrent build handling. How are video/GIF
sources converted, and can trusted prebuilt caches be distributed to users
without Python?

## 8. Frame-rate configuration

D63 resolves recovery policy: ordinary lifecycle pauses resume automatically;
sustained local performance failure pauses affected animation for the session,
without automatic retries or quality reduction. Measurement windows and thresholds
remain engineering validation gates; representative defaults must not pause routinely.

Implement the global/theme/user precedence, native ceiling, terminal refresh
cap, host cap and remote profile. Lower playback fps reuses the native-frame
cache (D39); define invalidation when build inputs change. D35 fixes local
capability-failure behavior. Decide whether a native frameset is ever used for
small layers.

## 9. Code condensation

D36 accepts master-space pattern differences subject to visual acceptance.
Define representative sizes and visual review artifacts; do not introduce a
display-space overlay as an assumed requirement.

## 10. Terminal/SSH matrix

Which terminals/versions are V1? How is SSH detected? What bandwidth/latency
thresholds trigger fallback? Is Sixel needed? Are tmux native paths supported
only as static fallback? Need measurements.

## 11. Name and distribution

Confirm PaneSkin against GitHub organizations, domains and trademark. Decide
crate names, CLI binary, theme package format and whether a trusted prebuilt
cache can be distributed.

## 12. Licensing and dependencies

Choose the project license. Audit Rust/Python dependencies, especially any
GPL/LGPL/unknown-license code. Do not copy old runtime code.

## 13. Old project disposition

Keep the old repository as read-only reference during v2 development. Decide
later whether to archive, migrate tests or retire it. Do not modify it during
design work.

## 14. Application-content relocation versus overlays

Owner requests evaluation, not implementation. Distinguish: (a) moving PaneSkin
content inside authorized display regions, (b) giving the whole child PTY a smaller
rectangular viewport and translating its display, (c) relocating arbitrary application
regions with input/cursor/selection/scroll mapping. These are different capabilities;
(b) does not imply (c). Assess semantic information available, terminal protocols,
mouse coordinates, queries, alternate screen, wrapping and full/incremental redraws.
Compare overlay-only architecture with an explicitly scoped viewport compositor;
do not hide universal reflow behind the existing renderer interface.

Use APOSD information hiding/deep modules to compare designs: what knowledge is
encapsulated, what callers must know, what changes ripple, and whether an added layer
hides real complexity. No crate count or shared-model catch-all is a prerequisite.
D55/D56 fix initial application coverage and built-in adapter direction; external
adapter packaging is a future design boundary, not an already stable plugin ABI.

D57 narrows the relocation direction: original structured content is a reusable
source in the existing binding model. Evaluate source extraction, lifetime and
separately authorized suppression for explicit title/character-icon targets first.
Whole-application viewport composition and arbitrary internal reflow are not required
by this decision; do not broaden the architecture to implement them implicitly.
