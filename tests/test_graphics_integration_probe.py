"""Exercise the owned wire probe without requiring a graphical terminal."""

import base64
from collections import deque
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import subprocess
import sys
from tempfile import TemporaryDirectory
import termios
import time
import unittest
from unittest.mock import Mock, patch

import graphics_integration_probe as probe
from graphics_terminal_probe import unwrap


def wire(transport="direct"):
    terminal = object.__new__(probe.WireTerminal)
    terminal.transport = transport
    terminal.report = {
        "exchanges": [],
        "cleanup": [],
        "errors": [],
        "cases": {},
        "allocated_ids": [],
        "allocation_pending": None,
    }
    terminal.owned = set()
    terminal.used_nonces = set()
    terminal.buffer = bytearray()
    terminal.write = Mock()
    terminal.restore = Mock()
    return terminal


class GraphicsIntegrationProbeTests(unittest.TestCase):
    def test_frame_replies_bind_the_exact_slot_in_either_field_order(self):
        for image in (1, 255, 0xFFFF_FFFF):
            for frame in (1, 2):
                for header in (f"i={image},r={frame}", f"r={frame},i={image}"):
                    with self.subTest(header=header):
                        try:
                            replies = probe.parse_replies(probe.packet(header, b"OK"))
                        except probe.ProbeError as error:
                            self.fail(f"valid frame acknowledgement rejected: {error}")
                        self.assertEqual(replies[0]["ids"], {"i": image, "r": frame})
                        record = {
                            "replies": replies,
                            "query_id": 42,
                            "tagged_query_ok": True,
                        }
                        probe.require_action(record, image, positive=True, frame=frame)
                        with self.assertRaises(probe.ProbeError):
                            probe.require_action(
                                record, image, positive=True, frame=3 - frame
                            )

    def test_tmux_cursor_samples_wrap_the_complete_direct_exchange(self):
        for row, column in [(1, 1), (3, 7), (24, 80)]:
            for save in (False, True):
                requests = []
                for transport in ("direct", "tmux"):
                    terminal = wire(transport)
                    terminal.nonce = lambda: 1234
                    prefix = f"\x1b[{row};{column}H".encode()
                    with patch.object(
                        probe, "read_terminal", return_value=b"\x1b[3;7R"
                    ):
                        terminal.graphics(
                            "sample",
                            "a=p,i=17,p=77,C=1",
                            prefix=prefix + (b"\x1b7" if save else b""),
                            suffix=b"\x1b8" if save else b"",
                        )
                    requests.append(terminal.write.call_args.args[0])
                self.assertTrue(requests[0].endswith(probe.DSR))
                self.assertEqual(requests[1], probe.wrap(requests[0], "tmux"))

    def test_recorded_ghostty_frame_reply_preserves_and_correlates_frame_number(self):
        # Ghostty 1.4.0-HEAD+422e5221a, owned direct probe on 2026-11-25.
        raw = b"\x1b_Gi=1,r=2;OK\x1b\\\x1b_Gi=2973507699;OK\x1b\\\x1b[2;1R"
        replies = probe.parse_replies(raw)
        self.assertEqual(replies[0]["ids"], {"i": 1, "r": 2})
        record = {
            "query_id": 2973507699,
            "tagged_query_ok": True,
            "replies": replies,
        }
        probe.require_action(record, 1, positive=True, frame=2)
        self.assertTrue(record["action_positive_ack"])
        for frame in (None, 1, 3):
            with self.subTest(frame=frame), self.assertRaises(probe.ProbeError):
                probe.require_action(record, 1, positive=True, frame=frame)
        replies[0]["ids"].pop("r")
        with self.assertRaises(probe.ProbeError):
            probe.require_action(record, 1, positive=True, frame=2)

    def test_preserves_id_fields_and_rejects_ambiguous_or_malformed_replies(self):
        packet = probe.packet
        self.assertEqual(
            probe.parse_replies(packet("i=123,I=456,p=789", b"OK")),
            [{"ids": {"i": 123, "I": 456, "p": 789}, "message": "OK", "ok": True}],
        )
        for header in (
            "i=1,i=2",
            "i=1,p=2,p=3",
            "i=1,r=2,r=3",
            "i=1,r=0",
            "i=1,r=4294967296",
            "i=0",
            "i=4294967296",
            "I=+1",
            "p=",
            "n=1",
            "i=1,",
        ):
            with self.subTest(header=header), self.assertRaises(probe.ProbeError):
                probe.parse_replies(packet(header, b"OK"))
        with self.assertRaises(probe.ProbeError):
            probe.parse_replies(packet("i=1", b"OK")[:-1])

    def test_fragmented_reply_collects_raw_prefix_and_preserves_suffix(self):
        ack = probe.packet("i=80,I=90", b"OK")
        cursor = probe.ESC + b"[3;7R"
        buffer = bytearray()
        pieces = deque([ack[:2], ack[2:] + cursor[:4], cursor[4:] + b"later"])
        pos, raw = probe.collect_cursor(
            buffer, lambda _: pieces.popleft(), float("inf")
        )
        self.assertEqual(pos, (3, 7))
        self.assertEqual(raw, ack + cursor)
        self.assertEqual(buffer, b"later")

        with self.assertRaisesRegex(probe.ProbeError, "exceeds bounds"):
            probe.collect_cursor(
                buffer, lambda _: b"x" * probe.MAX_RESPONSE, float("inf")
            )
        self.assertEqual(len(buffer), probe.MAX_RESPONSE)

    def test_exchange_records_fragments_exactly_and_reports_distinct_query_ack(self):
        terminal = wire("tmux")
        tagged = 0x90000000
        terminal.nonce = lambda: tagged
        placement = probe.packet("i=17,p=77", b"OK")
        query = probe.packet(f"i={tagged}", b"OK")
        cursor = probe.ESC + b"[1;2R"
        pieces = deque([placement, query + cursor[:3], cursor[3:]])
        with patch.object(
            probe, "read_terminal", side_effect=lambda _: pieces.popleft()
        ):
            record = terminal.graphics("place", "a=p,i=17,p=77,C=1")
        probe.require_action(record, 17, positive=True, placement=77)
        self.assertTrue(record["tagged_query_ok"] and record["action_positive_ack"])
        self.assertEqual(
            base64.b64decode(record["response_base64"]), placement + query + cursor
        )
        self.assertEqual(
            unwrap(base64.b64decode(record["request_base64"]), "tmux"),
            probe.packet("a=p,i=17,p=77,C=1")
            + probe.packet(f"a=q,i={tagged},t=d,f=24,s=1,v=1", b"AAAA")
            + probe.DSR,
        )

    def test_setup_action_suffix_and_queries_share_one_transport_envelope(self):
        for transport in ("direct", "tmux"):
            with self.subTest(transport=transport):
                terminal = wire(transport)
                terminal.nonce = lambda: 1234
                prefix = probe.RESET + probe.ESC + b"[2;5H" + probe.ESC + b"7"
                suffix = probe.ESC + b"8"
                with patch.object(probe, "read_terminal", return_value=b"\x1b[2;5R"):
                    record = terminal.graphics(
                        "cursor", "a=p,i=17,p=77,C=1", prefix=prefix, suffix=suffix
                    )
                raw = unwrap(base64.b64decode(record["request_base64"]), transport)
                self.assertEqual(
                    raw,
                    prefix
                    + probe.packet("a=p,i=17,p=77,C=1")
                    + suffix
                    + probe.packet("a=q,i=1234,t=d,f=24,s=1,v=1", b"AAAA")
                    + probe.DSR,
                )

    def test_cursor_samples_establish_their_own_state_before_placement(self):
        for transport in ("direct", "tmux"):
            with self.subTest(transport=transport):
                terminal = wire(transport)
                terminal.report["cursor_checks"] = []
                terminal.exchange = Mock(
                    side_effect=lambda name, _: {
                        "cursor": {
                            "current_cursor_before": [3, 7],
                            "application_saved_cursor_control": [2, 5],
                            "pending_wrap_control": [9, 2],
                            "origin_and_margins": [3, 4],
                        }[name]
                    }
                )
                terminal.graphics = Mock(
                    side_effect=[
                        {"cursor": p} for p in ([3, 7], [2, 5], [9, 2], [3, 4])
                    ]
                )
                with (
                    patch.object(probe, "require_action"),
                    patch.object(
                        probe.os,
                        "get_terminal_size",
                        return_value=probe.os.terminal_size((80, 24)),
                    ),
                ):
                    terminal.cursor_observations(17, 77, "a=p,i=17,p=77,C=1")
                samples = terminal.graphics.call_args_list
                expected = [
                    (probe.RESET + b"\x1b[3;7H", b""),
                    (probe.RESET + b"\x1b[2;5H\x1b7\x1b[4;9H", b"\x1b8"),
                    (probe.RESET + b"\x1b[8;80HA", b"B"),
                    (probe.RESET + b"\x1b[2;22r\x1b[?6h\x1b[3;4H", b""),
                ]
                self.assertEqual(len(samples), len(expected))
                for call, (prefix, suffix) in zip(samples, expected, strict=True):
                    self.assertEqual(call.kwargs["prefix"], prefix)
                    self.assertEqual(call.kwargs["suffix"], suffix)
                controls = terminal.exchange.call_args_list
                self.assertEqual(len(controls), len(expected))
                self.assertEqual(controls[0].args[1], expected[0][0])
                self.assertEqual(controls[1].args[1], expected[1][0] + expected[1][1])
                self.assertEqual(controls[2].args[1], expected[2][0] + b"B")
                self.assertEqual(controls[3].args[1], expected[3][0])
                self.assertTrue(
                    all(c["passed"] for c in terminal.report["cursor_checks"])
                )

    def test_allocation_requires_unique_matching_owned_id_and_cleanup_still_restores(
        self,
    ):
        terminal = wire()
        terminal.graphics = Mock(
            return_value={
                "query_id": 987,
                "tagged_query_ok": True,
                "replies": [
                    {"ids": {"i": 987}, "ok": True},
                    {"ids": {"I": 73, "i": 21}, "ok": True},
                ],
            }
        )
        self.assertEqual(terminal.allocate(73, b"png"), 21)
        with self.assertRaisesRegex(probe.ProbeError, "not distinct"):
            terminal.allocate(73, b"png")
        self.assertEqual(terminal.report["allocation_pending"], 73)
        terminal.write.side_effect = [OSError("delete failed"), OSError("reset failed")]
        with self.assertRaisesRegex(OSError, "reset failed"):
            terminal.cleanup()
        terminal.restore.assert_called_once_with()
        self.assertEqual(
            terminal.write.call_args_list[0].args[0], probe.packet("a=d,d=I,i=21,q=2")
        )
        self.assertEqual(
            [entry["image_id"] for entry in terminal.report["cleanup"]], [21]
        )
        self.assertTrue(terminal.report["errors"])

    def test_rejects_non_terminal_and_never_replaces_existing_result(self):
        script = Path(probe.__file__)
        with TemporaryDirectory() as directory:
            root = Path(directory)
            result = root / "result.json"
            argv = [str(script), "--transport", "direct", "--result", str(result)]
            call = subprocess.run(
                [sys.executable, *argv], capture_output=True, check=False, timeout=5
            )
            self.assertEqual(call.returncode, 2)
            self.assertFalse(result.exists())
            existing = root / "existing.json"
            existing.write_text(json.dumps({"keep": True}))
            result.symlink_to(existing)
            with (
                patch.dict(os.environ, {"PANESKIN_OWNED_TERMINAL_PROBE": "1"}),
                patch.object(probe.os, "isatty", return_value=True),
                patch.object(sys, "argv", argv),
                patch.object(
                    probe, "WireTerminal", side_effect=AssertionError("opened tty")
                ),
                self.assertRaises(SystemExit) as caught,
            ):
                probe.main()
            self.assertEqual(caught.exception.code, 2)
            self.assertEqual(json.loads(existing.read_text()), {"keep": True})

    def test_state_missing_does_not_claim_success_and_assignment_runs_independently(
        self,
    ):
        cursor = probe.ESC + b"[1;1R"
        self.assertEqual(set(probe.state_replies(cursor).values()), {"inconclusive"})
        raw = (
            probe.ESC
            + b"[?6;0$y"
            + probe.ESC
            + b"[?7;2$y"
            + probe.ESC
            + b"P1$r2;9r"
            + probe.ST
            + probe.ESC
            + b"P1$r31;1m"
            + probe.ST
        )
        self.assertEqual(
            probe.state_replies(raw),
            {
                "origin": "unsupported",
                "autowrap": "observed",
                "margins": "observed",
                "sgr": "observed",
            },
        )
        terminal = wire()
        terminal.tagged_probe = Mock(side_effect=probe.ProbeError("no query ACK"))
        terminal.assigned_observations = Mock(
            side_effect=probe.ProbeError("no assigned ID")
        )
        terminal.alternate_observations = Mock(return_value="inconclusive")
        terminal.probe()
        terminal.alternate_observations.assert_called_once()
        terminal.assigned_observations.assert_called_once()
        self.assertEqual(
            terminal.report["cases"],
            {
                "tagged_query": "failed",
                "assigned_graphics": "failed",
                "alternate_state": "inconclusive",
            },
        )

    def test_constant_cursor_is_not_preservation_evidence(self):
        with self.assertRaisesRegex(probe.ProbeError, "zero"):
            probe.collect_cursor(bytearray(probe.ESC + b"[0;0R"), Mock(), float("inf"))
        terminal = wire()
        terminal.report["cursor_checks"] = []
        terminal.exchange = Mock(return_value={"cursor": [1, 1]})
        terminal.graphics = terminal.exchange
        with (
            patch.object(probe, "require_action"),
            patch.object(
                probe.os,
                "get_terminal_size",
                return_value=probe.os.terminal_size((80, 24)),
            ),
        ):
            terminal.cursor_observations(21, 77, "a=p,i=21,p=77,C=1")
        checks = {row["name"]: row for row in terminal.report["cursor_checks"]}
        self.assertFalse(checks["current_cursor"]["passed"])
        self.assertFalse(checks["pending_wrap"]["passed"])

    def test_termination_saves_report_after_restoring(self):
        for signum in (probe.signal.SIGTERM, probe.signal.SIGHUP):
            with self.subTest(signum=signum), TemporaryDirectory() as directory:
                result = Path(directory) / "signal.json"
                terminal = wire()
                terminal.enter = Mock()
                terminal.probe = lambda: probe.signal.raise_signal(signum)
                with (
                    patch.dict(os.environ, {"PANESKIN_OWNED_TERMINAL_PROBE": "1"}),
                    patch.object(probe.os, "isatty", return_value=True),
                    patch.object(
                        sys,
                        "argv",
                        ["probe", "--transport", "direct", "--result", str(result)],
                    ),
                    patch.object(probe, "WireTerminal", return_value=terminal),
                ):
                    self.assertEqual(probe.main(), 1)
                terminal.restore.assert_called_once()
                self.assertIn(probe.signal.Signals(signum).name, result.read_text())
                self.assertTrue(json.loads(result.read_text())["restoration_ok"])


