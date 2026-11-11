# Next replacement evidence gate

2026-11-12. Engineering sequence under the accepted architecture; this is not
permission to enable replacement or narrow the V1 text-content contract.

## 1. Identify without modifying

Run Claude/Codex candidate recognition against reviewed fixture snapshots. Keep
candidate text/rectangles distinct from trusted source ranges and RegionLease.
Reject menus, trust dialogs, ambiguous headers and unavailable geometry. Initial
screen and resize uncertainty remain; a matching title never clears them.

Then use the same pinned vte parser/profile as the prediction model to classify
source operations and retain bounded byte provenance. Unknown operations, resize
and observation loss invalidate the source interpretation. Start with conservative
whole-viewport invalidation; do not claim exact damage or D48 behavior. `CSI 2J`
erases cells but does not establish origin, margins, charset or saved-cursor state;
a reset-looking sequence is not blanket trust recovery.

Measure on controlled Session replay: source target arrival, context confirmation,
writer committed offset, and candidate range still held. Source read timestamps
are not commit timestamps. Report separately the opportunities still uncommitted,
those needing a later natural redraw, and those consistently recognized too late.
Only then choose a bounded holding budget and measure its added latency.

### Byte matches do not identify a visible header's source

A direct brand-word run in output history is only possibly relevant. Uniqueness
or temporal proximity does not prove it produced the visible header: intervening
writes, scrolling and redraw may have replaced it. Without cell provenance, do
not label run timing as the header's source/confirmation delay. An empty set of
uncommitted direct runs rules out the current direct-run mechanism; a nonempty
set merely identifies work to investigate.

For a positive source link, prefer sparse provenance for the candidate rectangle:
classify operations with the same vte parser and use the model's before/after
cursor for simple single-line ASCII prints. Assign offsets only when print effects
are explainable. Known SGR/cursor moves and definitely nonintersecting simple
prints may preserve tags; scrolling, resize, REP, complex erase, unknown modes or
ambiguous effects clear tags rather than implementing provenance reflow. Cursor
comparison alone cannot detect erase/restore sequences. At confirmation require
all target cells to have current direct provenance, matching text and a wholly
uncommitted source range. This is still model provenance, not renderer truth or
semantic authority.

## 2. Verify the smallest rewrite primitive

A first engineering test may restrict itself to an entirely uncommitted ASCII
print run, with unchanged control sequences and a validated narrow state profile.
This tests the mechanism, not the final user's Unicode/content support. Do not
regenerate application output from a predicted grid or introduce cursor-positioned
text overlays as an implicit fallback for late recognition.

Equal final cell width alone is insufficient. Preserve prefix cursor/wrap/style
semantics and terminal state relevant to future output. In particular, vt100's
REP repeats the last printed character: replacing a run can change subsequent
REP even when the run's width is unchanged. Validate an original, unmodified
successor print character within the transaction, or prove equivalent ending
state; do not inject a character to repair state.

Received observation continues to see original application bytes; committed
prediction sees only successfully written transformed bytes. Source ranges must
remain wholly uncommitted and current at admission. Timeout, capacity pressure,
partial commit, invalidation or failed recognition releases original bytes once,
in order. No filesystem/asset work enters this holding path.

## Remaining gates

Exact damage, known cell/mode state, safe text coverage and renderer agreement
still gate persistent overlays and graphics. The lack of exact damage does not
justify delaying source-provenance research or claiming a safe region.

Engineering may measure and implement these internal tests autonomously. Any
required perceptible startup hold, first-frame replacement promise, reduced
product scope or new public format requires a concrete product decision. Public
target/overflow rules are confirmed by D64 and recorded in
[the accepted review](adapter-target-review.md).
