# User-run Ghostty protocol probe — 2026-11-11

Observed: the owner reran the isolated review bundle after probe fix fee3ada.
Both raw reports record `passed` with no errors. Each path exercised ten commands
and two cleanup commands. Upload, placement, frame append and replacement returned
owned KGP acknowledgments; frame selection and deletion passed an outer-terminal
cursor barrier without an error reply. They do not have positive action ACKs.

Direct additionally passed current cursor, application saved cursor, pending wrap,
and origin/margins checks. The tmux fixture did not run those four cursor tests.
The private tmux configuration used `allow-passthrough all`, status off and
exit-empty on. No existing user tmux configuration was changed.

Environment context: earlier same-day local binary inspection reported Ghostty
1.4.0-HEAD+422e5221a and tmux 3.8-fork+392782ae02ac on macOS. The raw probe does not
record binary identities; this context is not cryptographic run provenance.
The archived runner records the exact executable paths and private-server setup.
It requires fresh fixture/result destinations and an explicitly owned terminal;
do not rerun it in this archive, where result files intentionally already exist.

Inference: the tiny fixture's tested operations work through this direct path and
this configured tmux passthrough path. This supports further controlled integration.
It is not blanket capability admission for arbitrary assets or user sessions.

Still unverified: actual pixels, flicker, pacing/FPS, terminal memory reclamation,
large envelopes, tmux `on`, multiple panes, tmux cursor preservation, visibility,
SSH and application coexistence. `screen_present_verified` remains false in both
reports. No product acceptance checkbox or ordinary Session graphics is enabled.
