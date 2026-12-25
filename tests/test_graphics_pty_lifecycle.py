"""Private PTY regressions for probe cleanup (fee3ada) and cursor checks (2cf20d4)."""

import base64
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import sys
import tempfile
import termios
import unittest
from unittest.mock import patch

PROBE = Path(__file__).resolve().with_name("graphics_terminal_probe.py")
SPEC = importlib.util.spec_from_file_location(
    "capture", PROBE.with_name("cli_observation_capture.py")
)
capture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(capture)
DSR = b"\x1b[6n"
PLACE = b"\x1b_Ga=p,i=12,p=1,C=1\x1b\\"
WITHDRAW = b"\x1b_Ga=d,d=i,i=12,p=1,q=2\x1b\\"
DELETE = b"\x1b_Ga=d,d=I,i=12,q=2\x1b\\"
RESET = b"\x1b[?6l\x1b[r\x1b[?1049l"


def command(name, data):
    return {
        "name": name,
        "image_id": 12,
        "expect_reply": False,
        "bytes_base64": base64.b64encode(data).decode(),
    }


def terminal_state(fd):
    attrs = termios.tcgetattr(fd)
    # Darwin may set PENDIN when switching back to canonical input.
    attrs[3] &= ~getattr(termios, "PENDIN", 0)
    return attrs, fcntl.fcntl(fd, fcntl.F_GETFL)


def relay_state():
    handlers = tuple(
        signal.getsignal(s) for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    )
    if sys.platform == "linux":
        fds = len(os.listdir("/proc/self/fd"))
        return handlers, fds, len(os.listdir("/proc/self/task"))
    return handlers, len(os.listdir("/dev/fd"))


# Keep capture() single-threaded for signal handling and preexec_fn. Only the
# fake terminal gets the private master. The first reply gates cursor checks.
PEER = r"""
import json, os, signal, sys, termios
signal.alarm(6)
sizes, replies = json.loads(sys.argv[1])
for i, (row, col) in enumerate(replies):
    data = bytearray()
    while not data.endswith(b"\x1b[6n"):
        data.extend(os.read(0, 4096))
        if len(data) > 4096:
            raise RuntimeError("missing cursor query")
    if i == 0:
        for size in sizes:
            termios.tcsetwinsize(0, tuple(size))
    os.write(0, f"\x1b[{row};{col}R".encode())
    sys.stdout.buffer.write(data)
"""


