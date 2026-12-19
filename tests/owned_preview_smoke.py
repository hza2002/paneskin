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
OUTSIDE_UPDATE = b"\x1b]0;PANESKIN OUTSIDE UPDATE\x1b\\\x1b[58;3H?\x1b[55;3H"
SYNC_HEARTBEAT_START = b"\x1b[?2026h\x1b[0m\x1b[55;3H\x1b[?25h"
SYNC_HEARTBEAT_END = b"\x1b[?2026l"
REDRAW_START = b"\x1b]0;PANESKIN RECOVERY REDRAW\x1b\\\x1b[0m\x1b[2J"


TOKEN = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\|\x1b\[16t")


def fixture_cache(root, stamp):
    manifest = json.loads((ROOT / "tests/fixtures/assets/valid.json").read_text())
    clip = manifest["clips"][0]
    clip["id"] = "static"
    clip["durations_us"] = [1_000_000]
    clip["variants"][0]["id"] = "small"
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
    fingerprint = "0" * 64
    binding = "\0".join(
        (
            "paneskin-profile-v2",
            "huawei",
            stamp,
            fingerprint,
            "dark_full",
            manifest["build_key"],
        )
    )
    (cache / "themes/huawei.json").write_text(
        json.dumps(
            {
                "version": 2,
                "source_stamp": stamp,
                "toolchain_fingerprint": fingerprint,
                "profiles": {"dark_full": manifest["build_key"]},
                "profile_checksums": {
                    "dark_full": hashlib.sha256(binding.encode()).hexdigest()
                },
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
    # At 238×58 with 10×20 cells both welcome areas need more than the
    # 640×576 tier. A full Huawei cache supplies retina, the fixture just small.
    variant = max(clip["variants"], key=lambda raster: raster["width"])
    blob = manifest["blobs"][variant["frame_blob_indices"][0]]
    with (obj / "frames.bin").open("rb") as source:
        source.seek(blob["offset"])
        return source.read(blob["length"])


def exercise(binary, stamp, app, mode, supplied_cache=None, *, outside=OUTSIDE_UPDATE):
    with tempfile.TemporaryDirectory(prefix="ps-owned-smoke-") as directory:
        root = Path(directory).resolve()
        if mode == "old_selection":
            cache = fixture_cache(root, stamp)
            path = cache / "themes/huawei.json"
            selection = json.loads(path.read_bytes())
            selection["version"] = 1
            del selection["profile_checksums"]
            path.write_text(json.dumps(selection))
        else:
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
        update = None
        redraw_chunks = []
        if mode == "outside_update":
            update = outside
        if mode in ("sync_split", "sync_timeout"):
            update = SYNC_HEARTBEAT_START + SYNC_HEARTBEAT_END
        if mode == "recover_redraw":
            # The welcome repaint initially shows "loading". Follow it with
            # the recorded directory update that makes the welcome recognizable.
            sync, paint, tail, end, directory = [
                base64.b64decode(event["base64"])
                for event in [*events[12:16], events[29]]
            ]
            # REDRAW_START already erased the whole screen using the default
            # background. Drop the leading default EL runs up to the first
            # colored footer erase. Its CUP and SGR establish new state.
            redundant = re.match(rb"(?:\x1b\[\d+;\d+H\x1b\[0m\x1b\[49m\x1b\[K)+", paint)
            assert redundant is not None
            redraw_chunks = [
                REDRAW_START,
                sync,
                paint[redundant.end() :],
                tail,
                end,
                directory,
            ]
            update = b"".join(redraw_chunks)
            (root / "redraw.json").write_text(
                json.dumps(
                    [base64.b64encode(chunk).decode() for chunk in redraw_chunks]
                )
            )
        if update is not None:
            (root / "update.bin").write_bytes(update)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        child = bin_dir / app
        child.write_text(
            f"#!{sys.executable}\n"
            "import base64,json,os,pathlib,signal,time,tty\n"
            "signal.alarm(8)\ntty.setraw(0)\n"
            f"root=pathlib.Path({str(root)!r})\n"
            # Startup timing is tested with explicit Instants in owned/startup.rs.
            # Replay one logical burst here so scheduler stalls cannot split it.
            "chunks=[base64.b64decode(c) for c in json.loads((root/'chunks.json').read_text())]\n"
            "with os.fdopen(os.dup(1), 'wb') as output: output.write(b''.join(chunks + chunks[-1:]))\n"
            "if (root/'update.bin').exists():\n"
            " while not (root/'send_update').exists(): time.sleep(0.002)\n"
            " update=(root/'update.bin').read_bytes()\n"
            f" mode={mode!r}\n"
            " if mode in ('sync_split','sync_timeout'):\n"
            "  os.write(1,update[:-8])\n"
            "  if mode=='sync_timeout':\n"
            "   while not (root/'release_update').exists(): time.sleep(0.002)\n"
            "  os.write(1,update[-8:])\n"
            " elif mode=='recover_redraw':\n"
            "  for i,chunk in enumerate(json.loads((root/'redraw.json').read_text())):\n"
            "   os.write(1,base64.b64decode(chunk))\n"
            "   while not (root/f'redraw_seen_{i}').exists(): time.sleep(0.002)\n"
            " else: os.write(1,update)\n"
            "received=bytearray()\n"
            "while b'GO\\n' not in received: received.extend(os.read(0,4096))\n"
            "(root/'input.bin').write_bytes(received)\n"
            # Write into the welcome transcript. Plain text at the composer
            # cursor is a draft update and may safely preserve the image.
            "os.write(1,b'\\x1b[20;30HAFTER_INPUT')\nraise SystemExit(29)\n"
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
                    "--theme",
                    "huawei",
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
            placements = 0
            allocation_numbers = set()
            last_allocation_reply = b""
            image_id = None
            update_due = None
            update_sent_at = None
            observed_at = None
            sent_input = False
            deletions = 0
            delayed_removal_reply = None
            delayed_first_removal = False
            application_replies = bytearray()
            geometry_queries = 0
            redraw_seen = 0
            failure = None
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
                            elif (
                                mode == "recover_redraw"
                                and placements == deletions == 1
                                and not delayed_first_removal
                            ):
                                # The redraw must wait for the deletion barrier,
                                # not just the deletion request reaching the PTY.
                                delayed_first_removal = True
                                delayed_removal_reply = (
                                    time.monotonic() + 0.075,
                                    reply,
                                )
                                reply = b""
                        elif action == b"t":
                            assert bytes(png_parts) == frame, (
                                "uploaded payload differs from selected cache frame"
                            )
                            assert transfer[b"I"] not in allocation_numbers, (
                                "a delayed allocation reply could claim the next image"
                            )
                            allocation_numbers.add(transfer[b"I"])
                            image_id = str(6 + len(allocation_numbers)).encode()
                            reply = (
                                b"\x1b_Gi="
                                + image_id
                                + b",I="
                                + transfer[b"I"]
                                + b";OK\x1b\\"
                            )
                            if mode == "recover_redraw" and last_allocation_reply:
                                # A duplicate from the previous upload belongs to
                                # the application once its transaction has closed.
                                os.write(master, last_allocation_reply)
                                application_replies.extend(last_allocation_reply)
                            last_allocation_reply = reply
                        elif action == b"p":
                            assert transfer[b"i"] == image_id
                            placements += 1
                            if placements == 1 and update is not None:
                                update_due = time.monotonic() + 0.1
                            reply = (
                                b"\x1b_Gi="
                                + image_id
                                + b",p="
                                + transfer[b"p"]
                                + b";OK\x1b\\"
                            )
                        elif action == b"d":
                            assert transfer[b"i"] == image_id and transfer[b"d"] == b"I"
                            deletions += 1
                        else:
                            raise AssertionError(
                                f"unexpected graphics action {action!r}"
                            )
                        if reply:
                            os.write(master, reply)
                        transfer = None
                now = time.monotonic()
                if delayed_removal_reply is not None:
                    assert REDRAW_START not in stream, (
                        "redraw preceded the removal barrier"
                    )
                    due, reply = delayed_removal_reply
                    if now >= due:
                        os.write(master, reply)
                        delayed_removal_reply = None
                if (
                    update_due is not None
                    and now >= update_due
                    and update_sent_at is None
                ):
                    (root / "send_update").touch()
                    update_sent_at = now
                    update_start = len(stream)
                if update_sent_at is not None and redraw_seen < len(redraw_chunks):
                    # Keep recorded feed boundaries stable. The first chunk
                    # also proves the application waited for the deletion
                    # barrier before sending the remainder of the repaint.
                    expected = b"".join(redraw_chunks[: redraw_seen + 1])
                    if expected in stream[update_start:]:
                        (root / f"redraw_seen_{redraw_seen}").touch()
                        redraw_seen += 1
                # The startup fixture may contain the same heartbeat. Only the
                # post-update output can release the unfinished timeout batch.
                if (
                    mode == "sync_timeout"
                    and update_sent_at is not None
                    and stream.rfind(SYNC_HEARTBEAT_START, update_start)
                    > stream.rfind(b"\x1b_Ga=d,")
                    >= 0
                ):
                    (root / "release_update").touch()
                if (
                    mode in ("outside_update", "sync_split")
                    and update_sent_at is not None
                    and update in stream[update_start:]
                ):
                    if observed_at is None:
                        observed_at = now
                    if not sent_input:
                        assert deletions == 0, (
                            "a complete update outside the image removed it"
                        )
                if not sent_input and (
                    (mode == "success" and placements == 1)
                    or (
                        mode in ("outside_update", "sync_split")
                        and observed_at is not None
                        and now - observed_at > 0.1
                    )
                    or (mode in ("recover_redraw", "sync_timeout") and placements == 2)
                    or (
                        mode in ("no_geometry", "query_timeout", "old_selection")
                        and now - started > 0.8
                    )
                ):
                    os.write(master, b"GO\n")
                    sent_input = True
                if (
                    update_sent_at is not None
                    and not sent_input
                    and now - update_sent_at >= 2
                ):
                    failure = (
                        f"{mode}: after application update, placements={placements}, "
                        f"deletions={deletions}, update_forwarded={update in stream}"
                    )
                    # Release a failed, otherwise idle fixture so the wrapper
                    # can finish its bounded diagnostic log. The case still fails.
                    if mode != "recover_redraw" or redraw_seen != len(redraw_chunks):
                        raise AssertionError(f"{failure}, redraw_chunks={redraw_seen}")
                    os.write(master, b"GO\n")
                    sent_input = True
                if process.poll() is not None:
                    break
            else:
                raise AssertionError(
                    failure
                    or f"owned preview deadline: placements={placements}, deletions={deletions}, "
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
            logs = [
                json.loads(line)
                for path in root.rglob("session-*.jsonl")
                for line in path.read_text().splitlines()
            ]
            if failure:
                transitions = [
                    (row["elapsed_ms"], row["state"], row.get("detail"))
                    for row in logs
                    if row["event"] == "owned_preview_transition"
                ]
                raise AssertionError(
                    f"{failure}\nRecent transitions: {transitions[-8:]}"
                )
            assert process.returncode == 29, bytes(stream[-1600:])
            assert b"AFTER_INPUT" in stream
            assert (root / "input.bin").read_bytes() == application_replies + b"GO\n"
            assert termios.tcgetattr(master) == before
            summary = next(
                row for row in logs if row["event"] == "owned_preview_finished"
            )
            expected_placements = (
                2
                if mode in ("recover_redraw", "sync_timeout")
                else int(mode in ("success", "outside_update", "sync_split"))
            )
            assert summary["placement_acknowledged"] == bool(expected_placements), (
                summary
            )
            assert placements == deletions == expected_placements, summary
            if mode == "old_selection":
                assert b"paneskin build huawei" in stream
                assert any(row.get("code") == "PS_CACHE_STALE" for row in logs)
                assert json.loads(path.read_bytes()) == selection
            deletion = b"\x1b_Ga=d,"
            if expected_placements:
                assert summary["removal_barrier_observed"], summary
                assert stream.rindex(deletion) < stream.index(b"AFTER_INPUT")
            if mode in ("outside_update", "sync_split"):
                assert stream.index(update, update_start) < stream.index(deletion)
            if mode == "sync_timeout":
                assert stream.index(deletion) < stream.index(update, update_start)
                assert stream.index(update, update_start) < stream.rindex(b"\x1b_Ga=p,")
            if mode == "recover_redraw":
                assert delayed_first_removal
                first, second = stream.index(deletion), stream.rindex(deletion)
                redraw = stream.index(REDRAW_START)
                assert first < redraw < stream.rindex(b"\x1b_Ga=p,") < second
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
    parser.add_argument(
        "--case", action="append", help="run just APP/MODE (repeatable)"
    )
    args = parser.parse_args()
    cases = (
        ("codex", "success"),
        ("claude", "success"),
        ("codex", "no_geometry"),
        ("codex", "old_selection"),
        ("codex", "query_timeout"),
        ("codex", "outside_update"),
        ("codex", "recover_redraw"),
        ("codex", "sync_split"),
        ("codex", "sync_timeout"),
    )
    if args.case and "codex/outside_repetitions" in args.case:
        cases += (("codex", "outside_repetitions"),)
    if args.case and not set(args.case) <= {f"{app}/{mode}" for app, mode in cases}:
        parser.error("unknown owned preview case")
    for app, mode in cases:
        if not args.case or f"{app}/{mode}" in args.case:
            if mode == "outside_repetitions":
                # Idempotent writes outside the placement must not force
                # another allocation or withdraw the sole active image.
                for count in (2, 4, 8):
                    exercise(
                        args.binary.resolve(),
                        args.source_stamp,
                        app,
                        "outside_update",
                        args.cache,
                        outside=OUTSIDE_UPDATE * count,
                    )
            else:
                exercise(
                    args.binary.resolve(), args.source_stamp, app, mode, args.cache
                )


if __name__ == "__main__":
    main()
