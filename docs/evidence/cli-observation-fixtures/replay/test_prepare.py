import base64
import json
from pathlib import Path
import stat
import struct
import tempfile
import unittest

from prepare import MAGIC, prepare


def output(data):
    return {"kind": "output", "base64": base64.b64encode(data).decode(), "time": 0}


def records(path):
    data = path.read_bytes()
    assert data.startswith(MAGIC)
    offset = len(MAGIC)
    result = []
    while offset < len(data):
        kind, index = struct.unpack_from("<BI", data, offset)
        offset += 5
        if kind == 3:
            result.append((kind, index))
        elif kind == 2:
            columns, rows = struct.unpack_from("<II", data, offset)
            offset += 8
            result.append((kind, index, columns, rows))
        else:
            length = struct.unpack_from("<I", data, offset)[0]
            offset += 4
            raw = data[offset : offset + length]
            offset += length
            length = struct.unpack_from("<I", data, offset)[0]
            offset += 4
            text = data[offset : offset + length]
            offset += length
            result.append((kind, index, raw, text))
    return result


class PrepareTests(unittest.TestCase):
    def run_fixture(self, events):
        temporary = tempfile.TemporaryDirectory(prefix="ps-replay-test-")
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        source = root / "events.json"
        source.write_text(json.dumps(events))
        destination = root / "private"
        return prepare(source, destination), destination

    def test_incremental_utf8_preserves_only_output_bytes_and_resizes(self):
        events = [
            {"kind": "resize", "columns": 20, "rows": 4},
            output(b"A\xe4"),
            {
                "kind": "synthetic_terminal_reply",
                "base64": base64.b64encode(b"\xffIGNORED").decode(),
            },
            {"kind": "scripted_action", "text": "IGNORED"},
            output(b"\xb8\xadB"),
        ]
        summary, destination = self.run_fixture(events)
        self.assertTrue(summary["utf8_valid"])
        self.assertEqual(summary["output_bytes"], len("A中B".encode()))
        for mode in ("original", "split1", "split7"):
            parts = records(destination / (mode + ".plan"))
            self.assertEqual(parts[0], (2, 0, 20, 4))
            self.assertEqual(
                b"".join(p[2] for p in parts if p[0] == 1), "A中B".encode()
            )
            self.assertEqual(
                b"".join(p[3] for p in parts if p[0] == 1), "A中B".encode()
            )
            self.assertTrue(all(p[1] in (0, 1, 3, 4) for p in parts))
        self.assertEqual(stat.S_IMODE(destination.stat().st_mode), 0o700)
        for path in destination.iterdir():
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_invalid_utf8_has_no_plan_or_lossy_replacement(self):
        summary, destination = self.run_fixture(
            [{"kind": "resize", "columns": 20, "rows": 4}, output(b"bad\xff")]
        )
        self.assertFalse(summary["utf8_valid"])
        self.assertEqual(summary["plans"], [])
        self.assertEqual(list(destination.glob("*.plan")), [])
        self.assertNotIn("data", summary["utf8_error"])

    def test_truncated_utf8_reports_last_output_before_resize(self):
        summary, destination = self.run_fixture(
            [
                {"kind": "resize", "columns": 20, "rows": 4},
                output(b"\xe4"),
                {"kind": "resize", "columns": 10, "rows": 3},
            ]
        )
        self.assertFalse(summary["utf8_valid"])
        self.assertEqual(summary["utf8_error"]["event_index"], 1)
        self.assertFalse(list(destination.glob("*.plan")))

    def test_output_without_initial_geometry_is_rejected(self):
        with self.assertRaises(ValueError):
            self.run_fixture([output(b"text")])

    def test_oversized_geometry_is_rejected(self):
        with self.assertRaises(ValueError):
            self.run_fixture([{"kind": "resize", "columns": 1000, "rows": 1000}])


if __name__ == "__main__":
    unittest.main()