class PrivatePtyLifecycle(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        if sys.platform == "darwin":
            # Darwin changes F_GETFL on the first write. Prime the private
            # PTY before comparing the full flags across the probe.
            os.write(self.slave, b".")
            self.assertEqual(os.read(self.master, 1), b".")
        termios.tcsetwinsize(self.slave, (24, 80))
        self.enterContext(patch.dict(os.environ, PANESKIN_OWNED_TERMINAL_PROBE="1"))

    def probe(self, case, **fields):
        fixture = self.root / "fixture.json"
        fixture.write_text(
            json.dumps({"transport": "direct", "image_ids": [12], **fields})
        )
        result = self.root / f"{case}.json"
        argv = [sys.executable, "-I", str(PROBE), "--fixture", str(fixture)]
        return argv + ["--result", str(result)], result

    def tail(self):
        data = bytearray()
        while select.select([self.master], [], [], 0)[0]:
            chunk = os.read(self.master, 4096)
            if not chunk:
                break
            data.extend(chunk)
        return bytes(data)

    def run_cleanup(self, interrupt):
        argv, result = self.probe(
            "cleanup", cleanup_commands=[command("withdraw", WITHDRAW)]
        )
        before = terminal_state(self.slave)
        # Background runners can inherit SIG_IGN, which survives exec.
        previous = signal.signal(signal.SIGINT, signal.default_int_handler)
        try:
            child = subprocess.Popen(
                argv,
                stdin=self.slave,
                stdout=self.slave,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
        finally:
            signal.signal(signal.SIGINT, previous)
        try:
            output = bytearray()
            while not output.endswith(DSR):
                self.assertTrue(select.select([self.master], [], [], 4)[0])
                output.extend(os.read(self.master, 4096))
                self.assertLessEqual(len(output), 4096)
            self.assertEqual(output[output.index(b"\x1b_G") :], WITHDRAW + DSR)
            self.assertFalse(os.get_blocking(self.slave))
            self.assertFalse(termios.tcgetattr(self.slave)[3] & termios.ICANON)
            if interrupt:
                if sys.platform == "linux":
                    # Block the reset write without guessing PTY capacity.
                    termios.tcflow(self.slave, termios.TCOOFF)
                    self.addCleanup(termios.tcflow, self.slave, termios.TCOON)
                    self.assertFalse(select.select([], [self.slave], [], 0)[1])
                child.send_signal(signal.SIGINT)
            else:
                os.write(self.master, b"\x1b[17;53R")
            code = child.wait(timeout=4)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=2)
        self.assertEqual(terminal_state(self.slave), before)
        return code, json.loads(result.read_bytes())

    def test_cleanup_reply_preserves_cursor_and_deletes_only_owned_image(self):
        code, report = self.run_cleanup(interrupt=False)
        self.assertEqual(code, 0, report)
        self.assertEqual(report["cleanup"][0]["cursor"], [17, 53])
        self.assertEqual(self.tail(), DELETE + RESET)

    def test_interrupted_cleanup_restores_local_state_under_backpressure(self):
        code, report = self.run_cleanup(interrupt=True)
        self.assertIn(code, (-signal.SIGINT, 128 + signal.SIGINT))
        self.assertEqual(report["status"], "failed")
        self.assertIn("cleanup interrupted", report["errors"])
        if sys.platform == "linux":
            self.assertTrue(any("terminal restore" in e for e in report["errors"]))

    def test_repeated_resize_before_cursor_checks(self):
        os.set_blocking(self.slave, False)
        before = terminal_state(self.slave)
        baseline = relay_state()
        cases = [
            (None, (31, 99)),
            ("current_cursor", (17, 41)),
            ("pending_wrap", (42, 121)),
            (None, (24, 80)),
        ]
        for index, (failed, final) in enumerate(cases):
            with self.subTest(failed=failed, final=final):
                sizes = [(12, 40), (50, 140), (24, 80)] * 8 + [final]
                # Paired replies agree even when the reference position is wrong.
                pos = (1, 1) if failed == "current_cursor" else (3, 7)
                wrap = (1, 1) if failed == "pending_wrap" else (9, 2)
                replies = [(1, 1), pos, pos, (4, 9), (2, 5), wrap, wrap, (3, 4), (3, 4)]
                argv, result = self.probe(
                    index, commands=[command("place", PLACE)], cursor_placement="place"
                )
                with subprocess.Popen(
                    [sys.executable, "-I", "-c", PEER, json.dumps([sizes, replies])],
                    stdin=self.master,
                    stdout=subprocess.PIPE,
                ) as peer:
                    events, meta = capture.capture(
                        argv, self.root, self.slave, seconds=4
                    )
                    wire, _ = peer.communicate(timeout=7)
                    self.assertEqual(peer.returncode, 0, meta)
                self.assertEqual(terminal_state(self.slave), before)
                self.assertEqual(relay_state(), baseline)
                self.assertEqual(meta["stop_reason"], "PTY EOF", meta)
                self.assertEqual(meta["cleanup_warnings"], [])
                wire += self.tail()
                captured = b"".join(
                    base64.b64decode(e["base64"])
                    for e in events
                    if e["kind"] == "output"
                )
                self.assertEqual(captured, wire)
                self.assertEqual(meta["output_bytes"], len(wire))
                self.assertEqual(meta["displayed_output_bytes"], len(wire))
                sizes_seen = [
                    (e["rows"], e["columns"]) for e in events if e["kind"] == "resize"
                ]
                self.assertEqual(sizes_seen[-1], final)
                self.assertEqual(wire.count(DSR), len(replies))
                self.assertEqual(wire.count(PLACE), 5)
                rows, cols = final
                self.assertEqual(wire.count(f"\x1b[8;{cols}H".encode()), 2)
                self.assertIn(f"\x1b[2;{rows - 2}r".encode(), wire)
                self.assertTrue(wire.endswith(DELETE + RESET))
                report = json.loads(result.read_bytes())
                self.assertFalse(report["screen_present_verified"])
                self.assertEqual(meta["returncode"], int(failed is not None))
                rejected = [
                    c["name"] for c in report["cursor_checks"] if not c["passed"]
                ]
                self.assertEqual(rejected, [failed] if failed else [])


if __name__ == "__main__":
    unittest.main()
