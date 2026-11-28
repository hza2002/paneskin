# Owned direct Huawei preview

Date: 2026-11-25. Baseline: `95f6b4c`. This is an experimental static experience
checkpoint under D68, not V1 completion or release approval.

## Scope

The new entry uses a freshly reset, exclusively owned local Ghostty surface,
existing Huawei assets, and the Claude/Codex welcome adapters. Source assumptions
are recorded in [ghostty-source.txt](ghostty-source.txt). The single static image
uses the `dark_full/static/large` native raster. Exact cell-size measurement and
checked fit prevent stretching, cropping or extending beyond the confirmed region.

The generic trust tracker has a deliberately narrow supported control/glyph set.
Unknown output, insufficient space or missing terminal capability leaves the app
running without art. First input or subsequent application output after allocation
revokes the preview. Animation, native copy, title/logo replacement, resize/resume,
ordinary inherited windows and tmux remain separate integration gates.

## Installed application compatibility

Installed versions are Codex 0.172.0 and Claude Code 2.1.326. A private PTY
startup of real Codex confirmed its initial `loading` row later becomes the
working directory; recognition still requires that directory context. Its prompt
is one row lower than 0.167.1 relative to the footer. The adapter supports these
two exact reviewed versions. The sanitized current startup retains control bytes
and cell widths while masking user paths. It is a scripted-terminal trace, not
a recording of Ghostty pixels. Read-only DECRQM 1007 is also admitted by the
owned trust tracker. Existing strict guards remain.

Claude 2.1.326 stopped at its directory-trust page, both in a new workspace and
the current project. No trust choice was submitted and no model prompt was sent.
Its new welcome screen has not been verified; Claude recognition remains pinned
to the reviewed 2.1.311 fixture. Current Claude requires that onboarding step and
new evidence before its visual preview can be accepted.

## Verification

See [verification.json](verification.json) for source hashes, commands and results.
The private PTY peer exercises actual CLI dispatch, asset selection/upload,
recognition, allocation, placement, input forwarding and deletion ordering. It
uses recorded application output; the peer is not Ghostty. Positive graphics ACKs
are protocol observations only and never certify visible pixels.

The actual Huawei prebuild used source stamp
`67482ec589c30ebc6297f5e07a54feaf117a258074f7bbc0ba3a05c2d7e95aee`.
Runtime never invokes Python or builds missing assets. The release-mode test binary
and launch scripts are kept in a private temporary bundle for manual review.

Final isolated checks passed: 225 Rust tests, 21 transparent PTY scenarios,
44 Python graphics tests, formatting and strict Clippy. Four owned CLI peer cases
also passed with the actual Huawei cache and release binary. A new startup-burst
regression failed against the pre-settle binary and passed after the 50 ms quiet
window was added.

Real Codex 0.172.0 subsequently ran in a private PTY with a scripted terminal:
metadata, frame, query, allocation and placement all succeeded; termination
produced an observed removal barrier. No model request was sent. This validates
current application startup integration, not Ghostty rendering.

## Manual experience review

Run the prepared bundle's `launch-codex.sh`. Claude needs the onboarding and
compatibility step above before a display script is supplied. Each opens a fresh
Ghostty process with default config files disabled, no shell initialization,
explicit dark colors and a private empty working directory. It does not alter the
existing terminal or tmux configuration. Onboarding or workspace trust screens may
need normal application interaction; unsupported screens will not receive art.

Wait for the welcome screen without typing or resizing. Check that Huawei is
visible and does not cover the input or application content. Then type normally:
the static preview should withdraw and input must remain usable. Exit normally
and inspect the post-exit summary and session log. No model prompt is required.
The image does not resume in this initial static checkpoint.

**Pending:** real Ghostty with Codex, Claude welcome compatibility, visible pixels, cursor appearance and
cleanup on the installed Ghostty. Neither the protocol peer nor source review
closes these checks. Latency/FPS/memory and full tmux acceptance remain open.

