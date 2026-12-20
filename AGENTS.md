# PaneSkin architect instructions

Documentation-first project. The overall design was accepted for staged development
on 2026-11-11; implementation is authorized under docs/10-development-plan.md.
Changes to product scope or architecture still require review.

## Read order

1. `docs/00-index.md`
2. `docs/01-product-brief.md`
3. `docs/02-confirmed-decisions.md`
4. `docs/03-architecture-constraints.md`
5. `docs/05-acceptance.md`
6. Read `docs/04-runtime-evidence.md` when a claim needs evidence.
7. Use `docs/06-open-questions.md` as the design backlog.
8. Use `docs/reference/legacy-source-map.md` only for a specific question.
   Never read the old repository wholesale.

## Task

Produce a concise v2 design covering:

1. module/crate boundaries and ownership;
2. session, terminal state and safe-region rules;
3. scene/layer protocol, z-order, clipping and atomic resize;
4. Python prebuild ↔ Rust cache contract;
5. playback timeline, two-slot lifecycle and resource budgets;
6. effective frame-rate and capability policy;
7. tmux/SSH/terminal fallback;
8. fail-open and per-layer failure behavior;
9. test matrix and first vertical slice;
10. unresolved choices with the evidence needed to decide them.

Ask the product owner only when the answer changes user-visible behavior,
scope, resource guarantees or the public theme format. Routine engineering
choices inside the locked constraints are yours.

## Hard rules

- `02-confirmed-decisions.md` is the product contract. Do not silently
  redesign it; surface contradictions with evidence.
- Preserve fail-open: a theme or graphics failure must not break the wrapped
  application or its input.
- The old repository is evidence, not a target. Do not copy its protocol or
  runtime structure.
- Do not introduce a TUI framework, terminal emulator, video codec, or heavy
  native dependency without a measured requirement.
- Do not modify `/Users/ghot/repo/archives/agent-bloom`.
- Do not print `.env` contents or secrets.
- Separate facts, observations, inferences and open questions in your output.
- A design that cannot be verified against the acceptance criteria is not
  complete, regardless of elegance.
- Asset-worker file operations and lock acquisition stay off the Session reactor.
  Cache readers must not create lock files or follow symlink path components.
- A worker can retain a shared Poller after its handle is dropped. Before integrating
  it into Session, deregister borrowed event sources before closing their file
  descriptors; do not rely on Poller destruction to establish that ordering.
- The experimental asset-index schema is generated from Rust into the Python
  package data resource. Keep the export check and cross-language fixtures in sync;
  do not edit a second schema copy by hand.
- Prebuild checks must verify every PNG chunk CRC, including IEND. Reference
  replacement is the commit point: a later fsync failure is uncertain durability,
  not evidence that the previous reference remained selected.
- Terminal-work preflight must match the grid library's parser, features, chunking
  and dispatch semantics, including native flag handling and parameter defaults. Syntax
  framing alone is not a work budget or display authorization. Unverified callback
  coverage must not be treated as complete damage or scroll coverage.
- Keep the optional tmux grid encoder, receiver patch and
  `tests/tmux_grid_transaction.py` in sync. A protected session must never
  fall back to raw grid edits. Check ordinary tmux separately.
