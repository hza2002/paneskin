#!/usr/bin/env python3
"""Exercise the real owned-preview CLI in private PTYs with a scripted terminal.

The child replays reviewed Claude/Codex output and receives real forwarded input.
The terminal peer verifies protocol/order only, never visible pixels.
"""

import argparse
import base64
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
TOKEN = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\|\x1b\[16t")


def fixture_cache(root, stamp):
    manifest = json.loads((ROOT / "tests/fixtures/assets/valid.json").read_text())
    clip = manifest["clips"][0]
    clip["id"] = "static"
    clip["durations_us"] = [1_000_000]
    clip["variants"][0]["id"] = "large"
    clip["variants"][0]["frame_blob_indices"] = [0]
    encoded = json.dumps(manifest, separators=(",", ":")).encode()
    artifact = hashlib.sha256(encoded).hexdigest()
    cache = root / "cache"
    obj = cache / "objects" / artifact
    obj.mkdir(parents=True)
    (cache / "refs").mkdir()
    (cache / "themes").mkdir()
    (cache / "catalog.lock").touch()
    (obj / "lease.lock").touch()
    (obj / "manifest.json").write_bytes(encoded)
    (obj / "frames.bin").write_bytes(
        (ROOT / "tests/fixtures/cache/frames.bin").read_bytes()
    )
    (cache / "refs" / (manifest["build_key"] + ".json")).write_text(
        json.dumps({"artifact_id": artifact})
    )
    (cache / "themes/huawei.json").write_text(
        json.dumps(
            {
                "version": 1,
                "source_stamp": stamp,
                "toolchain_fingerprint": "0" * 64,
                "profiles": {"dark_full": manifest["build_key"]},
            }
        )
    )
    return cache


def expected_frame(cache):
    selection = json.loads((cache / "themes/huawei.json").read_text())
    ref = json.loads(
        (cache / "refs" / (selection["profiles"]["dark_full"] + ".json")).read_text()
    )
    obj = cache / "objects" / ref["artifact_id"]
    manifest = json.loads((obj / "manifest.json").read_text())
    clip = next(c for c in manifest["clips"] if c["id"] == "static")
    variant = next(v for v in clip["variants"] if v["id"] == "large")
    blob = manifest["blobs"][variant["frame_blob_indices"][0]]
    with (obj / "frames.bin").open("rb") as source:
        source.seek(blob["offset"])
        return source.read(blob["length"])


def exercise(binary, stamp, app, mode, supplied_cache=None):
    with tempfile.TemporaryDirectory(prefix="ps-owned-smoke-") as directory:
        root = Path(directory).resolve()
        cache = supplied_cache or fixture_cache(root, stamp)
        frame = expected_frame(cache)
        fixture, cut = (
            ("main-resize-exit", 41)
            if app == "claude"
            else ("main-menu-resize-exit", 34)
        )
        events = json.loads(
            (
                ROOT
                / f"docs/evidence/cli-observation-fixtures/{app}/{fixture}.events.json"
            ).read_text()
        )
        chunks = [e["base64"] for e in events[:cut] if e["kind"] == "output"]
        (root / "chunks.json").write_text(json.dumps(chunks))
        bin_dir = root / "bin"
        bin_dir.mkdir()
        child = bin_dir / app
        child.write_text(
            f"#!{sys.executable}\n"
            "import base64,json,os,pathlib,signal,time,tty\n"
            "signal.alarm(8)\ntty.setraw(0)\n"
            f"root=pathlib.Path({str(root)!r})\n"
            "for chunk in json.loads((root/'chunks.json').read_text()):\n"
            " os.write(1,base64.b64decode(chunk)); time.sleep(0.002)\n"
            "time.sleep(0.015)\n"
            "os.write(1,base64.b64decode(json.loads((root/'chunks.json').read_text())[-1]))\n"
            "(root/'startup_ready').touch()\n"
            "received=bytearray()\n"
            "while b'GO\\n' not in received: received.extend(os.read(0,4096))\n"
            "(root/'input.bin').write_bytes(received)\n"
            "os.write(1,b'AFTER_INPUT')\nraise SystemExit(29)\n"
        )
        child.chmod(0o700)
        env = os.environ.copy()
        for key in (
            "TMUX",
            "TMUX_PANE",
            "STY",
            "SSH_CONNECTION",
            "SSH_TTY",
            "SSH_CLIENT",
        ):
            env.pop(key, None)
        env.update(
            HOME=str(root),
            XDG_DATA_HOME=str(root / "data"),
            TERM_PROGRAM="ghostty",
            PATH=str(bin_dir) + os.pathsep + env.get("PATH", ""),
        )
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 58, 238, 2380, 1160))
        before = termios.tcgetattr(slave)
        process = None

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        try:
            process = subprocess.Popen(
                [
                    str(binary),
                    "owned-preview",
                    "--app",
                    app,
                    "--cache",
                    str(cache),
                    "--owned-terminal",
                ],
                stdin=slave,
                stdout=slave,
                stderr=slave,
                env=env,
                preexec_fn=controlling_terminal,
                cwd=root,
            )
            stream, pending = bytearray(), bytearray()
            started = time.monotonic()
            transfer = None
            png_parts = bytearray()
            placed = False
            sent_input = False
            deleted = False
            application_replies = bytearray()
            geometry_queries = 0
            while time.monotonic() - started < 8:
                if select.select([master], [], [], 0.02)[0]:
                    try:
                        data = os.read(master, 65536)
                    except OSError as error:
                        if error.errno != errno.EIO:
                            raise
                        data = b""
                    stream.extend(data)
                    pending.extend(data)
                    while match := TOKEN.search(pending):
                        body = match[1]
                        del pending[: match.end()]
                        if body is None:
                            geometry_queries += 1
                            if mode != "no_geometry":
                                response = b"\x1b[6;20;10t"
                                os.write(master, response)
                                if geometry_queries > 1:
                                    application_replies.extend(response)
                            continue
                        header, _, payload = body.partition(b";")
                        fields = dict(
                            item.split(b"=", 1)
                            for item in header.split(b",")
                            if b"=" in item
                        )
                        if b"a" in fields:
                            transfer = fields
                            png_parts.clear()
                        else:
                            assert transfer is not None
                            transfer.update(fields)
                        png_parts.extend(base64.b64decode(payload))
                        if fields.get(b"m") == b"1":
                            continue
                        action = transfer[b"a"]
                        reply = b""
                        if action == b"q":
                            reply = b"\x1b_Gi=" + transfer[b"i"] + b";OK\x1b\\"
                            if transfer.get(b"f") == b"24":
                                application_replies.extend(reply)
                            elif mode == "query_timeout":
                                reply = b""
                        elif action == b"t":
                            assert (root / "startup_ready").exists(), (
                                "allocation began before the startup redraw burst ended"
                            )
                            assert bytes(png_parts) == frame, (
                                "uploaded payload differs from selected cache frame"
                            )
                            reply = b"\x1b_Gi=7,I=" + transfer[b"I"] + b";OK\x1b\\"
                        elif action == b"p":
                            assert transfer[b"i"] == b"7"
                            placed = True
                            reply = b"\x1b_Gi=7,p=" + transfer[b"p"] + b";OK\x1b\\"
                        elif action == b"d":
                            assert transfer[b"i"] == b"7" and transfer[b"d"] == b"I"
                            deleted = True
                        else:
                            raise AssertionError(
                                f"unexpected graphics action {action!r}"
                            )
                        if reply:
                            os.write(master, reply)
                        transfer = None
                if not sent_input and (
                    (mode == "success" and placed)
                    or (mode != "success" and time.monotonic() - started > 0.8)
                ):
                    os.write(master, b"GO\n")
                    sent_input = True
                if process.poll() is not None:
                    break
            else:
                raise AssertionError(
                    f"owned preview deadline: placed={placed}, deleted={deleted}, "
                    f"input_sent={sent_input}, output_bytes={len(stream)}"
                )
            # Drain final diagnostics after the child and wrapper have exited.
            while select.select([master], [], [], 0)[0]:
                try:
                    data = os.read(master, 65536)
                except OSError as error:
                    if error.errno == errno.EIO:
                        break
                    raise
                if not data:
                    break
                stream.extend(data)
            assert process.returncode == 29, bytes(stream[-1600:])
            assert b"AFTER_INPUT" in stream
            assert (root / "input.bin").read_bytes() == application_replies + b"GO\n"
            assert termios.tcgetattr(master) == before
            logs = [
                json.loads(line)
                for path in root.rglob("session-*.jsonl")
                for line in path.read_text().splitlines()
            ]
            summary = next(
                row for row in logs if row["event"] == "owned_preview_finished"
            )
            assert summary["placement_acknowledged"] == (mode == "success"), summary
            if mode == "success":
                assert deleted and summary["removal_barrier_observed"], summary
                assert stream.index(b"\x1b_Ga=d,") < stream.index(b"AFTER_INPUT")
            else:
                assert not placed and not deleted, summary
            print(f"{app}/{mode}: passed (protocol peer, pixels unverified)")
        finally:
            os.close(master)
            os.close(slave)
            if process is not None and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--source-stamp", required=True)
    parser.add_argument("--cache", type=Path)
    args = parser.parse_args()
    for app, mode in (
        ("codex", "success"),
        ("claude", "success"),
        ("codex", "no_geometry"),
        ("codex", "query_timeout"),
    ):
        exercise(args.binary.resolve(), args.source_stamp, app, mode, args.cache)


if __name__ == "__main__":
    main()
