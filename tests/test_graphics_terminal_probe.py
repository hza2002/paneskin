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

    def test_cleanup_failure_at_any_position_still_restores_and_reports(self):
        commands = [{"name": str(i), "cleanup": True} for i in range(3)]
        for index in range(len(commands)):
            for error in (ValueError, TypeError, KeyError):
                with (
                    self.subTest(index=index, error=error),
                    tempfile.TemporaryDirectory() as directory,
                ):
                    result = Path(directory) / "result.json"
                    terminal = Mock(owned=set(), transport="direct")

                    def execute(command):
                        if command == commands[index]:
                            raise error("broken cleanup")
                        return {"name": command["name"], "status": "passed"}

                    terminal.command.side_effect = execute
                    with (
                        patch.object(
                            sys,
                            "argv",
                            ["probe", "--fixture", "-", "--result", str(result)],
                        ),
                        patch.dict(os.environ, {"PANESKIN_OWNED_TERMINAL_PROBE": "1"}),
                        patch.object(probe.os, "isatty", return_value=True),
                        patch.object(probe, "Terminal", return_value=terminal),
                        patch.object(
                            probe,
                            "load_fixture",
                            return_value=("direct", [], commands, None),
                        ),
                        patch.object(probe.signal, "signal"),
                        patch.object(probe.signal, "alarm"),
                    ):
                        try:
                            status = probe.main()
                        finally:
                            terminal.restore.assert_called_once()
                    self.assertEqual(status, 1)
                    report = json.loads(result.read_bytes())
                    self.assertEqual(report["status"], "failed")
                    self.assertEqual(len(report["cleanup"]), len(commands))
                    self.assertEqual(report["cleanup"][index]["status"], "failed")

    def test_legacy_tmux_cursor_probes_never_emit_setup(self):
        for dimensions in [(12, 12), (80, 24), (160, 58)]:
            with self.subTest(dimensions=dimensions):
                terminal = self.terminal()
                terminal.transport = "tmux"
                terminal.write = Mock()
                terminal.barrier = Mock(return_value=((3, 7), []))
                terminal.command = Mock(return_value={"cursor": [3, 7]})
                with patch.object(
                    probe.os,
                    "get_terminal_size",
                    return_value=os.terminal_size(dimensions),
                ):
                    with self.assertRaises(ProbeError):
                        terminal.cursor_checks({})
                terminal.write.assert_not_called()

    def test_cursor_consumption_is_independent_of_following_replies(self):
        for row in (1, 12, 123):
            for column in (4, 56, 789):
                with self.subTest(row=row, column=column):
                    first = f"\x1b[{row};{column}R".encode()
                    next_reply = f"\x1b[{row + 1};{column + 1}R".encode()
                    terminal = self.terminal(first + next_reply)
                    self.assertEqual(terminal.barrier(), ((row, column), []))
                    self.assertEqual(terminal.buffer, next_reply)

    def test_every_restore_step_runs_despite_other_failures(self):
        # Reset, termios, stdin flags, stdout flags, in that order.
        for mask in range(1, 16):
            with self.subTest(mask=mask):
                calls = []

                def attempt(step):
                    calls.append(step)
                    if mask & (1 << step):
                        raise OSError(f"failed step {step}")

                terminal = self.terminal()
                terminal.original = []
                terminal.flags = {0: 10, 1: 20}
                terminal.write = lambda *args, **kwargs: attempt(0)
                with (
                    patch.object(probe.termios, "tcsetattr", lambda *_: attempt(1)),
                    patch.object(probe.fcntl, "fcntl", lambda fd, *_: attempt(2 + fd)),
                    self.assertRaises(OSError),
                ):
                    terminal.restore()
                self.assertEqual(calls, [0, 1, 2, 3])

    def test_cursor_controls_require_the_actual_reference_position(self):
        for position in [(1, 1), (3, 7), (9, 2), (24, 80)]:
            with self.subTest(position=position):
                terminal = self.terminal()
                terminal.barrier = Mock(return_value=(position, []))
                terminal.command = Mock(return_value={"cursor": list(position)})
                with patch.object(
                    probe.os,
                    "get_terminal_size",
                    return_value=os.terminal_size((80, 24)),
                ):
                    checks = terminal.cursor_checks({})
                self.assertEqual(checks[0]["passed"], position == (3, 7))
                self.assertEqual(checks[2]["passed"], position == (9, 2))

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
