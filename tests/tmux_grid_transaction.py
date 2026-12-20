"""Exercise the optional tmux receiver on a private server with a synthetic PTY."""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import tempfile
import time
import tty

TIMEOUT = 5
CONTROL_STRING_TIMER = 5  # tmux input_start_ground_timer, in seconds
LIMIT = 1024 * 1024  # PaneSkin MAX_TRANSACTION_BYTES, including framing
COLUMNS, ROWS = 80, 24
X, Y = 3, 20
ANCHOR = b"\x1b[%d;%dH" % (Y + 1, X + 1)
OPEN = b"\x1b[?2026h"
CLOSE = b"\x1b[?2026l"
EDIT = OPEN + b"\x1b[2;1H\x1b[31mABC\x1b[0m" + ANCHOR + CLOSE
RESET = b"\x1b[0m\x1b[2J\x1b[1;1Hstart\x1b[2;1Happ\x1b[%d;%dH\x1b[32mQ" % (Y + 1, X)
FOLLOW = b"\x1b[3b" + "文".encode()
STAMP = "#{pane_id} #{pane_grid_transaction} #{pane_width} #{pane_height}"


@contextmanager
def pane(binary):
    # The slave belongs to this test's sleeping process. No real session,
    # shell configuration, passthrough setting or outer terminal is needed.
    with tempfile.TemporaryDirectory(prefix="paneskin-grid-") as directory:
        env = dict(
            PATH="/usr/bin:/bin", LANG="en_US.UTF-8", HOME=directory, SHELL="/bin/sh"
        )
        base = [binary, "-S", str(Path(directory) / "socket"), "-f", "/dev/null"]

        def run(*args):
            return subprocess.check_output(
                [*base, *args],
                env=env,
                cwd=directory,
                stdin=subprocess.DEVNULL,
                timeout=TIMEOUT,
            ).removesuffix(b"\n")

        name = run(
            "new-session",
            "-dP",
            "-F",
            "#{pane_tty}",
            "-x",
            str(COLUMNS),
            "-y",
            str(ROWS),
            "/bin/sleep",
            "120",
        )
        try:
            fd = os.open(name, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
            try:
                tty.setraw(fd)
                yield run, fd
            finally:
                os.close(fd)
        finally:
            run("kill-server")


def write(fd, data):
    remaining = memoryview(data)
    deadline = time.monotonic() + TIMEOUT
    while remaining:
        assert select.select([], [fd], [], max(0, deadline - time.monotonic()))[1]
        remaining = remaining[os.write(fd, remaining) :]


def drain(fd, data):
    # A test-only cursor report acts as a fence on the otherwise idle PTY.
    # Never insert a query into a split CSI or the real application stream.
    write(fd, data + b"\x1b[6n")
    result = b""
    deadline = time.monotonic() + TIMEOUT
    while not result.endswith(b"R"):
        assert select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]
        result += os.read(fd, 64)
        assert len(result) <= 64
    assert re.fullmatch(rb"\x1b\[\d+;\d+R", result), result
    return result


def stamp(run):
    fields = run("display-message", "-p", STAMP).split()
    assert len(fields) == 4 and fields[1].startswith(b"1."), "requires the v1 receiver"
    pane_id, epoch, width, height = fields
    return int(pane_id[1:]), int(epoch[2:]), int(width), int(height), X, Y


def encode(state, raw=EDIT, final=b"g"):
    header = b"\x1b[=1;%d;%d;%d;%d;%d;%d;%d+" % (*state, len(raw))
    return header + bytes(32 + n for b in raw for n in (b >> 4, b & 15)) + final


def pending(run, fd, prefix):
    write(fd, prefix)
    expected = prefix.replace(b"\x1b", b"\\033")
    deadline = time.monotonic() + TIMEOUT
    while run("capture-pane", "-pPC") != expected:
        assert time.monotonic() < deadline, ("unseen prefix", len(prefix))


def verify_repeat(run, fd, initial):
    # An inherited DEC graphic character set affects ASCII. Repeating
    # a Unicode glyph must match printing that glyph literally.
    glyph = "\U0010eeee".encode()

    def capture(charset, data):
        edit = EDIT.replace(b"ABC", data)
        cursor = drain(fd, charset + RESET + encode(initial, edit) + FOLLOW)
        return cursor, run("capture-pane", "-peN")

    for charset in (b"\x0f\x1b(B", b"\x0f\x1b(0", b"\x1b)0\x0e"):
        for cell in (glyph, b"q"):
            literal = cell * 3 + glyph
            expected = capture(charset, literal)
            assert expected[1].count(glyph) == literal.count(glyph)
            assert capture(charset, cell + b"\x1b[2b" + glyph) == expected, charset
    drain(fd, b"\x0f\x1b(B")


def verify_retained_rows(run, fd):
    # tmux uses the current cursor to choose the surviving rows. A temporary
    # move to row two during the edit would discard the prompt near the bottom.
    lines = b"".join(b"\x1b[%d;1Happ-%d" % (r, r) for r in range(1, ROWS + 1))

    def reset():
        run("resize-window", "-y", str(ROWS))
        drain(fd, b"\x1b[?1049l\x1b[?1049h\x1b[2J" + lines + ANCHOR)

    def shrink(tail):
        run("resize-window", "-y", str(ROWS - Y))
        before = run("capture-pane", "-peN")
        cursor = drain(fd, tail + b"Z")
        return before, cursor, run("capture-pane", "-peN")

    reset()
    expected = shrink(b"")
    assert b"app-%d" % (Y + 1) in expected[0].splitlines()[-1]
    for final in (b"g", b"r"):
        for cancel in (False, True):
            reset()
            wire = encode(stamp(run), final=final)
            pending(run, fd, wire[:-1])
            assert shrink(b"~" if cancel else final) == expected, (final, cancel)


