# Owned Ghostty probe, tmux visible-only policy — 2026-11-11

Observed user-run bundle ps-review-684tbv49 at commit 0ca3a80. Raw metadata records
macOS 26.7.1 arm64, Python 3.14.7, Ghostty 1.4.0-HEAD+422e5221a and tmux
3.8-fork+392782ae02ac. The private server uses allow-passthrough on.

Direct passed all commands and four cursor-state checks. The tmux probe failed
at its first static_upload with a cursor-response timeout; both later cleanup
cursor barriers passed. No later image commands ran. The prior all-policy success
is recorded separately. This result does not establish that on never works, that
the upload itself was rejected, or that terminal graphics are generally broken.

Open investigation: first-command forwarding may race new-session client readiness
under the visible-only policy. Controlled real-tmux/private-PTY evidence is needed
before changing the probe. No automatic configuration change or blanket fallback
policy is inferred from this single observation. Actual pixels remain unverified.

## Controlled reproduction

The [private-PTY investigation](controlled-pty/README.md) isolates screen entry
from attachment and response routing using the installed tmux binary. In 24 cases,
`on` dropped the first request after alternate-screen/clear entry, including when
an active attached client was already confirmed. Without entry or after a completed
post-entry roundtrip, requests reached the outer PTY. `all` forwarded the first
request in all twelve tested cases. The raw outer stream establishes request loss,
not just an absent reply. All owned test servers were cleaned up.

The upstream [tty_client_ready implementation](https://github.com/tmux/tmux/blob/master/tty.c)
filters clients marked for redraw/freeze unless invisible-pane passthrough is
allowed. This is consistent with the observed behavior, not an assertion that
upstream source exactly matches the installed fork.

Engineering consequence under D62: visible-only `on` is not admitted for V1
animation on this measured configuration. No safe static fallback was established,
so the applicable fallback is hidden decoration with an after-exit explanation.
Do not alter user configuration or retry frame uploads to manufacture success.
`all` remains only a candidate: existing tiny protocol success does not satisfy
multi-pane, latency, cleanup, visual or real-application acceptance by itself.

## Independent rerun

The primary agent reran all 24 cases. `independent-results.json` preserves this
second run. One immediate-entry `on` attempt succeeded: this is a timing-dependent
loss, not a claim that every first request must fail. Immediate-entry loss was 2/3
in the second run (3/3 originally); attached-before-entry loss remained 3/3. All
post-entry and no-entry cases passed, as did all twelve `all` cases. Every second
request passed. Across both runs: immediate-entry `on` lost 5/6, attached-before-
entry `on` lost 6/6, and `all` forwarded 24/24 first requests. This variability
does not support reliable redraw admission for `on`.
