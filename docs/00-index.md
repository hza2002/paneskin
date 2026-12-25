# PaneSkin documentation

Documentation-first. Staged development is authorized; see `10-development-plan.md`.

| Label | Meaning |
|---|---|
| **LOCKED** | Confirmed product decision |
| **OBSERVED** | Measured or directly seen in the old project/prototypes |
| **INFERRED** | Engineering conclusion from evidence |
| **OPEN** | Architect must investigate and propose |

## One paragraph

PaneSkin wraps an existing TUI in a PTY, preserves application ownership, and
supports adapter-scoped icon/text replacement and original-content reuse, and
paints multiple decorative image layers into safe terminal space. Themes are
prebuilt by an independent Python tool into lossless PNG caches. Rust streams
prebuilt frames through two KGP slots; the terminal stores at most two frames
per animated layer. It is not a TUI framework, terminal emulator, video player
or arbitrary content rewriter.

## Read by need

| Level | Read | When |
|---|---|---|
| L0 | `README.md`, `AGENTS.md` | Orientation and rules |
| L1 | `01-product-brief.md` | Product scope |
| L1 | `02-confirmed-decisions.md` | Product contract |
| L1 | `03-architecture-constraints.md` | Invariants and shape |
| L1 | `05-acceptance.md` | Definition of done |
| L2 | `04-runtime-evidence.md` | A runtime claim needs evidence |
| L2 | `06-open-questions.md` | Design backlog |
| L2 | `07-v2-architecture.md` | Integrated APOSD review: deep modules, interfaces, ownership and unresolved gates |
| L2 | `08-validation-plan.md` | Acceptance mapping, test matrix and first vertical slice |
| L2 | `11-implementation-status.md` | Actual implemented scope, verification and remaining foundation gates |
| L2 | `12-raster-rollout.md` | Raster selection, playback, KGP encoding and measured work budgets |
| L2 | `13-session-output.md` | Session batch ownership, artwork preflight, writer boundaries and measurements |
| L2 | `10-development-plan.md` | Authorized milestones, review ownership and implementation evidence |
| L2 | `09-design-review.md` | Consolidated architecture review, resolved contradictions and remaining evidence gates |
| L3 | `reference/target-binding-contract.md` | Unified target bindings and adapter contract proposal |
| L3 | `reference/adapter-target-review.md` | Confirmed V1 target names, window-title scope and overlong text behavior (D64) |
| L3 | `reference/replacement-evidence-plan.md` | Byte provenance, recognition/commit timing and safe inline rewrite gates |
| L3 | `reference/theme-format-review.md` | Author-format proposal; confirmed animation-end and original-style behavior (D65/D66) |
| L3 | `reference/toolchain-and-dependencies.md` | Proposed mature dependencies and CI tooling |
| L3 | `reference/job-control-research.md` | Implemented monitor topology, regression evidence and failure boundaries |
| L3 | `reference/runtime-boundaries-research.md` | PTY, scheduling, tmux and protocol evidence |
| L3 | `reference/terminal-safety-research.md` | VT library selection, trust and safe regions |
| L3 | `reference/cache-playback-research.md` | Cache contract, atomic publication and two-slot timeline |
| L3 | `reference/builtin-cache-contract.md` | Implemented built-in source identity, selection publication and cache health scope |
| L3 | `reference/legacy-source-map.md` | Only when a specific old file is needed |
| L3 | `reference/prior-art-summary.md` | Need prior-art context |

Do not read the old repository wholesale. Use the source map and read only the
specific file needed for a question.

## Canonicality

- `02-confirmed-decisions.md` is the product contract.
- The old repository is evidence and a source of terminal edge cases; it is not
  the target architecture and its worktree is dirty.
- `OBSERVED` evidence must name date/environment; single observations are not a
  terminal matrix.
- `OPEN` items are not decisions. Do not implement an option because it appears
  in the backlog.
- `07` and `08` are review proposals, not amendments to locked decisions or
  implementation authorization. Where research alternatives differ, `07` is
  the consolidated proposal; unresolved conflicts remain explicit there.

## Naming

`PaneSkin` is a working name. Exact crates.io/npm/PyPI names were free at
capture time; GitHub, domain and trademark checks remain open.
