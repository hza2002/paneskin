#!/usr/bin/env python3
"""Exercise the proxy inside a private controlling terminal, never the user's TTY."""

import argparse
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import time
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/debug/paneskin"
TIMEOUT = 8.0


class TerminalProcess:
    def __init__(self, script=None, command=None):
        self.master, self.slave = pty.openpty()
        attrs = termios.tcgetattr(self.slave)
        attrs[1] |= termios.OPOST | termios.ONLCR
        attrs[3] |= termios.ICANON | termios.ECHO | termios.ISIG
        termios.tcsetattr(self.slave, termios.TCSANOW, attrs)
        self.before = termios.tcgetattr(self.slave)
        self.resize(24, 80)
        self.output = bytearray()

        def control_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        # All test children have their own deadline, including if the proxy crashes.
        prelude = "import signal; signal.alarm(8); "
        if command is None:
            command = [sys.executable, "-c", prelude + script]
        try:
            self.process = subprocess.Popen(
                [str(BINARY), "run", "--", *command],
                stdin=self.slave,
                stdout=self.slave,
                stderr=self.slave,
                preexec_fn=control_terminal,
                close_fds=True,
            )
        except BaseException:
            os.close(self.master)
            os.close(self.slave)
            raise

    def resize(self, rows, columns):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))

    def send(self, data):
        os.write(self.master, data)

    def read(self, timeout):
        if select.select([self.master], [], [], timeout)[0]:
            try:
                self.output.extend(os.read(self.master, 65536))
            except OSError as error:
                if error.errno != errno.EIO:
                    raise

    def until(self, marker):
        deadline = time.monotonic() + TIMEOUT
        while marker not in self.output:
            if time.monotonic() >= deadline:
                raise AssertionError(f"timed out waiting for {marker!r}; output tail={bytes(self.output[-512:])!r}")
            self.read(min(0.05, max(0, deadline - time.monotonic())))
            if self.process.poll() is not None and marker not in self.output:
                self.read(0)
                if marker not in self.output:
                    raise AssertionError(f"proxy exited {self.process.returncode}; output tail={bytes(self.output[-512:])!r}")

    def finish(self, expected_status):
        deadline = time.monotonic() + TIMEOUT
        while self.process.poll() is None:
            if time.monotonic() >= deadline:
                raise AssertionError(f"proxy did not exit; output tail={bytes(self.output[-512:])!r}")
            self.read(0.05)
        while select.select([self.master], [], [], 0)[0]:
            previous = len(self.output)
            self.read(0)
            if len(self.output) == previous:
                break
        if self.process.returncode != expected_status:
            raise AssertionError(f"expected status {expected_status}, got {self.process.returncode}; output tail={bytes(self.output[-512:])!r}")
        # macOS revokes the slave when its controlling session leader exits;
        # the master still exposes the terminal's actual restored attributes.
        if termios.tcgetattr(self.master) != self.before:
            raise AssertionError("proxy failed to restore outer terminal attributes")
        return bytes(self.output)

    def close(self):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGTERM)
            # SIGTERM is pending while stopped; resume so cleanup can run.
            os.killpg(self.process.pid, signal.SIGCONT)
            try:
                self.process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait(timeout=1)
        os.close(self.master)
        os.close(self.slave)


