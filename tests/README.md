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
