"""Safety/format checks for the developer probe; these never open a real terminal."""

import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import graphics_terminal_probe as probe
from graphics_terminal_probe import (
    ESC,
    ST,
    ProbeError,
    Terminal,
    load_fixture,
    unwrap,
    validate_command,
    wrap,
)


class ProbeManifestTests(unittest.TestCase):
    def test_legacy_tmux_cursor_checks_reject_before_terminal_output(self):
        terminal = object.__new__(Terminal)
        terminal.transport = "tmux"
        terminal.write = Mock()
        with self.assertRaisesRegex(ProbeError, "prepare --integration"):
            terminal.cursor_checks({})
        terminal.write.assert_not_called()

    def test_constant_cursor_cannot_pass_direct_position_or_wrap_checks(self):
        terminal = object.__new__(Terminal)
        terminal.transport = "direct"
        terminal.write = Mock()
        terminal.barrier = Mock(return_value=((1, 1), []))
        terminal.command = Mock(return_value={"cursor": [1, 1]})
        with patch.object(
            probe.os, "get_terminal_size", return_value=os.terminal_size((80, 24))
        ):
            checks = terminal.cursor_checks({})
        self.assertFalse(checks[0]["passed"])
        self.assertFalse(checks[2]["passed"])
        terminal.barrier.side_effect = [
            ((3, 7), []),
            ((2, 5), []),
            ((9, 2), []),
            ((3, 4), []),
        ]
        terminal.command.side_effect = [
            {"cursor": p} for p in ([3, 7], [4, 9], [9, 2], [3, 4])
        ]
        with patch.object(
            probe.os, "get_terminal_size", return_value=os.terminal_size((80, 24))
        ):
            checks = terminal.cursor_checks({})
        self.assertTrue(all(check["passed"] for check in checks))

    def command(self, data):
        return {
            "name": "static_place",
            "bytes_base64": base64.b64encode(data).decode(),
            "image_id": 12,
            "expect_reply": False,
        }

    def test_tmux_envelope_round_trip_and_escaping(self):
        raw = ESC + b"_Ga=p,i=12,p=1,C=1" + ST
        wrapped = wrap(raw, "tmux")
        self.assertEqual(unwrap(wrapped, "tmux"), raw)
        self.assertEqual(
            validate_command(self.command(wrapped), "tmux", {12})["data"], wrapped
        )
        with self.assertRaises(ProbeError):
            unwrap(ESC + b"Ptmux;" + raw + ST, "tmux")

    def test_owned_delete_allowed_but_global_and_foreign_delete_rejected(self):
        owned = self.command(ESC + b"_Ga=d,d=I,i=12" + ST)
        validate_command(owned, "direct", {12})
        for packet in [b"a=d", b"a=d,d=A,i=12", b"a=d,d=I,i=99"]:
            with self.subTest(packet=packet), self.assertRaises(ProbeError):
                validate_command(
                    self.command(ESC + b"_G" + packet + ST), "direct", {12}
                )

    def test_non_graphics_escape_and_incomplete_packet_rejected(self):
        for raw in [
            ESC + b"[2J",
            ESC + b"_Ga=p,i=12",
            ESC + b"_Ga=p,i=12" + ST + ESC + b"]52;clipboard" + ST,
        ]:
            with self.subTest(raw=raw), self.assertRaises(ProbeError):
                validate_command(self.command(raw), "direct", {12})

    def test_manifest_marks_cleanup_and_requires_named_cursor_placement(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.json"
            place = self.command(ESC + b"_Ga=p,i=12,p=1,C=1" + ST)
            cleanup = self.command(ESC + b"_Ga=d,d=I,i=12" + ST)
            cleanup["name"] = "cleanup"
            fixture = {
                "transport": "direct",
                "image_ids": [12],
                "commands": [place],
                "cleanup_commands": [cleanup],
                "cursor_placement": "static_place",
            }
            path.write_text(json.dumps(fixture))
            _, _, commands, _ = load_fixture(path)
            self.assertTrue(commands[-1]["cleanup"])
            fixture["cursor_placement"] = "missing"
            path.write_text(json.dumps(fixture))
            with self.assertRaises(ProbeError):
                load_fixture(path)

    def test_unarmed_execution_does_not_touch_terminal_or_result(self):
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            env = os.environ.copy()
            env.pop("PANESKIN_OWNED_TERMINAL_PROBE", None)
            process = subprocess.run(
                [
                    sys.executable,
                    str(Path(__file__).with_name("graphics_terminal_probe.py")),
                    "--fixture",
                    "/nonexistent",
                    "--result",
                    str(result),
                ],
                env=env,
                capture_output=True,
            )
            self.assertEqual(process.returncode, 2)
            self.assertEqual(process.stdout, b"")
            self.assertFalse(result.exists())
            self.assertIn(b"PANESKIN_OWNED_TERMINAL_PROBE=1", process.stderr)


class ProbeRuntimeTests(unittest.TestCase):
    def terminal(self, data=b""):
        terminal = Terminal.__new__(Terminal)
        terminal.transport = "direct"
        terminal.owned = {12}
        terminal.buffer = bytearray(data)
        terminal.write = lambda *_args, **_kwargs: None
        return terminal

    def test_cursor_groups_are_copied_before_consuming_mutable_buffer(self):
        terminal = self.terminal(b"\x1b[12;34R\x1b[99;88R")
        self.assertEqual(terminal.barrier(), ((12, 34), []))
        self.assertEqual(terminal.buffer, b"\x1b[99;88R")
        self.assertEqual(terminal.barrier(), ((99, 88), []))
        self.assertEqual(terminal.buffer, b"")

    def test_fragmented_ack_and_cursor_reply_preserve_coordinates(self):
        response = b"\x1b_Gi=12;OK\x1b\\\x1b[3;7R"
        for split in range(1, len(response)):
            with self.subTest(split=split):
                terminal = self.terminal()
                with (
                    patch.object(probe.select, "select", return_value=([0], [], [])),
                    patch.object(
                        probe.os,
                        "read",
                        side_effect=[response[:split], response[split:]],
                    ),
                ):
                    cursor, replies = terminal.barrier()
                self.assertEqual(cursor, (3, 7))
                self.assertEqual(
                    replies, [{"image_id": 12, "message": "OK", "ok": True}]
                )

    def test_cleanup_exception_still_restores_and_saves_failed_result(self):
        class BrokenCleanup:
            transport = "direct"
            owned = {12}
            restored = False

            def __init__(self, *_args):
                pass

            def enter(self):
                pass

            def command(self, command):
                if command.get("cleanup"):
                    raise ValueError("injected cleanup parser failure")
                return {"name": command["name"], "status": "passed"}

            def write(self, *_args, **_kwargs):
                pass

            def restore(self):
                BrokenCleanup.restored = True

        commands = [{"name": "place"}, {"name": "delete", "cleanup": True}]
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            argv = ["probe", "--fixture", "unused", "--result", str(result)]
            with (
                patch.object(sys, "argv", argv),
                patch.dict(os.environ, {"PANESKIN_OWNED_TERMINAL_PROBE": "1"}),
                patch.object(probe.os, "isatty", return_value=True),
                patch.object(probe, "Terminal", BrokenCleanup),
                patch.object(
                    probe, "load_fixture", return_value=("direct", [12], commands, None)
                ),
                patch.object(probe.signal, "signal"),
                patch.object(probe.signal, "alarm"),
            ):
                self.assertEqual(probe.main(), 1)
            self.assertTrue(BrokenCleanup.restored)
            report = json.loads(result.read_bytes())
            self.assertEqual(report["status"], "failed")
            self.assertEqual(report["commands"][0]["status"], "passed")
            self.assertIn(
                "injected cleanup parser failure", report["cleanup"][0]["error"]
            )

    def test_restore_attempts_each_local_setting_after_failure(self):
        terminal = self.terminal()
        terminal.original = ["saved termios"]
        terminal.flags = {0: 10, 1: 20}
        with (
            patch.object(
                probe.termios, "tcsetattr", side_effect=OSError("termios failed")
            ),
            patch.object(probe.fcntl, "fcntl") as flags,
        ):
            with self.assertRaises(OSError):
                terminal.restore()
        self.assertEqual(
            flags.call_args_list,
            [
                unittest.mock.call(0, probe.fcntl.F_SETFL, 10),
                unittest.mock.call(1, probe.fcntl.F_SETFL, 20),
            ],
        )

    def test_cleanup_interruption_still_restores_and_saves_failed_result(self):
        class Interrupted:
            transport = "direct"
            owned = {12}
            restored = False

            def __init__(self, *_args):
                pass

            def enter(self):
                pass

            def command(self, command):
                if command.get("cleanup"):
                    raise KeyboardInterrupt("injected cleanup interruption")
                return {"name": command["name"], "status": "passed"}

            def write(self, *_args, **_kwargs):
                pass

            def restore(self):
                Interrupted.restored = True

        commands = [{"name": "place"}, {"name": "delete", "cleanup": True}]
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            with (
                patch.object(
                    sys,
                    "argv",
                    ["probe", "--fixture", "unused", "--result", str(result)],
                ),
                patch.dict(os.environ, {"PANESKIN_OWNED_TERMINAL_PROBE": "1"}),
                patch.object(probe.os, "isatty", return_value=True),
                patch.object(probe, "Terminal", Interrupted),
                patch.object(
                    probe, "load_fixture", return_value=("direct", [12], commands, None)
                ),
                patch.object(probe.signal, "signal"),
                patch.object(probe.signal, "alarm"),
            ):
                with self.assertRaises(KeyboardInterrupt):
                    probe.main()
            self.assertTrue(Interrupted.restored)
            report = json.loads(result.read_bytes())
            self.assertEqual(report["status"], "failed")
            self.assertIn("cleanup interrupted", report["errors"])

    def test_restore_does_not_skip_stdout_flags_when_stdin_flags_fail(self):
        terminal = self.terminal()
        terminal.original = ["saved termios"]
        terminal.flags = {0: 10, 1: 20}
        with (
            patch.object(probe.termios, "tcsetattr") as mode,
            patch.object(
                probe.fcntl, "fcntl", side_effect=[OSError("stdin flags failed"), None]
            ) as flags,
        ):
            with self.assertRaisesRegex(OSError, "stdin flags failed"):
                terminal.restore()
        mode.assert_called_once_with(0, probe.termios.TCSANOW, terminal.original)
        self.assertEqual(
            flags.call_args_list[-1], unittest.mock.call(1, probe.fcntl.F_SETFL, 20)
        )


if __name__ == "__main__":
    unittest.main()
