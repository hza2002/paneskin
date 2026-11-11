# Staged development

2026-11-11: the product owner accepted staged development, agent delegation and
agent-led review, then authorized cleanup, a baseline commit and implementation.
This authorizes work under the accepted architecture; it does not certify runtime
performance or imply permission to publish a release.

## Milestones

1. Foundation: two-crate workspace, minimal CLI, isolated PTY lifecycle and forwarding,
   terminal restoration, diagnostics. Review byte preservation, bounded I/O, exits,
   signals and failures before adding decoration. Do not advertise a partial proxy.
2. Terminal capability: static image and strict two-slot playback in controlled
   fixtures; verify cursor preservation, tmux coexistence, cleanup and input latency.
3. Product integration: both adapters, bindings, prebuild/cache, intro/idle lifecycle,
   repair and diagnostic commands. Complete acceptance mapping and negative cases.
4. Experience review: runnable examples and measured/visual evidence for the owner
   to judge native-feeling motion and visual quality.

Independent work may run in subagents with explicit file ownership. The primary
agent reviews changes and runs integration checks; subagent completion is not
acceptance. Combine small steps where separate reviews add no value. Continue
without routine owner approval; escalate scope/architecture/experience tradeoffs.

## Starting baseline

Preserve research reports and raw evidence at existing paths so citations remain
valid. They concern the old prototype and are not executable implementation plans.
The current contract is 02, architecture 07, acceptance 05/08. Reference proposals
are engineering input, not individually approved public schemas.

Commit the documentation-only baseline before code. Later commits describe their
actual tested scope. A workspace/CLI bootstrap is not the completed foundation
milestone. Keep unimplemented commands absent rather than claiming success.

## Engineering decisions

Use installed, pinned Rust 1.98.0 / Edition 2024 initially; verify dependencies and
licenses when adding them. Keep the application unpublished until license and
release choices are made. Introduce mature dependencies only as their code paths
are implemented. Toolchain changes require checks, not a new product approval.

For each milestone record changes, commands/results, known limitations and pending
real-terminal checks. No test may mutate the user's active terminal or old repository.
