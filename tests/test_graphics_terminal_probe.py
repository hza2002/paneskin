"""Safety/format checks for the developer probe; these never open a real terminal."""

import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from graphics_terminal_probe import ESC, ST, ProbeError, load_fixture, unwrap, validate_command, wrap


class ProbeManifestTests(unittest.TestCase):
    def command(self, data):
        return {"name": "static_place", "bytes_base64": base64.b64encode(data).decode(),
                "image_id": 12, "expect_reply": False}

    def test_tmux_envelope_round_trip_and_escaping(self):
        raw = ESC + b"_Ga=p,i=12,p=1,C=1" + ST
        wrapped = wrap(raw, "tmux")
        self.assertEqual(unwrap(wrapped, "tmux"), raw)
        self.assertEqual(validate_command(self.command(wrapped), "tmux", {12})["data"], wrapped)
        with self.assertRaises(ProbeError):
            unwrap(ESC + b"Ptmux;" + raw + ST, "tmux")

    def test_owned_delete_allowed_but_global_and_foreign_delete_rejected(self):
        owned = self.command(ESC + b"_Ga=d,d=I,i=12" + ST)
        validate_command(owned, "direct", {12})
        for packet in [b"a=d", b"a=d,d=A,i=12", b"a=d,d=I,i=99"]:
            with self.subTest(packet=packet), self.assertRaises(ProbeError):
                validate_command(self.command(ESC + b"_G" + packet + ST), "direct", {12})

    def test_non_graphics_escape_and_incomplete_packet_rejected(self):
        for raw in [ESC + b"[2J", ESC + b"_Ga=p,i=12", ESC + b"_Ga=p,i=12" + ST + ESC + b"]52;clipboard" + ST]:
            with self.subTest(raw=raw), self.assertRaises(ProbeError):
                validate_command(self.command(raw), "direct", {12})

    def test_manifest_marks_cleanup_and_requires_named_cursor_placement(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.json"
            place = self.command(ESC + b"_Ga=p,i=12,p=1,C=1" + ST)
            cleanup = self.command(ESC + b"_Ga=d,d=I,i=12" + ST)
            cleanup["name"] = "cleanup"
            fixture = {"transport": "direct", "image_ids": [12], "commands": [place],
                       "cleanup_commands": [cleanup], "cursor_placement": "static_place"}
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
            process = subprocess.run([sys.executable, str(Path(__file__).with_name("graphics_terminal_probe.py")),
                                      "--fixture", "/nonexistent", "--result", str(result)],
                                     env=env, capture_output=True)
            self.assertEqual(process.returncode, 2)
            self.assertEqual(process.stdout, b"")
            self.assertFalse(result.exists())
            self.assertIn(b"PANESKIN_OWNED_TERMINAL_PROBE=1", process.stderr)


if __name__ == "__main__":
    unittest.main()
