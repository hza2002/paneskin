#!/usr/bin/env python3
"""Exercise the proxy inside a private controlling terminal, never the user's TTY."""

import argparse
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import resource
import select
import signal
import struct
import subprocess
import sys
import termios
import tempfile
import time
import unittest


BINARY = Path(__file__).resolve().parents[1] / "target/debug/paneskin"
TIMEOUT = 8.0


class TerminalProcess:
    def __init__(self, script=None, command=None, pass_fds=(), stderr=None, setup=None):
        self.home = tempfile.TemporaryDirectory(prefix="paneskin-pty-test-")
        child_env = os.environ.copy()
        child_env["HOME"] = self.home.name
        child_env["XDG_DATA_HOME"] = str(Path(self.home.name) / "data")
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
            if setup is not None:
                setup()

        # All test children have their own deadline, including if the proxy crashes.
        prelude = "import signal; signal.alarm(8); "
        if command is None:
            command = [sys.executable, "-c", prelude + script]
        try:
            self.process = subprocess.Popen(
                [str(BINARY), "run", "--", *command],
                stdin=self.slave,
                stdout=self.slave,
                stderr=self.slave if stderr is None else stderr,
                preexec_fn=control_terminal,
                close_fds=True,
                pass_fds=pass_fds,
                env=child_env,
            )
        except BaseException:
            os.close(self.master)
            os.close(self.slave)
            self.home.cleanup()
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

    def until(self, marker, timeout=TIMEOUT):
        deadline = time.monotonic() + timeout
        while marker not in self.output:
            if time.monotonic() >= deadline:
                raise AssertionError(f"timed out waiting for {marker!r}; output tail={bytes(self.output[-512:])!r}")
            self.read(min(0.05, max(0, deadline - time.monotonic())))
            if self.process.poll() is not None and marker not in self.output:
                self.read(0)
                if marker not in self.output:
                    raise AssertionError(f"proxy exited {self.process.returncode}; output tail={bytes(self.output[-512:])!r}")

    def stopped(self, timeout=2.0, *, drain=True):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pid, status = os.waitpid(self.process.pid, os.WNOHANG | os.WUNTRACED)
            if pid:
                if os.WIFSTOPPED(status):
                    return
                self.process.returncode = os.waitstatus_to_exitcode(status)
                raise AssertionError(f"proxy exited instead of stopping: {status}")
            if drain:
                self.read(0.01)
            else:
                time.sleep(0.01)
        raise AssertionError("proxy did not stop")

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

    def events(self):
        path, = Path(self.home.name).rglob("session-*.0.jsonl")
        return [json.loads(line) for line in path.read_bytes().splitlines()]

    def disconnect(self):
        os.close(self.master)
        self.master = None

    def close(self):
        try:
            if self.process.poll() is None:
                self.process.terminate()
                # SIGTERM is pending while stopped; resume so cleanup can run.
                self.process.send_signal(signal.SIGCONT)
                try:
                    self.process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait(timeout=1)
        finally:
            if self.master is not None:
                os.close(self.master)
            os.close(self.slave)
            self.home.cleanup()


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

    def test_diagnostic_file_limit_preserves_app_and_complete_records(self):
        for limit, redirect in [(0, False), (1, False), (256, False), (0, True)]:
            with self.subTest(limit=limit, redirect=redirect), tempfile.TemporaryFile() as report:
                def limit_files():
                    resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
                    signal.signal(signal.SIGXFSZ, signal.SIG_DFL)

                process = TerminalProcess(
                    command=["/bin/sh", "-c", "printf started; exit 47"], setup=limit_files,
                    stderr=report if redirect else None,
                )
                self.addCleanup(process.close)
                output = process.finish(47)
                self.assertIn(b"started", output)
                if redirect:
                    self.assertEqual(report.tell(), 0)
                else:
                    self.assertIn(b"PS_LOG_INCOMPLETE", output)
                    self.assertIn(b"limit_reached=true", output)
                    self.assertIn(b"storage_failed=false", output)
                    self.assertIn(b"ulimit -f", output)
                saved = 0
                for log in Path(process.home.name).rglob("session-*.jsonl"):
                    self.assertLessEqual(log.stat().st_size, limit)
                    for record in log.read_bytes().splitlines():
                        self.assertIn("event", json.loads(record))
                        saved += 1
                if not redirect:
                    self.assertEqual(b"logs --session " in output, saved > 0)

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

    def test_keyboard_control_z_stops_canonical_child_and_wrapper(self):
        process = self.launch(
            "import os; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
            "os.write(1,b'READY'); data=os.read(0,100); os.write(1,b'RESUMED:'+data)"
        )
        process.until(b"READY")
        process.send(b"\x1a")
        process.stopped()
        self.assertEqual(termios.tcgetattr(process.master), process.before)
        os.kill(process.process.pid, signal.SIGCONT)
        process.send(b"hello\n")
        self.assertIn(b"RESUMED:hello\r\n", process.finish(0))

    def test_queued_stop_does_not_override_resume_or_exit(self):
        for exited in (False, True):
            with self.subTest(exited=exited):
                process = self.launch(
                    "import os,time; signal.signal(signal.SIGCONT,lambda *_:os._exit(42)); "
                    "os.write(1,f'{os.getpid()} {os.getppid()} READY'.encode()); time.sleep(6)"
                )
                process.until(b"READY")
                application, monitor = map(int, process.output.split()[:2])
                # Hold the relay while the monitor queues the application's
                # stop report. A single CONT must be enough to resume both.
                os.kill(process.process.pid, signal.SIGSTOP)
                process.stopped()
                os.kill(application, signal.SIGSTOP)
                deadline = time.monotonic() + 2
                while True:
                    state = subprocess.run(
                        ["ps", "-o", "stat=", "-p", str(application)],
                        capture_output=True, text=True, timeout=1,
                    ).stdout.strip()
                    if state.startswith("T"):
                        break
                    self.assertLess(time.monotonic(), deadline, "application did not stop")
                    time.sleep(.01)
                if exited:
                    os.kill(application, signal.SIGKILL)
                    self.assert_process_exited(monitor)
                os.kill(process.process.pid, signal.SIGCONT)
                process.finish(-signal.SIGKILL if exited else 42)

    def test_resume_supersedes_late_stop_report_but_not_a_new_stop(self):
        for attempt in range(8):
            with self.subTest(attempt=attempt):
                process = self.launch(
                    "import os; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
                    "signal.signal(signal.SIGCONT,lambda *_:os.write(1,b'CONT')); "
                    "os.write(1,f'{os.getpid()} READY'.encode()); "
                    "data=os.read(0,100); os.write(1,b'RESUMED:'+data)"
                )
                process.until(b"READY")
                application = int(process.output.split()[0])
                os.kill(process.process.pid, signal.SIGSTOP)
                process.stopped()
                # Resume immediately, without waiting for the monitor to
                # observe this stop. Its report can arrive after our CONT.
                os.kill(application, signal.SIGSTOP)
                os.kill(process.process.pid, signal.SIGCONT)
                try:
                    process.until(b"CONT", timeout=2)
                except AssertionError:
                    # A re-stopped relay can have unread terminal output.
                    process.disconnect()
                    raise

                # A later stop must still restore the terminal and suspend.
                process.send(b"\x1a")
                process.stopped()
                self.assertEqual(termios.tcgetattr(process.master), process.before)
                os.kill(process.process.pid, signal.SIGCONT)
                process.send(b"hello\n")
                output = process.finish(0)
                self.assertEqual(output.count(b"CONT"), 2)
                self.assertIn(b"RESUMED:hello\r\n", output)

    def test_one_resume_delivers_one_continue_to_application(self):
        # Signal coalescing can hide a duplicate resume request. Repeat the real
        # lifecycle so this also checks scheduler-dependent delivery boundaries.
        for attempt in range(12):
            with self.subTest(attempt=attempt):
                process = self.launch(
                    "import os,time; count=[]; "
                    "signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
                    "signal.signal(signal.SIGCONT,lambda *_:count.append(1)); "
                    "os.write(1,b'READY'); os.read(0,100); time.sleep(.03); "
                    "os.write(1,f'CONTCOUNT:{len(count)}'.encode())"
                )
                process.until(b"READY")
                process.send(b"\x1a")
                process.stopped()
                os.kill(process.process.pid, signal.SIGCONT)
                process.send(b"go\n")
                self.assertIn(b"CONTCOUNT:1", process.finish(0))

    def test_continue_to_running_application_is_delivered_once(self):
        process = self.launch(
            "import os,time; count=[]; "
            "signal.signal(signal.SIGCONT,lambda *_:(count.append(1),os.write(1,b'CONTINUED'))); "
            "os.write(1,b'READY'); os.read(0,100); time.sleep(.03); "
            "os.write(1,f'CONTCOUNT:{len(count)}'.encode())"
        )
        process.until(b"READY")
        os.kill(process.process.pid, signal.SIGCONT)
        process.until(b"CONTINUED")
        process.send(b"go\n")
        self.assertTrue(process.finish(0).endswith(b"CONTCOUNT:1"))

    def test_custom_suspend_character_stops_canonical_child(self):
        process = self.launch(
            "import os,termios; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
            "attrs=termios.tcgetattr(0); attrs[6][termios.VSUSP]=b'\\x19'; "
            "termios.tcsetattr(0,termios.TCSANOW,attrs); "
            "os.write(1,b'READY'); data=os.read(0,100); os.write(1,b'RESUMED:'+data)"
        )
        process.until(b"READY")
        process.send(b"\x19")
        process.stopped()
        os.kill(process.process.pid, signal.SIGCONT)
        process.send(b"hello\n")
        self.assertIn(b"RESUMED:hello\r\n", process.finish(0))

    def test_quoted_control_z_remains_canonical_input(self):
        process = self.launch(
            "import os; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
            "os.write(1,b'READY'); os.write(1,b'RESULT:'+os.read(0,100))"
        )
        process.until(b"READY")
        process.send(b"\x16\x1a\n")
        self.assertIn(b"RESULT:\x1a\r\n", process.finish(0))

    def test_application_suspend_handler_is_respected(self):
        process = self.launch(
            "import os,time; "
            "signal.signal(signal.SIGTSTP,lambda *_:(os.write(1,b'HANDLED'),os._exit(35))); "
            "os.write(1,b'READY'); time.sleep(6)"
        )
        process.until(b"READY")
        process.send(b"\x1a")
        self.assertIn(b"HANDLED", process.finish(35))

    def test_raw_control_z_remains_application_input(self):
        process = self.launch(
            "import os,tty; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
            "tty.setraw(0); os.write(1,b'READY'); os.write(1,b'RESULT:'+os.read(0,1))"
        )
        process.until(b"READY")
        process.send(b"\x1a")
        self.assertEqual(process.finish(0), b"READYRESULT:\x1a")

    def test_descendant_held_terminal_preserves_primary_child_status(self):
        release_read, release_write = os.pipe()
        self.addCleanup(os.close, release_write)
        try:
            process = TerminalProcess(
                script=(
                    "import os; signal.signal(signal.SIGHUP,signal.SIG_IGN); pid=os.fork()\n"
                    "if pid==0:\n"
                    f" signal.alarm(6); os.read({release_read},1); os._exit(0)\n"
                    "os.write(1,b'DESCENDANT READY'); os._exit(23)"
                ),
                pass_fds=(release_read,),
            )
        finally:
            os.close(release_read)
        self.addCleanup(process.close)
        process.until(b"READY")
        started = time.monotonic()
        output = process.finish(23)
        self.assertLess(time.monotonic()-started, 4.0, "descendant delayed proxy exit")
        # macOS revokes the slave at session-leader exit; Linux may retain it
        # until the bounded drain expires. Both must preserve the primary status.
        self.assertIn(b"READY", output)

    def test_slow_outer_terminal_preserves_primary_child_status(self):
        process = self.launch(
            "import os,tty; tty.setraw(0); os.write(1,b'READY'); os.read(0,1); "
            "data=b'X'*131072; offset=0\n"
            "while offset<len(data): offset+=os.write(1,data[offset:])\n"
            "os._exit(23)"
        )
        process.until(b"READY")
        process.send(b"g")
        # Hold back outer reads beyond the post-exit drain deadline. The child
        # payload fits the proxy's queue, so child exit does not depend on reads.
        time.sleep(3)
        output = process.finish(23)
        self.assertIn(b"[PaneSkin", output, "bounded drain needs an actionable warning")
        warning, = (e for e in process.events() if e.get("code") == "PS_OUTPUT_DRAIN_TIMEOUT")
        self.assertIn(warning["next"].encode(), output)
        self.assertEqual(output.count(b"paneskin logs --session"), 1)

    def full_pipe(self):
        reader, writer = os.pipe()
        self.addCleanup(os.close, reader)
        self.addCleanup(os.close, writer)
        os.set_blocking(writer, False)
        # Even a full-size atomic write can fail with room for a short report.
        filled = 0
        for size in (4096, 1):
            with self.assertRaises(BlockingIOError):
                while True:
                    filled += os.write(writer, b"Z" * size)
        return reader, writer, filled

    def test_nonblocking_stderr_recovers_after_temporary_backpressure(self):
        reader, writer, filled = self.full_pipe()
        flags = fcntl.fcntl(writer, fcntl.F_GETFL)
        with tempfile.TemporaryDirectory() as home, subprocess.Popen(
            [str(BINARY), "run", "--", "/paneskin-test/nonexistent-program"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=writer,
            env=dict(os.environ, HOME=home, XDG_DATA_HOME=home),
        ) as process:
            # An immediate EAGAIN must not discard the error or its log link.
            with self.assertRaises(subprocess.TimeoutExpired):
                process.wait(timeout=0.25)
            while filled:
                filled -= len(os.read(reader, filled))
            self.assertEqual(process.wait(timeout=TIMEOUT), 1)
            self.assertTrue(select.select([reader], [], [], 0)[0])
            output = os.read(reader, 65536)
            self.assertEqual(output.count(b"PS_SESSION_FAILED"), 1)
            self.assertEqual(output.count(b"paneskin logs --session"), 1)
            self.assertEqual(fcntl.fcntl(writer, fcntl.F_GETFL), flags)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin reports readiness only at PIPE_BUF")
    def test_short_warning_fits_below_the_pipe_readiness_threshold(self):
        for blocking in (False, True):
            with self.subTest(blocking=blocking), tempfile.TemporaryDirectory() as home:
                reader, writer, filled = self.full_pipe()
                os.set_blocking(writer, blocking)
                room = os.fpathconf(writer, "PC_PIPE_BUF") - 1
                self.assertEqual(len(os.read(reader, room)), room)
                self.assertFalse(select.select([], [writer], [], 0)[1])
                result = subprocess.run(
                    [str(BINARY), "run", "--", "/paneskin-test/nonexistent-program"],
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=writer,
                    env=dict(os.environ, HOME=home, XDG_DATA_HOME=home), timeout=TIMEOUT,
                )
                self.assertEqual(result.returncode, 1)
                self.assertEqual(os.read(reader, filled - room), b"Z" * (filled - room))
                self.assertTrue(select.select([reader], [], [], 0)[0])
                self.assertIn(b"PS_SESSION_FAILED", os.read(reader, room))
                self.assertEqual(os.get_blocking(writer), blocking)

    def test_stalled_stderr_cannot_hold_a_completed_session_open(self):
        _, writer, _ = self.full_pipe()
        os.set_blocking(writer, True)
        flags = fcntl.fcntl(writer, fcntl.F_GETFL)
        process = TerminalProcess(
            "import os,tty; tty.setraw(0); os.write(1,b'READY'); os.read(0,1); "
            "data=b'X'*131072\n"
            "while data: data=data[os.write(1,data):]\n"
            "os.kill(os.getpid(),signal.SIGTERM)",
            stderr=writer,
        )
        self.addCleanup(process.close)
        process.until(b"READY")
        process.send(b"g")
        # Force an output-drain warning. Then read the outer tty normally
        # while the independent stderr pipe stays full until after exit.
        time.sleep(3)
        process.finish(-signal.SIGTERM)
        self.assertEqual(fcntl.fcntl(writer, fcntl.F_GETFL), flags)
        events = process.events()
        warning, = (e for e in events if e.get("code") == "PS_OUTPUT_DRAIN_TIMEOUT")
        self.assertIn("check terminal responsiveness", warning["next"])
        self.assertEqual(events[-1]["signal"], signal.SIGTERM)

    def test_disconnect_during_warning_keeps_the_logged_application_status(self):
        cases = []
        for blocking, status in [(False, 47), (True, -signal.SIGTERM), (False, -signal.SIGHUP)]:
            reader, writer, filled = self.full_pipe()
            os.set_blocking(writer, blocking)
            finish = f"os._exit({status})" if status > 0 else f"os.kill(os.getpid(), {-status})"
            process = TerminalProcess(
                "import os,tty; tty.setraw(0); os.write(1,b'READY'); os.read(0,1)\n"
                "data=b'X'*131072\n"
                "while data: data=data[os.write(1,data):]\n" + finish,
                stderr=writer,
            )
            self.addCleanup(process.close)
            process.until(b"READY")
            cases.append((process, reader, filled, status))
        for process, *_ in cases:
            process.send(b"g")
        deadline = time.monotonic() + TIMEOUT
        for process, reader, filled, status in cases:
            with self.subTest(status=status):
                # Keep both outputs full until the result appears in the log.
                # Then close only the controlling terminal.
                home = Path(process.home.name)
                while not any(b'"session_finished"' in p.read_bytes()
                              for p in home.rglob("session-*.0.jsonl")):
                    self.assertLess(time.monotonic(), deadline, "missing session result")
                    time.sleep(.01)
                self.assertIsNone(process.process.poll())
                process.disconnect()
                while filled:
                    filled -= len(os.read(reader, filled))
                self.assertEqual(process.process.wait(timeout=TIMEOUT), status)
                events = process.events()
                self.assertTrue(any(e.get("code") == "PS_OUTPUT_DRAIN_TIMEOUT" for e in events))
                key = "exit_code" if status > 0 else "signal"
                self.assertEqual(events[-1][key], abs(status))

    def tracked_application(self):
        process = self.launch(
            "import os,time; "
            "os.write(1,f'APP:{os.getpid()} MON:{os.getppid()} READY'.encode()); time.sleep(6)"
        )
        process.until(b"READY")
        application = int(bytes(process.output).split(b"APP:",1)[1].split()[0])
        monitor = int(bytes(process.output).split(b"MON:",1)[1].split()[0])
        return process, application, monitor

    def assert_process_exited(self, pid):
        deadline = time.monotonic()+1
        while time.monotonic()<deadline:
            status = subprocess.run(
                ["ps", "-o", "stat=", "-p", str(pid)],
                capture_output=True, text=True, timeout=2,
            ).stdout.strip()
            if not status or status.startswith("Z"):
                return
            time.sleep(.01)
        self.fail(f"tracked test process {pid} remained alive after proxy cleanup")

    def test_monitor_crash_restores_terminal_and_releases_application(self):
        process, application, monitor = self.tracked_application()
        os.kill(monitor, signal.SIGKILL)
        self.assertIn(b"PS_SESSION_FAILED", process.finish(1))
        self.assert_process_exited(application)
        failure = process.events()[-1]
        self.assertEqual(failure["event"], "session_failed")
        self.assertEqual(failure["operation"], "receive application status")
        self.assertEqual(failure["monitor_signal"], signal.SIGKILL)

    def test_closed_outer_terminal_exits_without_panic_or_child_leak(self):
        process, application, monitor = self.tracked_application()
        process.disconnect()
        status = process.process.wait(timeout=3)
        self.assertEqual(status, -signal.SIGHUP)
        self.assertEqual(process.events()[-1]["signal"], signal.SIGHUP)
        self.assert_process_exited(application)
        self.assert_process_exited(monitor)

    def test_monitor_crash_during_terminal_hangup_keeps_monitor_status(self):
        process, application, monitor = self.tracked_application()
        # Stop the monitor so the disconnected relay must wait for its response.
        os.kill(monitor, signal.SIGSTOP)
        process.disconnect()
        os.kill(monitor, signal.SIGKILL)
        self.assertEqual(process.process.wait(timeout=3), 1)
        failure = process.events()[-1]
        self.assertEqual(failure["event"], "session_failed")
        self.assertEqual(failure["monitor_signal"], signal.SIGKILL)
        self.assert_process_exited(application)

    def test_hangup_wakes_a_suspended_application_to_handle_the_signal(self):
        process = self.launch(
            "import os; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
            "signal.signal(signal.SIGHUP,lambda *_:os._exit(42)); "
            "os.write(1,b'READY'); os.read(0,1)"
        )
        process.until(b"READY")
        process.send(b"\x1a")
        process.stopped()
        process.disconnect()
        os.kill(process.process.pid, signal.SIGCONT)
        self.assertEqual(process.process.wait(timeout=3), 42)
        self.assertTrue(process.events()[-1]["terminal_hangup"])

    def test_hangup_during_output_drain_preserves_exit_and_disconnect(self):
        process = self.launch(
            "import os,tty; tty.setraw(0); "
            "os.write(1,f'{os.getppid()} READY'.encode()); os.read(0,1); "
            "data=b'X'*131072\n"
            "while data: data=data[os.write(1,data):]\n"
            "os._exit(42)"
        )
        process.until(b"READY")
        monitor = int(process.output.split()[0])
        process.send(b"g")
        # Leave more than a PTY buffer unread until the monitor has exited.
        self.assert_process_exited(monitor)
        process.disconnect()
        self.assertEqual(process.process.wait(timeout=3), 42)
        self.assertTrue(process.events()[-1]["terminal_hangup"])

    def test_hangup_preserves_final_output_handler_exit_and_signals_once(self):
        # The handler writes more than a PTY buffer before exiting. A second
        # hangup or an early close of the inner PTY changes the result.
        process = self.launch(
            "import os,time,tty; tty.setraw(0); calls=[]\n"
            "def hangup(*_):\n"
            " calls.append(1)\n"
            " if len(calls)>1: os._exit(43)\n"
            " data=b'X'*131072\n"
            " while data: data=data[os.write(1,data):]\n"
            " time.sleep(.05); os._exit(42)\n"
            "signal.signal(signal.SIGHUP,hangup); os.write(1,b'READY'); time.sleep(6)"
        )
        process.until(b"READY")
        process.disconnect()
        self.assertEqual(process.process.wait(timeout=3), 42)
        finished = process.events()[-1]
        self.assertEqual(finished["event"], "session_finished")
        self.assertEqual(finished["exit_code"], 42)
        self.assertTrue(finished["terminal_hangup"])

    def test_hangup_preserves_exit_queued_during_monitor_cleanup(self):
        for count, code in [(0, 0), (65537, 23), (131072, 47), (262144, 125)]:
            with self.subTest(count=count, code=code):
                process = self.launch(
                    "import os,tty; tty.setraw(0); monitor=os.getppid()\n"
                    "def hangup(*_):\n"
                    " os.kill(monitor,signal.SIGSTOP)\n"
                    f" data=b'X'*{count}\n"
                    " while data: data=data[os.write(1,data):]\n"
                    f" os._exit({code})\n"
                    "signal.signal(signal.SIGHUP,hangup); "
                    "os.write(1,f'{monitor} {os.ttyname(0)} READY'.encode()); signal.pause()"
                )
                process.until(b"READY")
                pid, path, _ = bytes(process.output).split()
                monitor = int(pid)
                self.assertEqual(os.getsid(monitor), monitor)
                # Hold the monitor until the relay has closed its controller.
                # Observing the private slave avoids guessing the deadline.
                slave = os.open(path, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
                try:
                    poll = select.poll()
                    poll.register(slave, select.POLLHUP)
                    self.assertFalse(poll.poll(0))
                    process.disconnect()
                    self.assertTrue(any(flags & select.POLLHUP for _, flags in poll.poll(2000)))
                finally:
                    os.close(slave)
                    if process.process.poll() is None and os.getsid(monitor) == monitor:
                        os.kill(monitor, signal.SIGCONT)
                status = process.process.wait(timeout=3)
                events = process.events()
                self.assertEqual(status, code, events)
                self.assertEqual(events[-1]["exit_code"], code)
                self.assertTrue(events[-1]["terminal_hangup"])
                self.assertTrue(any(
                    event.get("code") == "PS_TRANSPORT_FAILED"
                    and event.get("error_kind") == "TimedOut"
                    for event in events
                ), events)

    def test_explicit_hangup_does_not_close_a_live_terminal(self):
        process = self.launch(
            "import os; signal.signal(signal.SIGHUP,lambda *_:os.write(1,b'HANDLED')); "
            "os.write(1,b'READY'); os.write(1,b'RESULT:'+os.read(0,100))"
        )
        process.until(b"READY")
        process.process.send_signal(signal.SIGHUP)
        process.until(b"HANDLED")
        process.send(b"still here\n")
        self.assertIn(b"RESULT:still here", process.finish(0))
        self.assertFalse(process.events()[-1].get("terminal_hangup"))

    def test_hangup_timeout_reaps_an_uncooperative_application(self):
        process = self.launch(
            "import os,time; signal.signal(signal.SIGHUP,signal.SIG_IGN); "
            "os.write(1,f'{os.getpid()} READY'.encode()); time.sleep(6)"
        )
        process.until(b"READY")
        application = int(process.output.split()[0])
        process.disconnect()
        self.assertEqual(process.process.wait(timeout=3), 1)
        failure = process.events()[-1]
        self.assertEqual(failure["event"], "session_failed")
        self.assertEqual(failure["error_kind"], "TimedOut")
        self.assertEqual(failure["operation"], "wait for application after terminal hangup")
        self.assert_process_exited(application)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin PTY session-leader exit regression")
    def test_crashed_monitor_and_terminal_loss_release_blocked_output(self):
        process = self.launch(
            # The child's fallback alarm must outlive setup + the 3s assertion;
            # otherwise the alarm could release an unfixed cleanup and fake green.
            "import os,tty; signal.alarm(30); tty.setraw(0); "
            "signal.signal(signal.SIGHUP,signal.SIG_IGN); "
            "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
            "os.write(1,f'APP:{os.getpid()} MON:{os.getppid()} READY'.encode()); "
            "os.read(0,1); os.write(1,b'X'*(8*1024*1024)); os._exit(23)"
        )
        process.until(b"READY")
        application = int(bytes(process.output).split(b"APP:", 1)[1].split()[0])
        monitor = int(bytes(process.output).split(b"MON:", 1)[1].split()[0])

        def release_old_failure():
            # On the unfixed build, release only this test's blocked application
            # before TerminalProcess.close tries to reap the stuck wrapper.
            if process.master is not None:
                process.disconnect()
            for pid in (application, monitor):
                try:
                    if os.getsid(pid) == monitor:
                        os.killpg(pid, signal.SIGKILL)
                except OSError:
                    pass

        self.addCleanup(release_old_failure)
        process.send(b"g")
        self.assertTrue(select.select([process.master], [], [], 2)[0])
        # Establish sustained unread output and a sleeping producer, rather than
        # killing the monitor before the application reaches its blocked write.
        deadline = time.monotonic() + 3
        stable_since = time.monotonic()
        previous = False
        while True:
            readable = bool(select.select([process.master], [], [], 0)[0])
            state = subprocess.run(
                ["ps", "-o", "state=", "-p", str(application)],
                capture_output=True, text=True, timeout=1,
            ).stdout.strip()
            if readable != previous:
                previous = readable
                stable_since = time.monotonic()
            if readable and "S" in state and time.monotonic() - stable_since >= .2:
                break
            self.assertLess(time.monotonic(), deadline, "fixture did not reach output backpressure")
            time.sleep(.01)
        # Keep the relay from draining the PTY or reaping the monitor between
        # SIGKILL and the observation of Darwin's exiting state.
        process.process.send_signal(signal.SIGSTOP)
        try:
            process.stopped(drain=False)
            os.kill(monitor, signal.SIGKILL)
            deadline = time.monotonic() + 2
            while True:
                state = subprocess.run(
                    ["ps", "-o", "state=", "-p", str(monitor)],
                    capture_output=True, text=True, timeout=1,
                ).stdout.strip()
                if "E" in state:
                    break
                self.assertLess(time.monotonic(), deadline, "fixture did not reach monitor exit stall")
                time.sleep(.01)
        finally:
            process.disconnect()
            process.process.send_signal(signal.SIGCONT)
        status = process.process.wait(timeout=3)
        self.assertNotEqual(status, 101, "teardown caused a Rust panic")
        self.assertNotEqual(status, 0, "transport loss was incorrectly reported as success")
        self.assert_process_exited(application)
        self.assert_process_exited(monitor)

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

    def test_suspend_character_preserves_pending_canonical_input(self):
        for key in (b"\x1a", b"\x1d", b"\x14"):
            with self.subTest(key=key):
                process = self.launch(
                    "import os,termios; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
                    "attrs=termios.tcgetattr(0); attrs[3]|=termios.NOFLSH; "
                    f"attrs[6][termios.VSUSP]={key!r}; "
                    "termios.tcsetattr(0,termios.TCSANOW,attrs); "
                    "os.write(1,b'READY'); os.write(1,b'LINE:'+os.read(0,100))"
                )
                process.until(b"READY")
                process.send(b"prefix" + key)
                process.stopped()
                self.assertEqual(termios.tcgetattr(process.master), process.before)
                os.kill(process.process.pid, signal.SIGCONT)
                process.send(b"-suffix\n")
                self.assertIn(b"LINE:prefix-suffix\r\n", process.finish(0))

    def test_post_exit_backpressure_does_not_replace_status(self):
        for count, code in [(98304, 0), (131072, 47), (163840, 125)]:
            with self.subTest(count=count, code=code):
                process = self.launch(
                    "import os,tty; tty.setraw(0); os.write(1,b'READY'); os.read(0,1); "
                    f"data=b'X'*{count}\n"
                    "while data: data=data[os.write(1,data):]\n"
                    f"os._exit({code})"
                )
                process.until(b"READY")
                process.send(b"g")
                # Withhold outer reads beyond the two-second drain budget.
                time.sleep(3)
                self.assertIn(b"[PaneSkin", process.finish(code))

    def test_suspended_disconnect_records_hangup_and_preserves_status(self):
        for code in (0, 23, 125):
            with self.subTest(code=code):
                process = self.launch(
                    "import os; signal.signal(signal.SIGTSTP,signal.SIG_DFL); "
                    f"signal.signal(signal.SIGHUP,lambda *_:os._exit({code})); "
                    "os.write(1,b'READY'); os.read(0,1)"
                )
                process.until(b"READY")
                process.send(b"\x1a")
                process.stopped()
                process.disconnect()
                os.kill(process.process.pid, signal.SIGCONT)
                self.assertEqual(process.process.wait(timeout=3), code)
                event = process.events()[-1]
                self.assertIs(event.get("terminal_hangup"), True, event)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin PTY backpressure")
    def test_monitor_loss_under_backpressure_has_bounded_teardown(self):
        for size in (2**21, 2**23):
            with self.subTest(size=size):
                process = self.launch(
                    "import os,tty; signal.alarm(20); tty.setraw(0); "
                    "signal.signal(signal.SIGHUP,signal.SIG_IGN); "
                    "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
                    "os.write(1,f'{os.getpid()} {os.getppid()} READY'.encode()); os.read(0,1); "
                    f"data=b'X'*{size}\n"
                    "while data: data=data[os.write(1,data):]\n"
                    "os._exit(23)"
                )
                process.until(b"READY")
                application, monitor = map(int, process.output.split()[:2])
                self.assertEqual(os.getsid(application), monitor)
                try:
                    process.send(b"g")
                    self.assertTrue(select.select([process.master], [], [], 2)[0])
                    # Leave the producer blocked behind an unread PTY.
                    time.sleep(0.3)
                    os.kill(monitor, signal.SIGKILL)
                    time.sleep(0.1)
                    process.disconnect()
                    try:
                        status = process.process.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        self.fail("proxy stuck after monitor death and outer PTY disconnect")
                    self.assertIn(status, (1, -signal.SIGHUP))
                finally:
                    # Release the producer if a broken relay retained its PTY.
                    try:
                        if os.getsid(application) == monitor:
                            os.kill(application, signal.SIGKILL)
                    except ProcessLookupError:
                        pass


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=BINARY)
    arguments, remaining = parser.parse_known_args()
    BINARY = arguments.binary.resolve()
    if not BINARY.is_file():
        parser.error(f"binary not found: {BINARY}; run cargo build first")
    unittest.main(argv=[sys.argv[0], *remaining], verbosity=2)
