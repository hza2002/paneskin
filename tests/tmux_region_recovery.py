"""Check safe region changes and focus in an isolated tmux server."""

import argparse
import base64
from collections import Counter
import fcntl
from hashlib import sha256
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

from tmux_height_sweep import PLACEHOLDER, ROOT, UPLOAD_HEAD, placeholder_rect


COLUMNS, HEIGHT = 92, 31
CELL_WIDTH, CELL_HEIGHT = 17, 37
TITLES = {"claude": "盤古·Claude", "codex": "盤古 · Codex"}
DEEPSEEK_TITLES = {"claude": "DSH·Claude", "codex": "DSH · Codex"}
DEEPSEEK_COPY = (
    "探索未至之境",
    "能力不斷拓展，工作由你掌握",
    "──  DSH · DeepEP · DeepGEMM · EPLB  ──",
)
DEEPSEEK_ACTIONS = {"idle-action": "turn", "idle-action-shy": "shy"}
KITTY_PACKET = re.compile(
    rb"\x1b_G([a-zA-Z]+=[A-Za-z0-9]+(?:,[a-zA-Z]+=[A-Za-z0-9]+)*)"
    rb"(?:;([A-Za-z0-9+/=]*))?\x1b\\"
)


def deepseek_clip_hashes(cache):
    selection = json.loads((cache / "themes/deepseek.json").read_text())
    profiles = {
        "transparent": {
            "intro": "curtsy", "intro-wave": "wave", "idle": "idle", "badge-tmux": "badge",
        },
        "idle_actions": DEEPSEEK_ACTIONS,
    }
    hashes = {}
    labels = {}
    for profile, expected in profiles.items():
        key = selection["profiles"][profile]
        reference = json.loads((cache / "refs" / f"{key}.json").read_text())
        manifest_file = cache / "objects" / reference["artifact_id"] / "manifest.json"
        index = json.loads(manifest_file.read_text())
        profile_hashes = {
            clip["id"]: {
                index["blobs"][frame]["sha256"]
                for variant in clip["variants"]
                for frame in variant["frame_blob_indices"]
            }
            for clip in index["clips"]
            if clip["id"] in expected
        }
        missing = expected.keys() - profile_hashes.keys()
        assert not missing, f"Missing DeepSeek clips in {profile}: {missing}"
        hashes.update(profile_hashes)
        labels.update(expected)
    # Shared handoff frames cannot identify an action or a return to breathing.
    owners = Counter(digest for frames in hashes.values() for digest in frames)
    result = {
        digest: labels[clip] if owners[digest] == 1 else "shared"
        for clip, frames in hashes.items()
        for digest in frames
    }
    for digest in hashes["intro"] & hashes["intro-wave"]:
        if owners[digest] == 2:
            result[digest] = "intro"
    return result


class PlaybackTrace:
    def __init__(self, clip_hashes):
        self.clip_hashes = clip_hashes
        self.tail = b""
        self.image = None
        self.action = None
        self.digest = None
        self.prepared = None
        self.selected = Counter()
        self.active_action = None
        self.actions_completed = set()
        self.badge_uploads = 0
        self.intro_after_idle = 0

    def feed(self, data):
        data = self.tail + data
        end = 0
        for match in KITTY_PACKET.finditer(data):
            end = match.end()
            fields = dict(pair.split(b"=", 1) for pair in match[1].split(b","))
            action = fields.get(b"a")
            if action == b"a" and self.prepared:
                image, clip = self.prepared
                if fields.get(b"i") == image:
                    if clip in ("curtsy", "wave"):
                        self.selected[clip] += 1
                        clip = "intro"
                    if clip == "intro" and self.selected["idle"]:
                        self.intro_after_idle += 1
                    if clip in DEEPSEEK_ACTIONS.values():
                        self.active_action = clip
                    elif clip == "idle" and self.active_action is not None:
                        self.actions_completed.add(self.active_action)
                        self.active_action = None
                    self.selected[clip] += 1
                    self.prepared = None
                continue
            if action in (b"f", b"T") and fields.get(b"f") == b"100":
                self.image = fields[b"i"]
                self.action = action
                self.digest = sha256()
                self.prepared = None
            if (self.digest is not None and match[2] is not None
                    and (action is None or action == self.action)):
                self.digest.update(base64.b64decode(match[2], validate=True))
                if fields.get(b"m") == b"0":
                    clip = self.clip_hashes.get(self.digest.hexdigest(), "unrecognized")
                    if self.action == b"f":
                        self.prepared = (self.image, clip)
                    elif clip == "badge":
                        self.badge_uploads += 1
                    self.digest = None
        # A frame chunk carries at most 4096 encoded bytes plus its control header.
        self.tail = data[max(end, len(data) - 4352):]


