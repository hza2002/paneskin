# Private-PTY tmux passthrough lifecycle investigation

The user-run `on` fixture timed out at its first upload's outer-terminal DSR,
then passed both cleanup barriers. The direct path passed. No production probe,
existing user tmux server, GUI, or wrapped application was changed here.

`reproduce.py` uses the installed tmux binary with a fresh private socket/config,
a fresh controlling PTY, and a simulated outer terminal. The simulated terminal
records marker OSCs and DSR requests, returning cursor replies only after seeing
an actual outer DSR. Each case owns and cleans up its own server. `outer.bin` is
raw terminal output; do not print it unescaped to a shared terminal.

## Observed

24 cases = 2 policies x 4 lifecycle cases x 3 repetitions. Every case's second
marker/DSR reached the outer PTY and received its reply.

| Policy | Setup before first marker/DSR | First operation, 3 repetitions |
| --- | --- | --- |
| on | no alternate-screen/clear entry | forwarded + reply, all 3 |
| on | probe-equivalent 1049h/clear entry, immediate launch | neither marker nor DSR reached outer, all 3 |
| on | attached/active pane verified before entry | neither marker nor DSR reached outer, all 3 |
| on | entry then a completed outer DSR roundtrip | forwarded + reply, all 3 |
| all | each of the four cases above | forwarded + reply, all 12 |

For the post-entry experiment, the first readiness DSR itself was dropped under
`on` in all 3 runs; the second got a reply, after which both marker operations
passed. Under `all`, the first readiness DSR got a reply in all 3 runs.
This is experimental isolation of the lifecycle condition, not a proposed probe
retry, production workaround, or evidence that future redraws are safe.

The gated cases recorded an attached client and active pane/window before release.
Thus waiting for attachment alone does not remove the failure. First marker/DSR
absence in raw outer output distinguishes lost passthrough from lost response
routing. When a request actually arrived outside, its reply reached the child.
All 24 owned servers were absent at the final bounded cleanup check.

## Inference and limits

The controlling variable is the probe's screen-entry/redraw lifecycle under `on`,
not KGP frame content or the outer terminal's ACK support. The observed loss fits
tmux filtering passthrough while its client is redrawing/frozen. This harness
observes real binary behavior; it does not instrument the fork's internal flags.
`SOURCE_COMMIT` records local build metadata, not proof of a byte-identical
upstream source implementation.

`on` steady-state reachability is distinct from reliable delivery across entry,
resize and redraw. Do not convert this failed lifecycle result into capability
admission by retrying image operations or sleeping. `all` removes this particular
loss in the small harness; it does not prove multi-pane safety, arbitrary payload
bounds, visual presentation, latency, actual graphics, memory or frame pacing.
The payload uses harmless unique marker OSCs and DSR, not rendered KGP assets.

The product probe remains unchanged. D62 permits a verified static fallback or
hidden decoration with an actionable notice when the configuration cannot meet
requirements; this experiment establishes no new safe static path for `on`.

Reproduce on this machine with `python3 reproduce.py`. It creates a new directory
and prints its path; no GUI launch is performed. `environment.json` records the
binary/version/build-marker identity for these results.