@unittest.skipUnless(sys.platform in ("darwin", "linux"), "PTY harness supports macOS/Linux")
class ProxySmokeTests(unittest.TestCase):
    def launch(self, script):
        process = TerminalProcess(script)
        self.addCleanup(process.close)
        return process

    def test_spawn_failure_restores_terminal(self):
        process = TerminalProcess(command=["/paneskin-test/nonexistent-program"])
        self.addCleanup(process.close)
        output = process.finish(1)
        self.assertIn(b"PS_SESSION_FAILED", output)

    def test_canonical_input_and_exit(self):
        process = self.launch(
            "import os; os.write(1,b'READY\\n'); data=os.read(0,100); "
            "os.write(1,b'RECEIVED:'+data); raise SystemExit(23)"
        )
        process.until(b"READY")
        process.send(b"hello\n")
        output = process.finish(23)
        self.assertIn(b"RECEIVED:hello\r\n", output)

    def test_raw_binary_input_output(self):
        process = self.launch(
            "import os,tty; tty.setraw(0); os.write(1,b'READY'); "
            "data=b''\nwhile len(data)<6: data+=os.read(0,6-len(data))\n"
            "os.write(1,b'RESULT:'+data)"
        )
        process.until(b"READY")
        payload = b"\x00\x03\x1b\xff\r\n"
        process.send(payload)
        self.assertEqual(process.finish(0), b"READYRESULT:" + payload)

    def test_large_output_and_tail_are_preserved(self):
        process = self.launch(
            "import os,tty; tty.setraw(0); data=bytes(range(256))*4096+b'TAIL'; "
            "offset=0\nwhile offset<len(data): offset+=os.write(1,data[offset:])"
        )
        expected = bytes(range(256)) * 4096 + b"TAIL"
        actual = process.finish(0)
        self.assertEqual(len(actual), len(expected))
        self.assertTrue(actual == expected, "binary output differs from expected payload")

    def test_child_signal_exit(self):
        process = self.launch("import os; os.kill(os.getpid(),signal.SIGTERM)")
        process.finish(-signal.SIGTERM)

    def test_external_term_is_forwarded_to_child(self):
        process = self.launch(
            "import os,time; "
            "signal.signal(signal.SIGTERM,lambda *_:(os.write(1,b'TERMINATED'),os._exit(42))); "
            "os.write(1,b'READY'); time.sleep(6)"
        )
        process.until(b"READY")
        os.kill(process.process.pid, signal.SIGTERM)
        self.assertIn(b"TERMINATED", process.finish(42))

    def test_suspend_restores_terminal_and_resume_preserves_input(self):
        process = self.launch(
            "import os; os.write(1,b'READY'); data=os.read(0,100); "
            "os.write(1,b'RESUMED:'+data)"
        )
        process.until(b"READY")
        os.kill(process.process.pid, signal.SIGTSTP)
        deadline = time.monotonic() + TIMEOUT
        while True:
            pid, status = os.waitpid(process.process.pid, os.WNOHANG | os.WUNTRACED)
            if pid:
                self.assertTrue(os.WIFSTOPPED(status), f"proxy exited instead of stopping: {status}")
                break
            if time.monotonic() >= deadline:
                self.fail("proxy did not suspend")
            process.read(0.01)
        self.assertEqual(termios.tcgetattr(process.slave), process.before)
        os.kill(process.process.pid, signal.SIGCONT)
        process.send(b"hello\n")
        self.assertIn(b"RESUMED:hello\r\n", process.finish(0))

    def test_control_c_reaches_child(self):
        process = self.launch(
            "import os,time; "
            "signal.signal(signal.SIGINT,lambda *_:(os.write(1,b'INTERRUPTED'),os._exit(33))); "
            "os.write(1,b'READY'); time.sleep(6)"
        )
        process.until(b"READY")
        process.send(b"\x03")
        self.assertIn(b"INTERRUPTED", process.finish(33))

    def test_resize_reaches_child(self):
        process = self.launch(
            "import os,time; size=os.get_terminal_size(0); "
            "os.write(1,f'INITIAL:{size.lines},{size.columns} READY'.encode()); "
            "deadline=time.monotonic()+5\n"
            "while time.monotonic()<deadline:\n"
            " size=os.get_terminal_size(0)\n"
            " if (size.lines,size.columns)==(37,111): os.write(1,b'RESIZED'); break\n"
            " time.sleep(.01)\n"
            "else: raise SystemExit(44)"
        )
        process.until(b"READY")
        self.assertIn(b"INITIAL:24,80", process.output)
        process.resize(37, 111)
        self.assertIn(b"RESIZED", process.finish(0))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=BINARY)
    arguments, remaining = parser.parse_known_args()
    BINARY = arguments.binary.resolve()
    if not BINARY.is_file():
        parser.error(f"binary not found: {BINARY}; run cargo build first")
    unittest.main(argv=[sys.argv[0], *remaining], verbosity=2)
