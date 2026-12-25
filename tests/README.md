# Tests and evidence

New implementation tests follow docs/05-acceptance.md and docs/08-validation-plan.md.
Pure logic and isolated PTY fixtures run automatically. Real terminal and visual
acceptance require separate evidence; CI cannot declare those checks passed.

Historical measurements in docs/evidence are immutable reference evidence, not
new-runtime test results. Never run historical launch scripts as the new test suite.

## Isolated workspace checks

Run from the workspace root on a host with Unix socket access. Keep the
checkout path short enough for the private tmux socket. The default build
covers transparent PTY operation. Tests with the installer's `graphics-lab`
feature include the [artwork comparison](../docs/13-session-output.md#verification)
and both [allocation checks](../crates/paneskin-runtime/tests/work_budgets.rs).

```sh
mkdir -p out
scratch=$(mktemp -d "$PWD/out/ps.XXXXXXXX") || exit 1
export TMPDIR="$scratch" TMUX_TMPDIR="$scratch"
unset TMUX TMUX_PANE
cargo metadata --locked --no-deps --format-version 1
python3 tests/check_parser_features.py
cargo test --workspace --locked --no-fail-fast
cargo test --workspace --locked --features graphics-lab --no-fail-fast
cargo test --workspace --locked --all-features --no-fail-fast
cargo build --workspace --locked && python3 tests/pty_smoke.py
cargo build --locked -p paneskin --features graphics-lab --example owned_playback_fixture &&
  python3 tests/owned_playback_smoke.py --binary target/debug/examples/owned_playback_fixture
```

The standard-library PTY harness
creates a private controlling PTY and checks canonical/raw input, binary output,
tail draining, exit/signal status, control-C, resize and outer termios restoration.
Separate stderr pipes exercise transient and persistent backpressure without
changing the caller’s blocking flags.
Every process has a deadline. It never changes the user's terminal. These checks
do not certify graphics, real-terminal behavior or visual performance.

## Regression properties

The Rust integration tests run with `cargo test --workspace --locked --all-features`.
They include deterministic variations of recorded welcome streams, cache and
worker fixtures, application pipes, and private PTY redraws. The other PTY
properties run with the smoke command above. To run the probe and launcher
properties use `python3 -m unittest discover -s tests -p 'test_graphics*.py'`.
Run the cache and theme properties in the locked prebuild test environment.

Private runtime properties run as unit tests in the same workspace suite.
To run them separately, use
`cargo test --locked -p paneskin-runtime --all-features --lib properties::`.
These checks exercise byte streams and state transitions without starting
tmux or a GUI. Visual correctness requires separate terminal checks.

The [Session output tests](../docs/13-session-output.md) include the per-region
reference replay and compare encoded writes against full boundary scanning.
Use a private `TMPDIR` for Rust unit tests to isolate their image ID leases.
Live sessions coordinate leases across different temporary directories.

### Session regressions replayed on 2026-12-25

On Linux x86_64 with Rust 1.98.0, each property below failed an assertion on
the parent and passed on the fixing commit. All seven passed on `bcf4b85`
with the new tests under both `--features graphics-lab` and `--all-features`.
They cover input and screen state, image ownership and cleanup in
[acceptance A and E](../docs/05-acceptance.md). Append a filter below to
`properties::` in the command above to run one test.

| Test filter | Parent | Fix | Cases | Observed failure on the parent |
|---|---|---|---|---|
| `interrupted_utf8_cannot` | `bd9e46a` | `0ead646` | 36 | The framer consumed ESC while recovering from incomplete UTF-8. Setting modes 47 and 2026 left the entry count at zero and synchronization disabled. |
| `direct_nonces` | `b8fb142` | `73bb1f8` | 32 | After the child queried 17 byte by byte, the next host query reused 17 instead of advancing to 18. |
| `losing_output_proof` | `1801325` | `9193ffe` | 76 | An unsupported SGR left reply matching active. At cut zero the host consumed all 37 bytes of the allocation reply and its barrier, forwarding only the trailing key bytes. |
| `coverage_loss_cancels` | `cccf057` | `33f2fcf` | Every incomplete delete prefix | Loss of a viewer left a wholly unsent retry queued. Only a started envelope must drain. |
| `delete_admission_rechecks` | `9bd690d` | `fc4e9e6` | 32 | With the client unchanged but coverage cleared between ticks, the writer still chose deletion ahead of queued application output. |
| `restored_coverage_cannot` | `fc4e9e6` | `d19e551` | 30 | Restoring coverage admitted a stale retry after child passthrough invalidated image ownership. |
| `startup_audit_outcome` | `27eeee6` | `feba1f6` | 12 | A failed audit cleared the pending flag. The first new grid epoch then yielded `Unobserved` instead of `RecheckRepaint`. |

For historical replay, extract each revision with `git archive` into a separate
temporary directory. Append only the selected test to its existing
`properties.rs`. For the three delete tests include `queued_retry`. For all
four pane tests copy the current `test_pane_with_clients` fixture into
`tmux.rs`'s test module if absent, or give it `pub(super)` visibility.
The replay used offline Cargo with private build and home directories and
redirected the hard-coded Linux graphics scratch directory in the temporary
pane copies to a private directory. No running tmux server is required.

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

## Owner-run CLI interface capture

`cli_observation_capture.py --owned-terminal --claude /absolute/path/to/claude`
runs Claude; use `--codex /absolute/path/to/codex` instead for Codex. Each
runs only in a new dedicated terminal, outside tmux/screen. It creates a private
temporary workspace and captures at most 60 seconds / 256 KiB of application
output, with bounded event storage. Terminal replies and keyboard input are
forwarded unchanged and never logged separately; text echoed by the application
is still application output. No model request or terminal reply is generated by
the collector. Claude uses `--safe-mode --strict-mcp-config --tools ''`.
Codex uses a fresh session with no daemon, read-only sandbox, no approvals,
hooks/plugins/apps/shell snapshots disabled and an empty MCP-server override.

Manually accept the new workspace trust prompt, leave the empty input visible,
shrink and restore the window, then exit the application normally. Do not submit a message
or approve tool execution. Stop if authentication or unexpected personal content
appears. The printed `/tmp/ps-claude-real-*` or `/tmp/ps-codex-real-*` bundle is raw private evidence, not a
sanitized fixture: share its path for local review, not its contents. A forced
deadline restores terminal attributes but cannot promise the application's own
screen modes were reset; close that dedicated window afterward.

The fake-child tests never start either CLI or access a user's terminal:

```sh
python3 -m unittest discover -s tests -p test_cli_observation_capture.py
```

## Current-pane theme checks

To check the [optional tmux receiver](../contrib/tmux/README.md), run
`python3 tests/tmux_grid_transaction.py --tmux /path/to/patched/tmux`.
It needs only the patched executable and Python. For the integration checks
below, pass `--tmux` to select the server build under test.

For a synthetic comparison on macOS, continue in the same shell after the
[isolated checks](#isolated-workspace-checks). Set `ORDINARY_TMUX` and
`PATCHED_TMUX` to the respective absolute executable paths. The scripts
use private servers and synthetic children. Check Ghostty visuals separately.

```sh
cargo build --release --locked -p paneskin --features graphics-lab
uv run --locked --project tools/prebuild paneskin-prebuild build --theme huawei --cache "$scratch/cache"
python3 tests/tmux_region_recovery.py --tmux "$ORDINARY_TMUX" --cache "$scratch/cache"
python3 tests/tmux_grid_transaction.py --tmux "$PATCHED_TMUX"
python3 tests/tmux_region_recovery.py --tmux "$PATCHED_TMUX" --cache "$scratch/cache"
```

These protocol and cell-restoration checks use private PTYs and isolated tmux
servers. They can run in the background while the desktop is in use.

```sh
python3 tests/tmux_region_recovery.py
python3 tests/tmux_region_recovery.py --real-cli --app claude
python3 tests/tmux_region_recovery.py --real-cli --app codex
python3 tests/tmux_region_recovery.py --real-cli --app codex --theme deepseek
python3 tests/tmux_region_recovery.py --real-cli --app codex --theme deepseek --editor-return --app-arg=--dangerously-bypass-approvals-and-sandbox
python3 tests/tmux_region_recovery.py --real-cli --app claude --theme deepseek
python3 tests/tmux_region_recovery.py --real-cli --app codex --theme deepseek --window-switch all
python3 tests/tmux_region_recovery.py --theme deepseek --window-switch all --switch-samples 6 --switch-limit-ms 170
python3 tests/tmux_region_recovery.py --theme deepseek --window-switch on --switch-samples 6 --switch-limit-ms 170
python3 tests/tmux_region_recovery.py --real-cli --app claude --theme deepseek --window-switch on
python3 tests/tmux_region_recovery.py --real-cli --app claude --theme deepseek \
  --geometry 187 55 --cwd "$PWD"
python3 tests/tmux_client_replay.py
python3 tests/tmux_badge_restore.py
python3 tests/tmux_badge_restore.py --target codex-title
python3 tests/tmux_badge_restore.py --target claude-title
```

The recovery check samples the application grid underlying copy mode. It
verifies theme-cell restoration after copy mode exits and a fresh hero upload
when the original image was removed. DeepSeek checks the header badge, native
title, and staged Traditional Chinese copy. It checks the initial room reserved
for the copy, an intermediate reveal, and the settled three rows. It hashes the
PNGs selected on the private PTY’s inline route to verify the intro, both idle
actions, and the return to breathing after each action in one session.
The window-switch cases verify retained image resources under `all` and one
necessary reupload under `on`. The synthetic `--window-switch on` check
starts a separate split window before timing the single-pane case.
It checks that images pause, resume under `all` and pause again under
`on` while the native title remains visible. The child must receive each
input fragment exactly, including a split UTF-8 character, bracketed paste,
reply-like bytes and an unfinished escape sequence.
Repeated samples disable focus reporting and
time the first animation selection from the start of the switch command on
the attached PTY. The timed fixture checks rapid switches, continued motion
and waiter cleanup. Under `on` it also switches an unattached session linked
to the same window and checks that the visible client receives zero reuploads.
The fixture then exits and re-enters the alternate screen in one write.
It checks the native title, image uploads, playback and exit notice. The
private `on` server also changes to `all`, back to `on` and again to `all`
to check both withdrawal and recovery without changing user settings.
Use the timing threshold with native tmux window events on an otherwise idle
test host. Omit it when checking the older polling fallback.
`--geometry COLS ROWS` reproduces a real pane's grid in the isolated server.
`--cwd PATH` lets the CLI render the welcome screen for a specific project.

For owner visual acceptance, launch from an existing tmux pane. Use
`paneskin codex --theme deepseek` or `paneskin claude --theme deepseek` for
DeepSeek and `--theme huawei` for Huawei. Omitting `--theme` selects a random
eligible theme. Type a draft, resize the pane and restore its width. The
optional macOS developer harness `tmux_live_review.py` opens a separate
fullscreen test window and uses the compiled `window-motion.swift` sampler.
Reserve that harness for an available desktop. macOS can supply a stale frame
for an inactive Space even while the tmux grid is updating.
