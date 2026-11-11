"""Synthetic private-PTY checks; never run Claude or access a user's terminal."""

import base64
import errno
import importlib.util
import io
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
import time
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location(
    "capture", Path(__file__).with_name("cli_observation_capture.py")
)
capture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(capture)


def normalized_attributes(fd):
    attrs = termios.tcgetattr(fd)
    # Darwin sets this kernel pending-input flag when canonical mode resumes,
    # even for a bare tty.setraw -> tcsetattr(original) round trip.
    attrs[3] &= ~getattr(termios, "PENDIN", 0)
    return attrs


class CaptureTests(unittest.TestCase):
    def exercise(self, script, *, reply=None, seconds=2, output_limit=65536):
        with tempfile.TemporaryDirectory(prefix="ps-capture-test-") as directory:
            root = Path(directory)
            workspace = root / "workspace"
            workspace.mkdir()
            master, slave = pty.openpty()
            before = normalized_attributes(slave)
            termios.tcsetwinsize(slave, (30, 100))
            child_code = (
                "import sys,json,os; "
                f"sys.path.insert(0,{str(Path(__file__).parent)!r}); "
                "import cli_observation_capture as c; "
                f"events,meta=c.capture([{sys.executable!r},'-c',{script!r}],{str(workspace)!r},0,seconds={seconds!r},output_limit={output_limit!r}); "
                f"c.write_private(c.Path({str(root / 'events.json')!r}),events); "
                f"c.write_private(c.Path({str(root / 'metadata.json')!r}),meta)"
            )
            process = subprocess.Popen(
                [sys.executable, "-c", child_code],
                stdin=slave,
                stdout=slave,
                stderr=slave,
            )
            output = bytearray()
            replied = False
            resized = False
            try:
                deadline = time.monotonic() + 6
                while process.poll() is None:
                    self.assertLess(
                        time.monotonic(),
                        deadline,
                        "capture failed to stop within parent deadline",
                    )
                    if select.select([master], [], [], 0.01)[0]:
                        try:
                            output.extend(os.read(master, 65536))
                        except OSError as error:
                            if error.errno != errno.EIO:
                                raise
                    if reply is not None and b"\x1b[6n" in output and not replied:
                        os.write(master, reply)
                        replied = True
                        termios.tcsetwinsize(slave, (24, 70))
                        resized = True
                while select.select([master], [], [], 0)[0]:
                    chunk = os.read(master, 65536)
                    if not chunk:
                        break
                    output.extend(chunk)
                self.assertEqual(process.returncode, 0, bytes(output[-500:]))
                self.assertEqual(normalized_attributes(slave), before)
                events = json.loads((root / "events.json").read_text())
                metadata = json.loads((root / "metadata.json").read_text())
                self.assertEqual((root / "events.json").stat().st_mode & 0o777, 0o600)
                return events, metadata, bytes(output), replied, resized
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=2)
                os.close(master)
                os.close(slave)

    def test_application_commands_have_no_model_prompt(self):
        workspace = Path("/private/empty-workspace")
        self.assertEqual(
            capture.application_command("claude", "/installed/claude", workspace),
            ["/installed/claude", "--safe-mode", "--strict-mcp-config", "--tools", ""],
        )
        self.assertEqual(
            capture.application_command("codex", "/installed/codex", workspace),
            [
                "/installed/codex",
                "--no-daemon",
                "--sandbox",
                "read-only",
                "--ask-for-approval",
                "never",
                "--disable",
                "hooks",
                "--disable",
                "plugins",
                "--disable",
                "apps",
                "--disable",
                "shell_snapshot",
                "-c",
                "mcp_servers={}",
                "--cd",
                str(workspace),
            ],
        )

    def test_application_options_are_mutually_exclusive_before_capture(self):
        with (
            mock.patch.object(
                sys,
                "argv",
                [
                    "capture",
                    "--claude",
                    "/installed/claude",
                    "--codex",
                    "/installed/codex",
                ],
            ),
            mock.patch.object(sys, "stderr", new_callable=io.StringIO),
            mock.patch.object(capture, "capture") as relay,
            self.assertRaises(SystemExit) as stopped,
        ):
            capture.main()
        self.assertEqual(stopped.exception.code, 2)
        relay.assert_not_called()

    def test_terminal_reply_forwarded_without_input_recording_and_resize_recorded(self):
        script = (
            "import os,tty,time; tty.setraw(0); os.write(1,b'\\x1b[6n'); "
            "data=b''\n"
            "while not data.endswith(b'R'): data+=os.read(0,32)\n"
            "assert data==b'\\x1b[12;34R'; time.sleep(.08); os.write(1,b'FORWARDED'); "
        )
        events, metadata, displayed, replied, resized = self.exercise(
            script, reply=b"\x1b[12;34R"
        )
        output = b"".join(
            base64.b64decode(event["base64"])
            for event in events
            if event["kind"] == "output"
        )
        self.assertTrue(replied and resized)
        self.assertEqual(output, b"\x1b[6nFORWARDED")
        self.assertEqual(displayed, output)
        self.assertEqual({event["kind"] for event in events}, {"output", "resize"})
        self.assertIn(
            (24, 70),
            [
                (event["rows"], event["columns"])
                for event in events
                if event["kind"] == "resize"
            ],
        )
        self.assertFalse(metadata["input_recorded"])
        self.assertFalse(metadata["synthetic_terminal_replies"])
        self.assertEqual(metadata["stop_reason"], "PTY EOF")
        self.assertEqual(metadata["returncode"], 0)
        self.assertEqual(metadata["cleanup_warnings"], [])

    def test_output_limit_closes_blocked_writer_and_restores_terminal(self):
        script = "import os,signal,tty; tty.setraw(0); signal.signal(signal.SIGHUP,signal.SIG_IGN); os.write(1,b'X'*(8*1024*1024))"
        events, metadata, _, _, _ = self.exercise(script, output_limit=1024)
        output = b"".join(
            base64.b64decode(event["base64"])
            for event in events
            if event["kind"] == "output"
        )
        self.assertEqual(len(output), 1024)
        self.assertEqual(metadata["stop_reason"], "output limit")
        self.assertIsNotNone(metadata["returncode"])
        self.assertEqual(metadata["cleanup_warnings"], [])

    def test_deadline_closes_silent_child_and_restores_terminal(self):
        _, metadata, _, _, _ = self.exercise("import time; time.sleep(20)", seconds=0.1)
        self.assertEqual(metadata["stop_reason"], "time limit")
        self.assertLess(metadata["elapsed_seconds"], 2)
        self.assertIsNotNone(metadata["returncode"])

    def test_owned_terminal_guards(self):
        with self.assertRaises(ValueError):
            capture.verify_terminal(False, {})
        with self.assertRaises(ValueError):
            capture.verify_terminal(True, {"TMUX": "synthetic"})
        with (
            mock.patch.object(os, "isatty", return_value=False),
            self.assertRaises(ValueError),
        ):
            capture.verify_terminal(True, {})

    def test_capture_failure_still_restores_terminal(self):
        master, slave = pty.openpty()
        before = normalized_attributes(slave)
        termios.tcsetwinsize(slave, (24, 80))
        try:
            _, metadata = capture.capture(
                ["/definitely/not/a/program"], "/tmp", slave, seconds=0.1
            )
            self.assertEqual(metadata["error_kind"], "FileNotFoundError")
            self.assertEqual(normalized_attributes(slave), before)
        finally:
            os.close(master)
            os.close(slave)

    def test_signal_dispatch_failure_still_restores_terminal_and_handlers(self):
        master, slave = pty.openpty()
        before = normalized_attributes(slave)
        termios.tcsetwinsize(slave, (24, 80))
        fake = mock.Mock(pid=999999, returncode=0)
        fake.wait.side_effect = [
            subprocess.TimeoutExpired("fake", 0.25),
            subprocess.TimeoutExpired("fake", 0.25),
            0,
        ]
        previous = signal.getsignal(signal.SIGTERM)
        try:
            with (
                mock.patch.object(subprocess, "Popen", return_value=fake),
                mock.patch.object(os, "killpg", side_effect=PermissionError),
            ):
                _, metadata = capture.capture(["fake"], "/tmp", slave, seconds=0.02)
            self.assertEqual(normalized_attributes(slave), before)
            self.assertEqual(signal.getsignal(signal.SIGTERM), previous)
            self.assertIn(
                "owned child TERM dispatch failed", metadata["cleanup_warnings"]
            )
            self.assertIn(
                "owned child KILL dispatch failed", metadata["cleanup_warnings"]
            )
        finally:
            os.close(master)
            os.close(slave)

    def test_termios_restore_failure_still_returns_metadata_and_restores_handlers(self):
        master, slave = pty.openpty()
        original = termios.tcgetattr(slave)
        termios.tcsetwinsize(slave, (24, 80))
        tcsetattr = termios.tcsetattr
        outer_calls = []

        def fail_restore(fd, when, attrs):
            if fd == slave:
                outer_calls.append(fd)
                if len(outer_calls) == 1:
                    raise termios.error(5, "synthetic restore failure")
            return tcsetattr(fd, when, attrs)

        previous = signal.getsignal(signal.SIGTERM)
        fake = mock.Mock(pid=999999, returncode=0)
        try:
            with (
                mock.patch.object(subprocess, "Popen", return_value=fake),
                mock.patch.object(termios, "tcsetattr", side_effect=fail_restore),
            ):
                events, metadata = capture.capture(
                    ["fake"], "/tmp", slave, seconds=0.02
                )
            self.assertIn(
                "terminal attributes could not be restored",
                metadata["cleanup_warnings"],
            )
            self.assertEqual(signal.getsignal(signal.SIGTERM), previous)
            with tempfile.TemporaryDirectory(
                prefix="ps-capture-failed-restore-"
            ) as directory:
                path = Path(directory) / "metadata.json"
                capture.write_private(path, metadata)
                self.assertEqual(
                    json.loads(path.read_text())["cleanup_warnings"],
                    metadata["cleanup_warnings"],
                )
            self.assertTrue(events)
        finally:
            tcsetattr(slave, termios.TCSANOW, original)
            os.close(master)
            os.close(slave)

    def test_private_json_never_overwrites_or_exceeds_limit(self):
        with tempfile.TemporaryDirectory(prefix="ps-private-json-") as directory:
            path = Path(directory) / "result.json"
            capture.write_private(path, {"ok": True})
            with self.assertRaises(FileExistsError):
                capture.write_private(path, {"ok": False})
            with self.assertRaises(ValueError):
                capture.write_private(
                    Path(directory) / "oversize.json", "X" * (1024 * 1024)
                )
            self.assertFalse((Path(directory) / "oversize.json").exists())


if __name__ == "__main__":
    unittest.main()