class WireIntegrationPtyTests(unittest.TestCase):
    def exercise(self, lose_second_ack):
        # Ordered cursor replies for this particular fixture. The fake peer
        # tests I/O and ownership bookkeeping, not terminal rendering.
        cursors = [(1, 1)] * 9 + [
            (3, 7),
            (3, 7),
            (2, 5),
            (2, 5),
            (9, 2),
            (9, 2),
            (3, 4),
            (3, 4),
            (3, 4),
            (3, 4),
        ]
        token = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\|\x1b\[6n")
        with TemporaryDirectory() as directory:
            result = Path(directory) / "wire.json"
            master, slave = pty.openpty()
            child = None
            try:
                termios.tcsetwinsize(slave, (24, 80))
                original = termios.tcgetattr(slave)
                nonblocking = fcntl.fcntl(slave, fcntl.F_GETFL) & os.O_NONBLOCK
                child = subprocess.Popen(
                    [
                        sys.executable,
                        probe.__file__,
                        "--transport",
                        "direct",
                        "--result",
                        str(result),
                    ],
                    stdin=slave,
                    stdout=slave,
                    stderr=slave,
                    env={**os.environ, "PANESKIN_OWNED_TERMINAL_PROBE": "1"},
                    start_new_session=True,
                )
                stream = bytearray()
                pending = bytearray()
                exchanges = 0
                numbers = []
                deleted = []
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    readable, _, _ = select.select([master], [], [], 0.03)
                    if not readable:
                        if child.poll() is not None:
                            break
                        continue
                    data = os.read(master, 4096)
                    stream.extend(data)
                    pending.extend(data)
                    reply = b""
                    while match := token.search(pending):
                        body = match[1]
                        del pending[: match.end()]
                        if body is None:
                            if exchanges in (1, 2):
                                reply += (
                                    probe.ESC
                                    + b"[?6;1$y"
                                    + probe.ESC
                                    + b"[?7;2$y"
                                    + probe.ESC
                                    + b"P1$r2;9r"
                                    + probe.ST
                                    + probe.ESC
                                    + b"P1$r31;1m"
                                    + probe.ST
                                )
                            row, col = cursors[exchanges]
                            reply += probe.ESC + f"[{row};{col}R".encode()
                            exchanges += 1
                            continue
                        controls = body.split(b";", 1)[0].decode("ascii")
                        ids = dict(field.split("=", 1) for field in controls.split(","))
                        action = ids["a"]
                        if action == "t":
                            numbers.append(ids["I"])
                            if len(numbers) == 1 or not lose_second_ack:
                                reply += probe.packet(
                                    f"i={20 + len(numbers)},I={ids['I']}", b"OK"
                                )
                        elif action in {"q", "p", "f"}:
                            header = f"i={ids['i']}"
                            if action == "p":
                                header += f",p={ids['p']}"
                            elif action == "f":
                                header += ",r=2"
                            reply += probe.packet(header, b"OK")
                        elif action == "d":
                            self.assertEqual(ids["d"], "I")
                            deleted.append((int(ids["i"]), ids["q"]))
                        else:
                            self.assertEqual(action, "a")
                    if reply:
                        cut = len(reply) // 2
                        os.write(master, reply[:cut])
                        time.sleep(0.002)
                        os.write(master, reply[cut:])
                else:
                    self.fail("owned probe exceeded fake peer deadline")

                restored = termios.tcgetattr(slave)
                original[3] &= ~getattr(termios, "PENDIN", 0)
                restored[3] &= ~getattr(termios, "PENDIN", 0)
                self.assertEqual(original, restored)
                self.assertEqual(
                    nonblocking, fcntl.fcntl(slave, fcntl.F_GETFL) & os.O_NONBLOCK
                )
                self.assertIn(probe.ESC + b"[?1049l", stream)
                self.assertNotIn(b"Traceback", stream)
                self.assertEqual(len(numbers), 2)
                self.assertEqual(numbers[0], numbers[1])
                report = json.loads(result.read_text())
                self.assertTrue(report["restoration_ok"])
                self.assertFalse(report["screen_present_verified"])
                self.assertEqual(report["cursor_scope"], "single_transport_envelope")
                return child.returncode, report, deleted
            finally:
                if child is not None and child.poll() is None:
                    child.kill()
                    child.wait(timeout=2)
                os.close(master)
                os.close(slave)

    def test_successful_lifecycle_with_fragmented_owned_replies(self):
        code, report, deleted = self.exercise(lose_second_ack=False)
        self.assertEqual(code, 0)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["allocated_ids"], [21, 22])
        self.assertEqual(len(report["cursor_checks"]), 4)
        self.assertTrue(all(check["passed"] for check in report["cursor_checks"]))
        self.assertEqual(deleted, [(21, "0"), (22, "0"), (21, "2"), (22, "2")])

    def test_lost_allocation_ack_cleans_only_confirmed_image(self):
        code, report, deleted = self.exercise(lose_second_ack=True)
        self.assertEqual(code, 1)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["allocated_ids"], [21])
        self.assertIsNotNone(report["allocation_pending"])
        self.assertEqual(report["cases"]["alternate_state"], "passed")
        self.assertEqual(deleted, [(21, "2")])


if __name__ == "__main__":
    unittest.main()
