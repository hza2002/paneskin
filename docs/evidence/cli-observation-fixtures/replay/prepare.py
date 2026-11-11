"""Strict sanitized-fixture to private replay plans; never records input/replies."""

import argparse
import base64
import codecs
import collections
import hashlib
import json
import os
from pathlib import Path
import struct

MAX_FILE = 8 * 1024 * 1024
MAX_OUTPUT = 256 * 1024
MAX_CELLS = 20_000
MAGIC = b"PSRPLAN1"


def write_private(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as output:
        output.write(data)


def prepare(events_path, destination):
    if events_path.stat().st_size > MAX_FILE:
        raise ValueError("events file exceeds research limit")
    source = events_path.read_bytes()
    events = json.loads(source)
    if not isinstance(events, list) or len(events) > 20_000:
        raise ValueError("events must be a bounded list")
    destination.mkdir(mode=0o700)
    checked = []
    counts = collections.Counter()
    total = 0
    resizes = 0
    initialized = False
    for index, event in enumerate(events):
        if not isinstance(event, dict):
            raise ValueError("invalid event object")
        kind = event.get("kind")
        counts[
            kind
            if kind
            in (
                "output",
                "resize",
                "synthetic_terminal_reply",
                "scripted_action",
                "stop",
            )
            else "other"
        ] += 1
        if kind == "output":
            if not initialized:
                raise ValueError("output precedes initial geometry")
            data = base64.b64decode(event["base64"], validate=True)
            total += len(data)
            if total > MAX_OUTPUT:
                raise ValueError("output exceeds research limit")
            checked.append((1, index, data))
        elif kind == "resize":
            columns, rows = event["columns"], event["rows"]
            if (
                type(columns) is not int
                or type(rows) is not int
                or min(columns, rows) < 1
                or max(columns, rows) > 65535
                or columns * rows > MAX_CELLS
            ):
                raise ValueError("invalid research viewport")
            resizes += 1
            if resizes > 8:
                raise ValueError("too many research resize checkpoints")
            initialized = True
            checked.append((2, index, (columns, rows)))
        elif kind == "scripted_action":
            if not initialized:
                raise ValueError("action marker precedes initial geometry")
            checked.append((3, index, None))
    summary = {
        "schema_version": 1,
        "source_sha256": hashlib.sha256(source).hexdigest(),
        "event_counts": dict(counts),
        "output_bytes": total,
        "input_events_fed": False,
        "reply_events_fed": False,
        "utf8_valid": False,
        "plans": [],
    }
    # Validate the complete output byte stream before publishing any plan.
    strict = codecs.getincrementaldecoder("utf-8")("strict")
    last_output_index = None
    try:
        for kind, index, data in checked:
            if kind == 1:
                last_output_index = index
                strict.decode(data, final=False)
        strict.decode(b"", final=True)
    except UnicodeDecodeError as error:
        summary["utf8_error"] = {
            "event_index": last_output_index,
            "reason": error.reason,
            "start_in_decoder_buffer": error.start,
        }
        write_private(
            destination / "manifest.json",
            (json.dumps(summary, indent=2) + "\n").encode(),
        )
        return summary
    summary["utf8_valid"] = True
    for name, chunk_size in (("original", None), ("split1", 1), ("split7", 7)):
        decoder = codecs.getincrementaldecoder("utf-8")("strict")
        result = bytearray(MAGIC)
        records = 0
        for kind, index, data in checked:
            if kind == 3:
                result.extend(struct.pack("<BI", kind, index))
                records += 1
                continue
            if kind == 2:
                result.extend(struct.pack("<BIII", kind, index, *data))
                records += 1
                continue
            fragments = (
                [data]
                if chunk_size is None or not data
                else (
                    data[start : start + chunk_size]
                    for start in range(0, len(data), chunk_size)
                )
            )
            for fragment in fragments:
                text = decoder.decode(fragment, final=False).encode("utf-8")
                result.extend(struct.pack("<BII", kind, index, len(fragment)))
                result.extend(fragment)
                result.extend(struct.pack("<I", len(text)))
                result.extend(text)
                records += 1
        assert decoder.decode(b"", final=True) == ""
        filename = name + ".plan"
        write_private(destination / filename, bytes(result))
        summary["plans"].append({"name": name, "file": filename, "records": records})
    write_private(
        destination / "manifest.json", (json.dumps(summary, indent=2) + "\n").encode()
    )
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--events", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        summary = prepare(args.events, args.output)
    except (ValueError, KeyError, TypeError, OSError):
        parser.exit(1, "fixture preparation failed; no source content printed\n")
    print(
        json.dumps(
            {
                "output_bytes": summary["output_bytes"],
                "utf8_valid": summary["utf8_valid"],
                "plans": len(summary["plans"]),
            }
        )
    )
    return 0 if summary["utf8_valid"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
