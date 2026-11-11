# Tests and evidence

New implementation tests follow docs/05-acceptance.md and docs/08-validation-plan.md.
Pure logic and isolated PTY fixtures run automatically. Real terminal and visual
acceptance require separate evidence; CI cannot declare those checks passed.

Historical measurements in docs/evidence are immutable reference evidence, not
new-runtime test results. Never run historical launch scripts as the new test suite.

Run `cargo build`, then `python3 tests/pty_smoke.py`. The standard-library harness
creates a private controlling PTY and checks canonical/raw input, binary output,
tail draining, exit/signal status, control-C, resize and outer termios restoration.
Every process has a deadline. It never changes the user's terminal. These checks
do not certify graphics, real-terminal behavior or visual performance.

## Owned real-terminal probes

Prepare a fresh bundle without opening or modifying a terminal:

```sh
python3 tests/graphics_review_bundle.py prepare --passthrough all
```

Run the printed command yourself to open a new Ghostty instance, bypassing shell
startup and automatic tmux attachment. The bundle uses a private tmux server;
it never changes existing user configuration. Use another fresh bundle with
`--passthrough on` to test the visible-pane policy separately. Each bundle runs
only once and retains failures as evidence. If the tool/probe/config/fixtures
change, prepare again rather than deleting results.

The tool records version/environment metadata, Git identity and fixture hashes.
Direct and tmux results distinguish owned acknowledgments from error-free cursor
barriers. Four cursor-state tests currently run only on the direct path. Protocol
success does not establish actual pixels, animation pacing/FPS, memory recovery,
multiple-pane safety or application coexistence. Do not enable runtime graphics
based on these probes alone.