def startup_fixture(directory, switch_only=False):
    def frame(body, cursor="28;3"):
        return (f"\x1b[?2026h{body}\x1b[{cursor}H\x1b[?2026l").encode()

    divider = "─" * COLUMNS
    start = frame(
        "\x1b[0m\x1b[?1049h\x1b[2J"
        "\x1b[2;2H▐▛███▛█\x1b[2;12HClaude Code v2.1.326"
        "\x1b[3;1H▝▜██████▖\x1b[3;12HOpus 5.5"
        "\x1b[4;2H▝▝\x1b[4;7H▝▝\x1b[4;12H/fixture"
        # Row 25 initially looks blank but was written, so it lacks blank proof.
        "\x1b[25;2H "
        "\x1b[26;1HStarting fixture"
        f"\x1b[27;1H{divider}\x1b[28;1H❯\x1b[29;1H{divider}"
    )
    updates = {
        "grow": frame("\x1b[26;1H\x1b[2K\x1b[31;1Hspace grew"),
        "prove": frame("\x1b[25;1H\x1b[2K\x1b[31;1H\x1b[2Kproof available"),
        "intrude": frame("\x1b[28;1H\x1b[2K\x1b[8;32H• Application output occupies the hero", cursor="8;71"),
        "vacate": frame("\x1b[8;1H\x1b[2K\x1b[28;1H❯"),
        "exit": b"\x1b[?1049l",
    }
    if switch_only:
        updates = {
            "reenter": updates["exit"] + start.replace(b"Starting fixture", b"Reentered fixture"),
            "exit": updates["exit"],
        }
    script = directory / "claude"
    script.write_text(
        f"#!{sys.executable}\n"
        "import io, os, select, tty\n"
        "assert os.environ.get('CLAUDE_CODE_NO_FLICKER') == '1', 'fullscreen renderer not requested'\n"
        "from pathlib import Path\n"
        "directory = Path(__file__).parent\n"
        "tty.setraw(0)\n"
        f"os.write(1, {start!r})\n"
        f"for name, output in {list(updates.items())!r}:\n"
        "    while not (directory / name).exists():\n"
        "        if select.select([0], [], [], 0.01)[0]:\n"
        "            chunk = os.read(0, io.DEFAULT_BUFFER_SIZE)\n"
        "            if not chunk:\n"
        "                raise SystemExit('fixture input closed')\n"
        "            with (directory / 'received').open('ab') as stream:\n"
        "                stream.write(chunk)\n"
        "    os.write(1, output)\n"
    )
    script.chmod(0o700)


