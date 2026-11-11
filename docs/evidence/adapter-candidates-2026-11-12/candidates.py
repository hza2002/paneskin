#!/usr/bin/env python3
"""Bounded fixture-only candidate research; never display authorization."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

MAX_FILE = 8 * 1024 * 1024
MAX_CELLS = 20_000
# Only the one-cell glyph subset present in these reviewed recordings. This is
# not a Unicode width implementation. The reconstructed cell hash must match.
ONE_CELL = frozenset("\u00a0·•›←→⇧⌃⌥⏵─▀█▐▛▜▝◦⚠❯")
CASES = (
    ("codex", "startup-resize"),
    ("codex", "menu-resize-exit"),
    ("codex", "brand-reply"),
    ("codex", "main-menu-resize-exit"),
    ("claude", "trust-resize"),
    ("claude", "main-resize-exit"),
)


def read_json(path):
    with path.open("rb") as stream:
        data = stream.read(MAX_FILE + 1)
    if len(data) > MAX_FILE:
        raise ValueError("research input limit")
    return json.loads(data)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def snapshot(checkpoint):
    """Recover the narrow recorded cell subset, or return unavailable."""
    rows, columns = checkpoint["rows"], checkpoint["columns"]
    base = {"available": False, "phase": checkpoint["phase"]}
    if type(rows) is not int or type(columns) is not int:
        return base
    if not 0 < rows <= 200 or not 0 < columns <= 500 or rows * columns > MAX_CELLS:
        return base
    text = checkpoint["vt100"].get("text_rows")
    if not isinstance(text, list) or len(text) != rows:
        return base
    cells = []
    for line in text:
        if not isinstance(line, str) or len(line) > columns:
            return base
        if any(not (32 <= ord(ch) < 127 or ch in ONE_CELL) for ch in line):
            return base
        cells.append([[ch, 1] for ch in line.ljust(columns)])
    encoded = json.dumps(cells, ensure_ascii=False, separators=(",", ":")).encode()
    if hashlib.sha256(encoded).hexdigest() != checkpoint["vt100"].get("cells_sha256"):
        return base
    return {
        "available": True,
        "phase": checkpoint["phase"],
        "cells": cells,
        "lines": tuple("".join(cell[0] for cell in row) for row in cells),
        "alternate": checkpoint["vt100"]["alternate"],
        "rows": rows,
        "columns": columns,
    }


def result(status, reason, candidates=()):
    return {"status": status, "reason": reason, "candidates": list(candidates)}


def preliminary(view):
    if not view["available"]:
        return result("unavailable", "missing_or_unverified_cell_widths")
    if view["phase"] == "after_resize":
        return result("unavailable", "resize_intermediate")
    if not view["alternate"]:
        return result("absent", "not_main_alternate_screen")
    lines = view["lines"]
    if any(
        "Accessing workspace:" in line or "Yes, I trust this folder" in line
        for line in lines
    ):
        return result("absent", "protected_trust_dialog")
    text = "\n".join(lines).lower()
    if (
        "transcript" in text
        and "close" in text
        and any(
            "shortcuts" in line.lower() and "for shortcuts" not in line.lower()
            for line in lines
        )
    ):
        return result("absent", "protected_shortcuts_menu")
    return None


def pair(match, row, mark_rect, mark_text):
    # snapshot() verified every character is exactly one predicted cell by
    # comparing the entire reconstructed cell/width hash with the source model.
    start, end = match.span("title")
    return result(
        "tentative",
        "recorded_profile_anchors",
        (
            {
                "role": "title",
                "rect": [start, row, end - start, 1],
                "text": match["title"],
            },
            {"role": "mark", "rect": mark_rect, "text": mark_text},
        ),
    )


def recognize_codex(view):
    rejected = preliminary(view)
    if rejected is not None:
        return rejected
    lines = view["lines"]
    pattern = re.compile(r"^ *(?P<mark>>_) (?P<title>OpenAI Codex) \(v0\.167\.1\) *$")
    headers = [
        (row, match)
        for row, line in enumerate(lines)
        if (match := pattern.fullmatch(line))
    ]
    if len(headers) > 1:
        return result("ambiguous", "duplicate_headers")
    if not headers:
        return result("absent", "no_recorded_header")
    row, match = headers[0]
    if row >= 8:
        return result("absent", "header_outside_recorded_band")
    directory = any(
        line.lstrip().startswith("/") and line.count("/") >= 2
        for line in lines[row + 1 : row + 5]
    )
    prompt = any(
        line.lstrip().startswith("› Ask Codex to do anything") for line in lines[-6:]
    )
    footer = "? for shortcuts" in lines[-1]
    if not directory or not prompt or not footer:
        return result("absent", "missing_protected_context")
    start, end = match.span("mark")
    return pair(match, row, [start, row, end - start, 1], match["mark"])


def recognize_claude(view):
    rejected = preliminary(view)
    if rejected is not None:
        return rejected
    lines = view["lines"]
    pattern = re.compile(r"^ ▐▛███▛█ +(?P<title>Claude Code) v2\.1\.311 *$")
    headers = [
        (row, match)
        for row, line in enumerate(lines)
        if (match := pattern.fullmatch(line))
    ]
    if len(headers) > 1:
        return result("ambiguous", "duplicate_headers")
    if not headers:
        return result("absent", "no_recorded_header")
    row, match = headers[0]
    if row >= 8 or row + 2 >= len(lines):
        return result("absent", "header_outside_recorded_band")
    logo = lines[row + 1].startswith("▝▜██████▀") and lines[row + 2].startswith(
        " ▝▝   ▝▝"
    )
    directory = lines[row + 2][11:].lstrip().startswith("/")
    prompt_rows = [
        r
        for r in range(max(0, len(lines) - 6), len(lines))
        if lines[r].strip(" \u00a0") == "❯"
    ]
    prompt = any(
        0 < r < len(lines) - 1
        and set(lines[r - 1].strip()) == {"─"}
        and set(lines[r + 1].strip()) == {"─"}
        for r in prompt_rows
    )
    footer = "shift+tab to cycle" in lines[-1]
    if not logo or not directory or not prompt or not footer:
        return result("absent", "missing_protected_context")
    return pair(
        match,
        row,
        [0, row, 9, 3],
        "\n".join(line[:9].rstrip() for line in lines[row : row + 3]),
    )


def evaluate(checkpoint, lineage):
    view = snapshot(checkpoint)
    return {
        "source": lineage,
        "viewport": [checkpoint["columns"], checkpoint["rows"]],
        "candidate_is_authorization": False,
        "claude": recognize_claude(view),
        "codex": recognize_codex(view),
    }


def run(repo, output):
    fixture_root = repo / "docs/evidence/cli-observation-fixtures"
    replay = fixture_root / "replay"
    records = []
    for app, case in CASES:
        fixture = fixture_root / app / (case + ".events.json")
        report = replay / ("results-" + app) / case / "original.json"
        manifest = read_json(report.with_name("manifest.json"))
        if manifest["source_sha256"] != digest(fixture):
            raise ValueError("fixture/replay identity mismatch")
        events = read_json(fixture)
        for index, checkpoint in enumerate(read_json(report)["checkpoints"]):
            event = checkpoint["event_index"]
            resize_count = sum(item["kind"] == "resize" for item in events[:event])
            if checkpoint["phase"] == "after_resize":
                resize_count += 1
            lineage = {
                "application": app,
                "case": case,
                "events_sha256": digest(fixture),
                "prediction_sha256": digest(report),
                "checkpoint_index": index,
                "source_event_index": event,
                "phase": checkpoint["phase"],
                "geometry_epoch": max(0, resize_count - 1),
            }
            records.append(evaluate(checkpoint, lineage))
    # Only two additional prefixes, using the unchanged locked replay tool. No
    # invented actions or all-event subprocess loop; final snapshots describe
    # exactly the captured output through each source event.
    fixture = fixture_root / "codex/main-menu-resize-exit.events.json"
    events = read_json(fixture)
    subprocess.run(
        [
            "cargo",
            "build",
            "--offline",
            "--locked",
            "--manifest-path",
            str(replay / "Cargo.toml"),
        ],
        check=True,
    )
    sys.path.insert(0, str(replay))
    from prepare import prepare

    with tempfile.TemporaryDirectory(prefix="ps-adapter-prefix-") as scratch:
        scratch = Path(scratch)
        for event in (126, 136):
            source = scratch / (str(event) + ".events.json")
            source.write_text(json.dumps(events[: event + 1]))
            source.chmod(0o600)
            destination = scratch / str(event)
            prepare(source, destination)
            report = destination / "original.json"
            subprocess.run(
                [
                    str(replay / "target/debug/paneskin-avt-observation-research"),
                    str(destination / "original.plan"),
                    str(report),
                ],
                check=True,
            )
            checkpoint = read_json(report)["checkpoints"][-1]
            lineage = {
                "application": "codex",
                "case": "main-menu-resize-exit",
                "events_sha256": digest(fixture),
                "prefix_events_sha256": digest(source),
                "prediction_sha256": digest(report),
                "source_event_index": event,
                "source_output_time": events[event]["time"],
                "phase": "prefix_final",
                "geometry_epoch": sum(
                    item["kind"] == "resize" for item in events[: event + 1]
                )
                - 1,
            }
            records.append(evaluate(checkpoint, lineage))
    output.mkdir(mode=0o700)
    artifact = {
        "scope": "fixture-only tentative title/mark recognition",
        "display_authorization": False,
        "public_target_schema": False,
        "coverage": "all archived full-text checkpoints plus real Codex source prefixes 126/136; not every output event",
        "records": records,
    }
    encoded = (json.dumps(artifact, indent=2, ensure_ascii=False) + "\n").encode()
    if len(encoded) > 1024 * 1024:
        raise ValueError("research result limit")
    path = output / "results.json"
    with path.open("xb") as stream:
        stream.write(encoded)
    path.chmod(0o600)
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repo", type=Path, default=Path(__file__).resolve().parents[3]
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    records = run(args.repo.resolve(), args.output)
    counts = {
        app: {
            state: sum(record[app]["status"] == state for record in records)
            for state in ("tentative", "absent", "ambiguous", "unavailable")
        }
        for app in ("claude", "codex")
    }
    print(
        json.dumps(
            {
                "checkpoints": len(records),
                "states": counts,
                "display_authorization": False,
            }
        )
    )


if __name__ == "__main__":
    main()