def verify(binary):
    with pane(binary) as (run, fd):
        initial = stamp(run)
        drain(fd, b"\x1b[?1049h")
        wire = encode(initial)

        def output(data):
            return drain(fd, data), run("capture-pane", "-peN")

        original = output(RESET + FOLLOW)
        drawn = output(RESET + wire + FOLLOW)
        assert b"ABC" in drawn[1] and drawn[0] == original[0]
        assert drawn[1].splitlines()[Y] == original[1].splitlines()[Y]
        verify_repeat(run, fd, initial)
        for cut in range(1, len(wire)):
            write(fd, RESET)
            pending(run, fd, wire[:cut])
            close = b"\x1b[=~"[min(cut, 3) :]
            assert output(close + FOLLOW) == original, ("cancel", cut)
        # Incomplete edits outlive tmux's normal control-string timer.
        write(fd, RESET)
        pending(run, fd, wire[:-1])
        time.sleep(CONTROL_STRING_TIMER + 1)
        assert output(wire[-1:] + FOLLOW) == drawn

        # One more decoded byte crosses the total limit. Use only SGR
        # padding so the two cases have identical drawing work.
        overhead = len(encode(initial, b"")) - len("0") + len(str(LIMIT // 2))
        available = (LIMIT - overhead) // 2
        for length, expected in [(available, drawn), (available + 1, original)]:
            pad = length - len(EDIT)
            long = pad % len(b"\x1b[m")
            padding = b"\x1b[0m" * long
            padding += b"\x1b[m" * ((pad - len(padding)) // len(b"\x1b[m"))
            packet = encode(initial, OPEN + padding + EDIT[len(OPEN) :])
            assert (len(packet) <= LIMIT) == (length == available)
            assert output(RESET + packet + FOLLOW) == expected, ("budget", len(packet))

        for field in range(len(initial)):
            mismatch = list(initial)
            mismatch[field] += 1
            assert output(RESET + encode(mismatch) + FOLLOW) == original, (
                "field",
                field,
            )
        # Combining marks are valid on the placeholder that introduced them.
        # They must not reach back into application cells after cursor motion.
        glyph = "\U0010eeee\u0305\u0305\u030e".encode()
        marked = EDIT.replace(b"ABC", glyph)
        assert glyph in output(RESET + encode(initial, marked))[1]
        for invalid in (
            EDIT.replace(b"ABC", b"\x1b[2;2H" + "\u0305".encode()),
            EDIT.replace(b"ABC", "A\ufe0f".encode()),
            EDIT.replace(b"ABC", "A\u200d".encode()),
            EDIT[:-1],
            EDIT + EDIT[:-1],
            EDIT.replace(ANCHOR, b"\x1b[1;1H"),
            EDIT.replace(b"ABC", b"\x1b[999X"),
            EDIT.replace(b"ABC", b"\xff"),
            EDIT.replace(b"ABC", b"\x1b[6n"),
            EDIT.replace(b"ABC", b"\x1b[?1049l"),
        ):
            assert output(RESET + encode(initial, invalid) + FOLLOW) == original
        for enter, leave in (
            (b"\x1b[4h", b"\x1b[4l"),
            (b"\x1b[?7l", b"\x1b[?7h"),
            (b"\x1b[?6h", b"\x1b[?6l"),
            (OPEN, CLOSE),
            (b"\x1b[2;23r", b"\x1b[r"),
        ):
            before = RESET + enter + ANCHOR
            assert output(before + wire + leave) == output(before + leave), enter

        # Reads in copy mode see the underlying application. Two consecutive
        # restores must both work, without leaving a synchronized update open.
        drain(fd, RESET)
        run("copy-mode")
        assert b"app" in output(wire)[1]
        restore = encode(initial, final=b"r")
        second = encode(initial, EDIT.replace(b"ABC", b"XYZ"), final=b"r")
        assert b"XYZ" in output(restore + second)[1]
        run("send-keys", "-X", "cancel")
        assert run("display-message", "-p", "#{synchronized_output_flag}") == b"0"

        # Even a complete old request arriving after a round trip to the same
        # dimensions must not overwrite a freshly repainted application.
        cut = 0
        while True:
            state = stamp(run)
            packet = encode(state)
            # The epoch can gain decimal digits during the sweep.
            if cut >= len(packet):
                break
            cursor = drain(fd, RESET)
            before = run("capture-pane", "-peN")
            if cut:
                pending(run, fd, packet[:cut])
            run("resize-window", "-y", str(ROWS - 1))
            run("resize-window", "-y", str(ROWS))
            current = stamp(run)
            assert current[1] > state[1] and current[2:] == state[2:]
            assert output(packet[cut:]) == (cursor, before), ("resize", cut)
            assert output(RESET + encode(current) + FOLLOW) == drawn
            cut += 1
        run("set-option", "-s", "codepoint-widths[0]", "U+2603=2")
        assert stamp(run)[1] > current[1]
        assert output(RESET + encode(current) + FOLLOW) == original
        assert output(RESET + encode(stamp(run)) + FOLLOW) == drawn
        verify_retained_rows(run, fd)
        print(
            f"Passed {len(wire) - 1} cancellations, {cut} round trips, row retention and receiver checks."
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tmux", required=True)
    args = parser.parse_args()
    executable = shutil.which(args.tmux)
    if not executable:
        parser.error("tmux executable not found")
    verify(str(Path(executable).resolve()))