## Owner run: startup resize blocks preview (2026-11-26)

A normal-exit diagnostic run recorded an initial 57×18 grid, 14×32 cell pixels,
loaded metadata/frame, and `revoke_reason=resize_signal`. No candidate or graphics
probe was observed; allocation and placement were never acknowledged. The owner
reported a normal Codex screen with no image. This confirms startup resize revoked
the one-shot preview; it does not establish whether later recognition and fit pass.
A private-PTY injection of SIGWINCH at the initial geometry reply reproduced no
probe/placement while preserving input and exit status. The existing four owned
CLI peer cases also pass.

The next manual bundle waits for Enter before starting PaneSkin, so the owner can
let the fresh window open before establishing its terminal baseline. This is an
explicit test-launch rendezvous, not runtime resize recovery or a pixel-acceptance
claim. The runtime's resize revocation remains unchanged. Closing the window
instead of exiting Codex prevented the end-of-session summary in earlier runs;
normal application exit is required for this diagnostic checkpoint.

## Current CLI title-source checks

A sanitized Claude 2.1.326 fullscreen startup trace records one established
58 × 160 geometry and the actual welcome output through its footer updates.
The isolated CLI profile had completed onboarding and trusted the empty test
directory. The capture used a scripted terminal peer. Private directory and
random hyperlink ID bytes were replaced by equal-length ASCII. No keyboard
input or terminal replies are stored as source events. The runtime separately
confirmed the observed Block Elements and U+25D0 each advance the Ghostty
cursor by one cell.

The source probe checks title cells and their sparse byte provenance at the
first recognition cut for each current CLI. Under a prior-read drain schedule,
Codex's visible title source [988, 1000) is fully written at recognition.
Claude prints `Claude`, moves to column 19, then prints `Code`. The visible
space comes from the cleared cell between the writes. The sole contiguous
`Claude Code` byte occurrence is in the window-title OSC, outside the D64
target. See [startup provenance](title-source.json).

Separate live runs used the original application bytes, direct read/write
frontier tracing and controlled Ctrl+L redraws. Codex printed its title again
on both completed redraws after clearing the display. The title read arrived
while synchronized output was open and the previous placement was being
withdrawn. Each title range was written before receipt of the matching closing
update. Claude's two redraws again used the split print/column-move pattern.
Automatic guide updates and opening/closing the slash picker did not emit
another title in these runs. The live frontier report measures matching
byte markers and commitment, and the separate startup report establishes
cell provenance only at its specified cuts.
See [live frontiers](title-live-frontiers.json).

The configured Huawei headers fit the current target widths, 12 cells
for Codex and 11 for Claude. Both source-rewrite paths still need a bounded
holding policy independent of the image lifecycle, target provenance for
uncommitted fragments and separately tested original and written views.
The Claude column move could preserve its existing bytes if the first print
is allowed to use the intervening cleared cell and the rewrite verifies placement,
style and an unchanged original successor. This is a proof target for a future
transaction. The source-rewrite mechanism remains experimental research.

D69 authorizes a separate display overlay in a dedicated Ghostty window.
An opaque, independently owned placement covers the recognized title cells.
Removing it restores the original pixels with no app text write. The runtime
uses the same width rule and keeps the original when it cannot prove the
rectangle or does not have a verified suitable asset. Physical restoration,
the unchanged neighboring version display and native copy REP isolation
are recorded in [the Huawei title evidence](../huawei-integration/title-overlay.json).

Reproduce the startup source report from the repository root:

```sh
title_check_dir="$(mktemp -d /tmp/ps-title-source.XXXXXX)"
cargo run --offline --locked \
  --manifest-path docs/evidence/candidate-provenance-2026-11-12/Cargo.toml \
  -- --owned-startup-cuts "$PWD" "$title_check_dir/title-source.json"
cmp "$title_check_dir/title-source.json" \
  docs/evidence/owned-preview-2026-11-25/title-source.json
```