def review(directory, app, binary, tmux, cache, real_cli, theme="huawei", geometry=None,
           cwd=ROOT, window_switch=None, switch_samples=1, switch_limit_ms=None, app_args=(), editor_return=False,
           split_startup=False):
    trace = None
    if theme == "deepseek" and real_cli:
        selected_cache = cache or Path.home() / "Library/Caches/paneskin/assets"
        trace = PlaybackTrace(deepseek_clip_hashes(selected_cache))
    title = (DEEPSEEK_TITLES if theme == "deepseek" else TITLES)[app]
    if not real_cli:
        startup_fixture(directory, switch_only=window_switch is not None)
    config = directory / "tmux.conf"
    config.write_text(
        f"set -g allow-passthrough {window_switch or 'all'}\n"
        "set -g status off\n"
        f"set -g focus-events {'off' if switch_limit_ms is not None or switch_samples > 1 else 'on'}\n"
        "set -g mouse on\n"
        "set -g remain-on-exit on\n"
        "set -as terminal-features ',xterm-ghostty:RGB'\n"
    )
    env = {key: value for key, value in os.environ.items()
           if key not in ("TMUX", "TMUX_PANE", "NO_COLOR")}
    env.update(TERM="xterm-ghostty", COLORTERM="truecolor")
    paths = [str(tmux.parent), env["PATH"]]
    if not real_cli:
        env.pop("CLAUDE_CODE_NO_FLICKER", None)
        paths.insert(0, str(directory))
    env["PATH"] = os.pathsep.join(paths)
    command = [str(tmux), "-S", str(directory / "socket"), "-f", str(config)]
    launch = [str(binary), app, "--theme", theme]
    if cache is not None:
        launch.extend(["--cache", str(cache.resolve())])
    if app_args:
        launch.extend(["--", *app_args])
    if editor_return:
        editor_ready = directory / "editor-ready"
        editor = directory / "editor"
        # Origin mode moves the cursor when toggled. The pair restores the
        # original addressing policy, but invalidates the old paint proof.
        editor.write_text('#!/bin/sh\nprintf "\\033[?6h\\033[?6l"\nexec nvim --listen "$PANESKIN_TEST_EDITOR_SOCKET" --cmd ' + shlex.quote(
            "autocmd SafeState * ++once call writefile(['ready'], $PANESKIN_TEST_EDITOR_READY)"
        ) + ' "$@"\n')
        editor.chmod(0o700)
        launch = ["env", f"EDITOR={editor}", f"VISUAL={editor}",
                  f"PANESKIN_TEST_EDITOR_READY={editor_ready}",
                  f"PANESKIN_TEST_EDITOR_SOCKET={directory / 'editor.sock'}", *launch]
    start = directory / "start.sh"
    ready = directory / "ready"
    start.write_text(
        f"while [ ! -e {shlex.quote(str(ready))} ]; do sleep 0.02; done\n"
        "printf '\\033[0m'\n"
        + shlex.join(launch)
        + "\n"
    )

    def run(*tokens):
        return subprocess.check_output(command + list(tokens), env=env, text=True, timeout=5)

    pane = run("new-session", "-d", "-s", "region", "-P", "-F", "#{pane_id}",
               "-c", str(cwd), shlex.join(["/bin/sh", str(start)])).strip()
    # Codex's startup help may occupy several extra lines.
    columns, height = geometry or (COLUMNS, 44 if app == "codex" else HEIGHT)
    # Exercise ordinary window switches on a route that can show graphics.
    # The separate on/split fixture starts with native text only.
    split = window_switch != "on" or split_startup
    sibling_rows = 10
    client_rows = height + (sibling_rows + 1 if split else 0)
    pid, descriptor = pty.fork()
    if pid == 0:
        window = struct.pack("HHHH", client_rows, columns,
                             columns * CELL_WIDTH, client_rows * CELL_HEIGHT)
        fcntl.ioctl(1, termios.TIOCSWINSZ, window)
        os.execve(command[0], command + ["attach", "-t", "region"], env)

    wire_tail = b""
    uploads = Counter()
    deletions = 0
    virtual_resizes = 0
    frame_selections = 0
    stop_reader = threading.Event()
    selection_time = None
    selection_lock = threading.Lock()
    next_selection = threading.Event()

    def drain():
        nonlocal wire_tail, virtual_resizes, frame_selections, deletions, selection_time
        # Read continuously while tmux captures the grid. At native size,
        # transfers can otherwise queue seconds of stale frames in the PTY.
        while not stop_reader.is_set():
            if not select.select([descriptor], [], [], 0.05)[0]:
                continue
            try:
                data = os.read(descriptor, 65536)
            except OSError:
                return
            if not data:
                return
            arrived = time.monotonic()
            if trace is not None:
                trace.feed(data)
            chunk = wire_tail + data
            for match in UPLOAD_HEAD.finditer(chunk):
                if match.end() <= len(wire_tail):
                    continue
                fields = dict(pair.split(b"=", 1) for pair in match[1].split(b","))
                width, height = fields.get(b"c", b""), fields.get(b"r", b"")
                if fields.get(b"U") == b"1" and width.isdigit() and height.isdigit():
                    uploads[(int(width), int(height))] += 1
            delete = b"a=d,d=I,i="
            deletions += chunk[max(0, len(wire_tail) - len(delete) + 1):].count(delete)
            select_frame = b"a=a,i="
            selected = chunk[max(0, len(wire_tail) - len(select_frame) + 1):].count(select_frame)
            if selected:
                frame_selections += selected
                if window_switch:
                    with selection_lock:
                        if selection_time is None:
                            selection_time = arrived
                            next_selection.set()
            resize = b"a=p,U=1,"
            virtual_resizes += chunk[max(0, len(wire_tail) - len(resize) + 1):].count(resize)
            wire_tail = chunk[-256:]

    reader = threading.Thread(target=drain)
    reader.start()

    def expect_selection():
        nonlocal selection_time
        with selection_lock:
            selection_time = None
            next_selection.clear()

    def snapshots(seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            time.sleep(0.025)
            # Read the flag and grid in one tmux command queue. The grid is
            # mutable during synchronization even though the client sees the
            # final frame only. A partial grid is not a visible frame.
            status, _, screen = run(
                "display-message", "-pt", pane, "#{synchronized_output_flag}",
                ";", "capture-pane", "-pt", pane,
            ).partition("\n")
            assert status in ("0", "1"), "tmux lacks synchronized-output observation"
            if status == "0":
                yield screen

    def wait_for(message, condition, seconds=10):
        screen = ""
        for screen in snapshots(seconds):
            if condition(screen):
                return screen
        raise AssertionError((message, {"header": header(screen), "hero": placeholder_rect(screen),
                                        "draft_present": "editor-roundtrip-draft" in screen}))

    received = directory / "received"
    expected = bytearray()

    def check_input(*chunks):
        # Wait for the child after each fragment so the next write cannot
        # hide buffering, reordering or an incomplete control sequence.
        for chunk in chunks:
            run("send-keys", "-t", pane, "-H", *(f"{byte:02x}" for byte in chunk))
            expected.extend(chunk)
            wait_for("split fixture input changed or stalled",
                     lambda _: received.is_file() and received.read_bytes() == expected)

    def header(screen):
        rows = screen.splitlines()
        return len(rows) > 1 and title in rows[1] and any(
            PLACEHOLDER in row for row in rows[:4]
        )

    def themed(screen):
        if theme == "deepseek":
            if not header(screen):
                return None
            widths = [row.count(PLACEHOLDER) for row in screen.splitlines()[4:]
                      if PLACEHOLDER in row]
            if widths and all(width == widths[0] for width in widths):
                return {"width": widths[0], "height": len(widths)}
            return None
        return header(screen) and placeholder_rect(screen)

    def stays_themed(reason, seconds=1):
        observed = False
        for screen in snapshots(seconds):
            observed = True
            assert themed(screen), (
                reason, {"title_and_badge": header(screen), "hero": placeholder_rect(screen)},
            )
        assert observed, "no committed tmux grid during sustained visibility check"

    def fresh_hero_upload(screen, previous):
        rect = themed(screen)
        if not rect:
            return False
        shape = (rect["width"], rect["height"])
        return uploads[shape] > previous[shape]

    def verify_deepseek_copy(initial_screen):
        # The hero appears before the footer starts revealing. Observe that
        # initial blank stage and an intermediate committed grid, then require
        # the complete traditional copy in its authored row order.
        assert "探索" not in initial_screen, "DeepSeek footer appeared with the first hero"
        intermediate = False
        for screen in snapshots(10):
            if not themed(screen):
                continue
            rows = [row.strip() for row in screen.splitlines()]
            if "探索" in screen and "EPLB" not in screen:
                intermediate = True
            if all(line in rows for line in DEEPSEEK_COPY):
                assert intermediate, "DeepSeek footer skipped its staged entrance"
                first = rows.index(DEEPSEEK_COPY[0])
                assert tuple(rows[first:first + len(DEEPSEEK_COPY)]) == DEEPSEEK_COPY
                return
        raise AssertionError("DeepSeek traditional footer did not fully settle")

    try:
        wait_for("private tmux client did not attach", lambda _: run("list-clients").strip())
        if split:
            other = run("split-window", "-v", "-d", "-t", pane, "-l", str(sibling_rows),
                        "-P", "-F", "#{pane_id}", "sleep 90").strip()
        assert run("display-message", "-pt", pane, "#{pane_width} #{pane_height}").strip() == (
            f"{columns} {height}"
        )
        # Wait for the split size to reach the controlling PTY via SIGWINCH.
        for _ in snapshots(.35):
            pass
        ready.touch()
        if split_startup:
            wait_for("lost native title in split pane",
                     lambda s: title in s and "Starting fixture" in s)
            run("select-pane", "-t", other)
            for screen in snapshots(1):
                assert PLACEHOLDER not in screen and title in screen and "❯" in screen
            run("select-pane", "-t", pane)
            assert not uploads and not frame_selections and not deletions
            check_input(b"\x1b[200~\xe9", b"\x9b\xaa\x1b[201~")
            assert run("display-message", "-pt", pane, "#{allow-passthrough}").strip() == "on"
            run("set-option", "-pt", pane, "allow-passthrough", "all")
        initial_screen = wait_for("theme did not appear at startup", themed)
        initial = themed(initial_screen)
        wait_for("no image upload for initial theme", lambda screen: fresh_hero_upload(screen, Counter()))
        wait_for("intro did not advance on the attached client", lambda _: frame_selections >= 2, seconds=2)
        if split_startup:
            check_input(b"\x1b_Gi=1;", b"OK\x1b\\\x1b[12;34R")
        if real_cli:
            if trace is not None:
                wait_for("no DeepSeek logo PNG reached the attached client",
                         lambda _: trace.badge_uploads > 0)
                verify_deepseek_copy(initial_screen)
                wait_for("no admitted DeepSeek intro frame reached the attached client",
                         lambda _: trace.selected["intro"] > 0)
                wait_for("no admitted DeepSeek idle frame reached the attached client",
                         lambda _: trace.selected["idle"] > 0)
                # Require new idle frames after two full 2-second idle lengths.
                stays_themed("idle CLI lost its DeepSeek theme", seconds=4.5)
                selections = trace.selected["idle"]
                wait_for("DeepSeek idle stopped after its first loops",
                         lambda _: trace.selected["idle"] > selections)
                required = set(DEEPSEEK_ACTIONS.values())
                wait_for("DeepSeek did not select each idle action and return to breathing",
                         lambda _: required <= trace.actions_completed, seconds=45)
                assert trace.intro_after_idle == 0, "DeepSeek restarted the intro while idle"
            else:
                stays_themed("idle CLI lost its initial theme", seconds=12)
        elif window_switch is None:
            (directory / "grow").touch()
            # Evaluate the frame that first exposes the app marker, then
            # sample through the complete next second to detect clear/repaint.
            screen = wait_for("fixture growth did not reach tmux", lambda s: "space grew" in s)
            assert themed(screen) and placeholder_rect(screen) == initial, (
                "growth with one unproven row should retain the original layout"
            )
            stays_themed("theme became blank after growth with one unproven row")
        if editor_return:
            run("send-keys", "-t", pane, "C-g")
            wait_for("empty editor did not take ownership", lambda screen:
                     editor_ready.exists() and title not in screen and PLACEHOLDER not in screen
                     and "OpenAI Codex" not in screen)
            # Dispatch the empty discard on this editor's event loop. During
            # startup, plugins may still consume terminal key events.
            subprocess.run(["nvim", "--server", str(directory / "editor.sock"), "--remote-expr",
                            "timer_start(0, {-> execute('quit!')})"],
                           check=True, capture_output=True, timeout=5)
            wait_for("theme did not recover after discarding an empty edit", themed)
            run("send-keys", "-t", pane, "-l", "editor-roundtrip-draft")
            wait_for("draft missing", lambda screen: "editor-roundtrip-draft" in screen)
            for attempt in range(2):
                editor_ready.unlink()
                run("send-keys", "-t", pane, "C-g")
                wait_for("external editor did not take ownership", lambda screen:
                         editor_ready.exists() and "editor-roundtrip-draft" in screen and PLACEHOLDER not in screen
                         and title not in screen and "OpenAI Codex" not in screen
                         and all(line not in screen for line in DEEPSEEK_COPY))
                if attempt == 0:
                    run("send-keys", "-t", pane, "Escape", "G", "o")
                    run("send-keys", "-t", pane, "-l", "second-draft-line")
                else:
                    run("resize-pane", "-t", pane, "-y", str(height - 3))
                run("send-keys", "-t", pane, "Escape", ":", "w", "q", "Enter")
                wait_for("draft or theme did not recover after editor exit", lambda screen:
                         themed(screen) and "editor-roundtrip-draft" in screen
                         and "second-draft-line" in screen)
                before = frame_selections
                wait_for("animation did not advance after editor exit",
                         lambda screen: themed(screen) and frame_selections > before
                         and all(line in screen for line in DEEPSEEK_COPY))
        if split:
            run("select-pane", "-t", other)
            stays_themed("switching pane focus removed the theme")
            run("select-pane", "-t", pane)
            stays_themed("restoring pane focus removed the theme")
        else:
            # Match the two focus checks before timing a switch. The intro
            # contains repeated frames with no new selection.
            stays_themed("single pane lost the theme during startup", seconds=2)
        if split_startup:
            run("set-option", "-pt", pane, "allow-passthrough", "on")
            wait_for("images not withdrawn on split route downgrade",
                     lambda s: PLACEHOLDER not in s and title in s and "Starting fixture" in s)
            (directory / "reenter").touch()
            wait_for("lost native text on split redraw",
                     lambda s: PLACEHOLDER not in s and title in s and "Reentered fixture" in s)
            check_input(b"\x00\x7f", b"\x1b[")
            (directory / "exit").touch()
            wait_for("split fixture did not exit",
                     lambda _: run("display-message", "-pt", pane, "#{pane_dead}").strip() == "1")
            report = run("capture-pane", "-pJ", "-S", "-", "-t", pane)
            assert received.read_bytes() == expected
            assert report.count("PS_TMUX_SPLIT_UNVERIFIED") == 1
            assert "--new-window" in report and "PS_TMUX_REENTRY_UNVERIFIED" not in report
            return
        if window_switch:
            initial_window = run("display-message", "-pt", pane, "#{window_id}").strip()
            away_window = run(
                "new-window", "-d", "-t", "region", "-P", "-F", "#{window_id}", "sleep 90",
            ).strip()
            latencies_ms = []
            for attempt in range(switch_samples):
                run("select-window", "-t", away_window)
                # Start measuring only after the visible animation has actually
                # paused. Offset consecutive samples across the observer's cycle.
                deadline = time.monotonic() + 4
                # With `on`, tmux stops forwarding immediately, so client-wire
                # silence alone does not prove PaneSkin observed the hide.
                quiet = (1.1 if window_switch == "on" else .18) + .07 * (attempt % 7)
                while True:
                    expect_selection()
                    if not next_selection.wait(quiet):
                        break
                    assert time.monotonic() < deadline, "animation did not pause while hidden"
                before_return = uploads.copy()
                before_delete = deletions
                before_select = frame_selections
                expect_selection()
                sent_at = time.monotonic()
                run("select-window", "-t", initial_window)
                assert next_selection.wait(4), "animation did not send a frame after returning"
                assert selection_time >= sent_at, "animation was still playing while hidden"
                latencies_ms.append(round((selection_time - sent_at) * 1000, 1))
                resumed = wait_for(
                    "hero did not resume after switching windows",
                    lambda screen: themed(screen) and frame_selections > before_select + 1,
                    seconds=4,
                )
                hero = themed(resumed)
                size = (hero["width"], hero["height"])
                full_uploads = uploads[size] - before_return[size]
                assert full_uploads == (window_switch == "on"), (
                    f"passthrough={window_switch} after window switch: {full_uploads} hero uploads"
                )
                assert deletions == before_delete, "switching windows deleted the image"
            print(f"Window resume to next animation selection (ms): {latencies_ms}")
            if switch_limit_ms is not None:
                assert max(latencies_ms) <= switch_limit_ms, (latencies_ms, switch_limit_ms)
            if not real_cli:
                if switch_samples > 1 and (window_switch == "all" or switch_limit_ms is not None):
                    # Deliver several switches in one server command queue,
                    # while a one-shot native wait may still be rearming.
                    before_burst = uploads.copy()
                    burst_deletes = deletions
                    before_select = frame_selections
                    burst = ("select-window", "-t", away_window, ";",
                             "select-window", "-t", initial_window)
                    run(*burst, ";", *burst, ";", *burst)
                    expected_uploads = int(window_switch == "on")
                    if expected_uploads:
                        wait_for(
                            "coalesced switch did not replay the hero",
                            lambda screen: fresh_hero_upload(screen, before_burst),
                        )
                    wait_for(
                        "hero did not resume after consecutive switches",
                        lambda screen: themed(screen) and frame_selections > before_select + 1,
                    )
                    stays_themed("consecutive switches briefly removed the theme", seconds=.5)
                    burst_uploads = uploads - before_burst
                    assert burst_uploads[size] == expected_uploads, (
                        "unexpected hero reseeds after consecutive switches",
                        burst_uploads,
                    )
                    if window_switch == "all":
                        assert not burst_uploads, "consecutive switches retransferred an overlay"
                    else:
                        assert max(burst_uploads.values()) == 1, "a resource replayed more than once"
                    assert deletions == burst_deletes, "consecutive switches deleted an image"
                if window_switch == "on" and switch_limit_ms is not None:
                    # The shared window also belongs to a session with no client.
                    # Its current window can change without interrupting delivery
                    # to the attached viewer in the original session.
                    linked = run(
                        "new-session", "-d", "-P", "-F", "#{session_id}",
                        "-s", "unattached", "sleep 90",
                    ).strip()
                    run("link-window", "-s", initial_window, "-t", f"{linked}:9")
                    viewer = f"region {initial_window}"
                    assert run("list-clients", "-F", "#{session_name} #{window_id}").strip() == viewer
                    before_linked = uploads.copy(), deletions
                    before_select = frame_selections
                    run("select-window", "-t", f"{linked}:9", ";",
                        "select-window", "-t", f"{linked}:0")
                    stays_themed("unattached window switch interrupted the viewer", seconds=.5)
                    assert run("list-clients", "-F", "#{session_name} #{window_id}").strip() == viewer
                    assert frame_selections > before_select + 1, "unattached switch stopped playback"
                    assert (uploads, deletions) == before_linked, (
                        "unattached switch transferred or deleted an image",
                        uploads - before_linked[0], deletions - before_linked[1],
                    )
                if switch_limit_ms is not None:
                    assert len(run("list-clients").splitlines()) == 1, (
                        "window observer attached a client"
                    )
                    wait_for(
                        "native window observer did not rearm",
                        lambda _: len(run("wait-for", "-E", "-l", "session-window-changed").splitlines()) == 1,
                        seconds=1,
                    )
                before_reentry = uploads.copy()
                (directory / "reenter").touch()
                wait_for("app or native title lost after reentry",
                         lambda s: "Reentered fixture" in s and title in s)
                if window_switch == "on":
                    # This server is private. Only the test changes its route.
                    assert run("display-message", "-pt", pane, "#{allow-passthrough}").strip() == "on"
                    for screen in snapshots(1):
                        assert PLACEHOLDER not in screen, "unverified graphics after reentry"
                    assert uploads == before_reentry, "uploaded a graphic on an unverified route"
                    run("set-option", "-pt", pane, "allow-passthrough", "all")
                wait_for("no new upload on verified route",
                         lambda s: fresh_hero_upload(s, before_reentry))
                before_select = frame_selections
                wait_for("animation did not resume on verified route",
                         lambda s: themed(s) and frame_selections > before_select)
                if window_switch == "on":
                    run("set-option", "-pt", pane, "allow-passthrough", "on")
                    wait_for("route downgrade retained graphics or lost native text",
                             lambda s: "Reentered fixture" in s and title in s
                             and PLACEHOLDER not in s)
                    before_recovery = uploads.copy()
                    run("set-option", "-pt", pane, "allow-passthrough", "all")
                    wait_for("second verified route did not rebuild the images",
                             lambda s: fresh_hero_upload(s, before_recovery))
                (directory / "exit").touch()
                wait_for(
                    "switch fixture did not exit",
                    lambda _: run("display-message", "-pt", pane, "#{pane_dead}").strip() == "1",
                )
                report = run("capture-pane", "-pJ", "-S", "-", "-t", pane)
                assert report.count("PS_TMUX_REENTRY_UNVERIFIED") == int(window_switch == "on")
                if window_switch == "on":
                    assert "--new-window" in report
                if switch_limit_ms is not None:
                    wait_for(
                        "window observer leaked a waiter on exit",
                        lambda _: not run("wait-for", "-E", "-l", "session-window-changed").strip(),
                        seconds=1,
                    )
                return
        before_mode = deletions
        run("copy-mode", "-t", pane)
        assert run("display-message", "-pt", pane, "#{pane_in_mode}").strip() == "1"
        # capture-pane reads the underlying application grid while tmux
        # displays its separate copy-mode view. Wait for actual withdrawal
        # from the underlying grid, rather than assuming the polling delay.
        wait_for("copy mode did not withdraw the underlying theme",
                 lambda screen: PLACEHOLDER not in screen and title not in screen)
        before_cancel = uploads.copy()
        run("send-keys", "-t", pane, "-X", "cancel")
        assert run("display-message", "-pt", pane, "#{pane_in_mode}").strip() == "0"
        if theme == "deepseek":
            # Copy mode can hide the theme grid and return to it before
            # the route worker revokes the image. In that case the client has
            # the original resource and needs fresh animation updates.
            wait_for("hero grid did not return after leaving copy mode", themed)
            after_return = trace.selected["idle"]
            wait_for("hero did not animate after leaving copy mode",
                     lambda screen: themed(screen) and trace.selected["idle"] >= after_return + 2
                     and (deletions == before_mode or fresh_hero_upload(screen, before_cancel)))
            assert trace.intro_after_idle == 0, "DeepSeek replayed the intro after copy mode"
            assert trace.selected["unrecognized"] == 0, "Unexpected animation frame on client wire"
            openings = [name for name in ("curtsy", "wave") if trace.selected[name]]
            assert len(openings) == 1, f"Expected one session opening, observed {openings}"
            print(f"DeepSeek {app} ({openings[0]}): verified {trace.selected['intro']} intro and "
                  f"{trace.selected['idle']} idle, {trace.selected['turn']} turn and "
                  f"{trace.selected['shy']} shy selections, {trace.badge_uploads} logo uploads.")
        else:
            wait_for("theme did not recover after leaving copy mode",
                     lambda screen: fresh_hero_upload(screen, before_cancel))
        if not real_cli:
            prior_resizes = virtual_resizes
            (directory / "prove").touch()
            for screen in snapshots(10):
                if "proof available" not in screen:
                    continue
                assert themed(screen), "proven expansion briefly removed the theme"
                if placeholder_rect(screen)["height"] > initial["height"]:
                    break
            else:
                raise AssertionError("layout did not grow after the expanded region became safe")
            wait_for("same-raster growth did not reuse the live image placement",
                     lambda _: virtual_resizes > prior_resizes)
            (directory / "intrude").touch()
            screen = wait_for("foreground application output after intrusion did not arrive",
                              lambda s: "Application output occupies the hero" in s)
            assert not any(PLACEHOLDER in row for row in screen.splitlines()[4:]), (
                "the hero did not yield to the app's write"
            )
            assert header(screen), "the independent title and badge should remain in place"
            before_restore = uploads.copy()
            (directory / "vacate").touch()
            wait_for("hero did not return after the foreground app cleared its row",
                     lambda s: "Application output occupies the hero" not in s
                     and fresh_hero_upload(s, before_restore))
            (directory / "exit").touch()
            wait_for("overlay cells persisted after alternate-screen exit",
                     lambda s: PLACEHOLDER not in s and TITLES[app] not in s)
    finally:
        if real_cli:
            # Give the wrapper time to publish its structured session summary
            # on failures, too. The server and input destination are private.
            try:
                if run("display-message", "-pt", pane, "#{pane_dead}").strip() == "0":
                    run("send-keys", "-t", pane, "C-c", "C-c")
                    for _ in snapshots(0.5):
                        if run("display-message", "-pt", pane, "#{pane_dead}").strip() == "1":
                            break
            except (OSError, subprocess.SubprocessError):
                pass
        subprocess.run(command + ["kill-server"], env=env, check=True, timeout=5)
        stop_reader.set()
        reader.join()
        os.close(descriptor)
        os.waitpid(pid, 0)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", choices=TITLES, default="claude")
    parser.add_argument("--theme", choices=("huawei", "deepseek"), default="huawei")
    parser.add_argument("--real-cli", action="store_true",
                        help="use the installed app without submitting model input")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/paneskin")
    parser.add_argument("--tmux", default="tmux")
    parser.add_argument("--cache", type=Path)
    parser.add_argument("--geometry", type=int, nargs=2, metavar=("COLS", "ROWS"),
                        help="override the private tmux pane dimensions for a real CLI")
    parser.add_argument("--cwd", type=Path, help="working directory for the real CLI")
    parser.add_argument("--window-switch", choices=("all", "on"),
                        help="verify resume on the same attached tmux client")
    parser.add_argument("--switch-samples", type=int, default=1,
                        help="repeat the window-switch check with focus reporting disabled")
    parser.add_argument("--switch-limit-ms", type=float,
                        help="maximum resume latency in the private non-focus test")
    parser.add_argument("--app-arg", action="append", default=[],
                        help="pass one argument to the real CLI (use --app-arg=--option)")
    parser.add_argument("--editor-return", action="store_true",
                        help="exercise empty discard, multiline editing and resize in real Neovim")
    args = parser.parse_args()
    if args.editor_return and (not args.real_cli or args.app != "codex" or args.theme != "deepseek"):
        parser.error("--editor-return requires --real-cli --app codex --theme deepseek")
    if args.app_arg and not args.real_cli:
        parser.error("--app-arg requires --real-cli")
    if not args.real_cli and (
        args.app != "claude" or (args.theme != "huawei" and args.window_switch is None)
    ):
        parser.error("the layout fixture requires Claude, plus Huawei for region changes")
    if args.geometry and (not args.real_cli or not all(1 <= value <= 256 for value in args.geometry)):
        parser.error("--geometry requires --real-cli and dimensions from 1 to 256")
    if args.cwd is not None and (not args.real_cli or not args.cwd.is_dir()):
        parser.error("--cwd requires --real-cli and an existing directory")
    if args.switch_samples < 1 or (
        (args.switch_samples > 1 or args.switch_limit_ms is not None) and not args.window_switch
    ):
        parser.error("window-switch timing options require --window-switch")
    if args.window_switch and args.theme != "deepseek":
        parser.error("--window-switch requires --theme deepseek")
    cwd = args.cwd.resolve() if args.cwd is not None else ROOT
    tmux = shutil.which(args.tmux)
    if not tmux:
        parser.error("tmux executable not found")
    if args.window_switch == "on" and not args.real_cli:
        with tempfile.TemporaryDirectory(prefix="paneskin-split-") as path:
            review(Path(path), args.app, args.binary.resolve(), Path(tmux).resolve(), args.cache,
                   False, args.theme, window_switch="on", split_startup=True)
    with tempfile.TemporaryDirectory(prefix="paneskin-region-") as path:
        review(Path(path), args.app, args.binary.resolve(), Path(tmux).resolve(), args.cache,
               args.real_cli, args.theme, args.geometry, cwd, args.window_switch,
               args.switch_samples, args.switch_limit_ms, args.app_arg, args.editor_return)
    print(f"{args.app} region recovery passed ({'real CLI' if args.real_cli else 'fixture'}).")
