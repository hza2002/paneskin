"""Private-PTY probe lifecycle tests; the fake host does not verify display."""

import base64
from collections import deque
import errno
import json
import os
from pathlib import Path
import pty
import re
import select
import subprocess
import sys
import tempfile
import termios
import time
import unittest


PROBE = Path(__file__).with_name("graphics_terminal_probe.py")
PACKET = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\|\x1b\[6n")


@unittest.skipUnless(os.name == "posix", "requires a private Unix PTY")
class ProbePtyTests(unittest.TestCase):
    def exercise(self, mode):
        def command(name, header, reply):
            return {
                "name": name,
                "image_id": 12,
                "expect_reply": reply,
                "bytes_base64": base64.b64encode(
                    b"\x1b_G" + header + b"\x1b\\"
                ).decode(),
            }

        with tempfile.TemporaryDirectory(prefix="paneskin-probe-pty-") as directory:
            root = Path(directory)
            fixture = root / "fixture.json"
            result = root / "result.json"
            fixture.write_text(
                json.dumps(
                    {
                        "transport": "direct",
                        "image_ids": [12],
                        "commands": [
                            command("static_place", b"a=p,i=12,p=1,C=1", True)
                        ],
                        "cleanup_commands": [
                            command("delete", b"a=d,d=I,i=12,q=2", False)
                        ],
                    }
                )
            )
            master, slave = pty.openpty()
            before = termios.tcgetattr(slave)
            env = os.environ.copy()
            env["PANESKIN_OWNED_TERMINAL_PROBE"] = "1"
            process = None
            output = bytearray()
            pending = bytearray()
            responses = deque()
            next_fragment = 0.0
            saw_delete = False
            try:
                process = subprocess.Popen(
                    [
                        sys.executable,
                        str(PROBE),
                        "--fixture",
                        str(fixture),
                        "--result",
                        str(result),
                    ],
                    stdin=slave,
                    stdout=slave,
                    stderr=slave,
                    env=env,
                    close_fds=True,
                    start_new_session=True,
                )
                os.set_blocking(master, False)
                deadline = time.monotonic() + 8.0
                while True:
                    now = time.monotonic()
                    if now >= deadline:
                        self.fail("private probe process exceeded parent deadline")
                    writable = [master] if responses and now >= next_fragment else []
                    readable, ready, _ = select.select([master], writable, [], 0.01)
                    if readable:
                        try:
                            chunk = os.read(master, 65536)
                        except OSError as error:
                            if error.errno != errno.EIO:
                                raise
                            chunk = b""
                        output.extend(chunk)
                        pending.extend(chunk)
                        while match := PACKET.search(pending):
                            header = bytes(match[1]) if match[1] is not None else None
                            del pending[: match.end()]
                            if header is None:
                                if mode != "timeout":
                                    responses.extend([b"\x1b[", b"12;", b"34R"])
                            elif b"a=d" in header:
                                saw_delete = True
                            elif mode != "timeout":
                                message = (
                                    b"EINVAL: synthetic rejection"
                                    if mode == "reject"
                                    else b"OK"
                                )
                                responses.extend(
                                    [b"\x1b_Gi=", b"12;" + message, b"\x1b\\"]
                                )
                    if ready:
                        fragment = responses.popleft()
                        sent = os.write(master, fragment)
                        if sent < len(fragment):
                            responses.appendleft(fragment[sent:])
                        next_fragment = time.monotonic() + 0.002
                    if process.poll() is not None and not readable:
                        break
                process.wait(timeout=1)
                restored = termios.tcgetattr(slave)
                # BSD may mark pending input for reprocessing when canonical
                # mode is restored. PENDIN is kernel bookkeeping, not a mode
                # changed by the probe; compare every other termios field.
                restored[3] &= ~getattr(termios, "PENDIN", 0)
                before[3] &= ~getattr(termios, "PENDIN", 0)
                self.assertEqual(restored, before)
                self.assertNotIn(b"Traceback", output)
                self.assertTrue(result.is_file(), output.decode(errors="replace"))
                report = json.loads(result.read_bytes())
                self.assertFalse(report["screen_present_verified"])
                self.assertEqual(report["cursor_checks"], [])
                self.assertTrue(saw_delete)
                self.assertIn(b"\x1b[?1049l", output)
                return process.returncode, report
            finally:
                if process is not None and process.poll() is None:
                    process.kill()
                    process.wait(timeout=2)
                os.close(master)
                os.close(slave)

    def test_split_replies_write_success_report_and_restore_termios(self):
        code, report = self.exercise("success")
        self.assertEqual(code, 0)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["commands"][0]["cursor"], [12, 34])
        self.assertEqual(report["cleanup"][0]["status"], "passed")

    def test_error_ack_writes_failure_report_and_restores_termios(self):
        code, report = self.exercise("reject")
        self.assertEqual(code, 1)
        self.assertEqual(report["status"], "failed")
        self.assertIn("synthetic rejection", report["commands"][0]["error"])
        self.assertEqual(report["cleanup"][0]["status"], "passed")

    def test_missing_reply_times_out_with_report_and_restores_termios(self):
        code, report = self.exercise("timeout")
        self.assertEqual(code, 1)
        self.assertEqual(report["status"], "failed")
        self.assertIn("deadline", report["commands"][0]["error"])
        self.assertEqual(report["cleanup"][0]["status"], "failed")


if __name__ == "__main__":
    unittest.main()
