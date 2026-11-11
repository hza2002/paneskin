# Rust workspace

The accepted architecture uses two crates:

- `paneskin-runtime`: application-independent Session, Presentation and Assets.
- `paneskin`: CLI and built-in Codex/Claude adapters.

Add modules when their implementation is needed; do not scaffold empty layers.
See ../docs/10-development-plan.md for staged validation.
