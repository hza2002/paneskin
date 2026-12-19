#!/usr/bin/env python3
"""Exercise owned playback over private PTYs with a scripted KGP peer."""

import argparse
import base64
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import zlib

from owned_preview_smoke import ROOT, TOKEN


OUTSIDE_FRAME_UPDATE = "\x1b[?2026h\x1b[56;1H\x1b[2K⠈⠒\x1b[56;3H\x1b[?2026l".encode()
RECOVERY_MODES = ("resume-welcome", "tier-shrink")
HIDE_WELCOME = b"\x1b]0;PANESKIN HIDE WELCOME\x1b\\\x1b[2J"


def solid_png(width, height, color):
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    rows = (b"\x00" + color * width) * height
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def create_cache(root, mode):
    manifest = json.loads((ROOT / "tests/fixtures/assets/valid.json").read_text())
    original = manifest["clips"][0]
    idle = [0] if mode in RECOVERY_MODES else [0, 0, 0, 1, 1, 1]
    manifest["clips"] = [
        {
            **original,
            "id": name,
            "native_fps": {"num": 10, "den": 1},
            "durations_us": [100_000] * len(indices),
            "variants": [{**original["variants"][0], "frame_blob_indices": indices}],
        }
        for name, indices in (("intro", [0, 1, 1, 1, 1]), ("idle", idle))
    ]
    pack = (ROOT / "tests/fixtures/cache/frames.bin").read_bytes()
    if mode == "slow-frame":
        # Three different 100 ms samples, repeated without a long hold.
        # A transfer taking over 200 ms always misses the very next sample.
        png = solid_png(16, 16, b"\x00\x00\xff\xff")
        manifest["blobs"].append(
            dict(
                offset=len(pack),
                length=len(png),
                sha256=hashlib.sha256(png).hexdigest(),
                width=16,
                height=16,
            )
        )
        pack += png
        for clip in manifest["clips"]:
            clip["durations_us"] = [100_000] * 3
            clip["variants"][0]["frame_blob_indices"] = [0, 1, 2]
    if mode == "header-only":
        width, height = 120, 20
        png = solid_png(width, height, b"\xff\x00\x00\xff")
        index = len(manifest["blobs"])
        manifest["blobs"].append(
            dict(
                offset=len(pack),
                length=len(png),
                sha256=hashlib.sha256(png).hexdigest(),
                width=width,
                height=height,
            )
        )
        pack += png
        manifest["clips"].append(
            {
                **original,
                "id": "title",
                "durations_us": [100_000],
                "variants": [
                    dict(
                        id="small",
                        width=width,
                        height=height,
                        frame_blob_indices=[index],
                    )
                ],
            }
        )
    if mode == "tier-shrink":
        for color in (b"\xff\x00\x00\xff", b"\x00\xff\x00\xff"):
            png = solid_png(16, 900, color)
            manifest["blobs"].append(
                dict(
                    offset=len(pack),
                    length=len(png),
                    sha256=hashlib.sha256(png).hexdigest(),
                    width=16,
                    height=900,
                )
            )
            pack += png
        for clip in manifest["clips"]:
            clip["variants"].append(
                dict(
                    id="large",
                    width=16,
                    height=900,
                    frame_blob_indices=[
                        index + 2 for index in clip["variants"][0]["frame_blob_indices"]
                    ],
                )
            )
    manifest["pack"] = {
        "bytes": len(pack),
        "sha256": hashlib.sha256(pack).hexdigest(),
    }
    encoded = json.dumps(manifest, separators=(",", ":")).encode()
    artifact = hashlib.sha256(encoded).hexdigest()
    cache = root / "cache"
    obj = cache / "objects" / artifact
    obj.mkdir(parents=True)
    (cache / "refs").mkdir()
    (cache / "catalog.lock").touch()
    (obj / "lease.lock").touch()
    (obj / "manifest.json").write_bytes(encoded)
    (obj / "frames.bin").write_bytes(pack)
    key = manifest["build_key"]
    (cache / "refs" / f"{key}.json").write_text(json.dumps({"artifact_id": artifact}))
    blobs = [
        pack[blob["offset"] : blob["offset"] + blob["length"]]
        for blob in manifest["blobs"]
    ]
    return cache, key, blobs


def create_child(root, mode):
    fixture = (
        ROOT
        / "docs/evidence/owned-preview-2026-11-25/codex-0.172.0-startup.events.json"
    )
    events = json.loads(fixture.read_text())
    startup = b"".join(
        base64.b64decode(event["base64"])
        for event in events
        if event["kind"] == "output"
    )
    (root / "startup.bin").write_bytes(startup)
    if mode in RECOVERY_MODES:
        # Restore the same welcome after leaving the alternate screen blank
        # longer than the intro's entire duration.
        repaint = [*events[7:10], events[12]]
        (root / "hide.bin").write_bytes(HIDE_WELCOME + "⠈".encode())
        redraw = b"".join(base64.b64decode(event["base64"]) for event in repaint)
        if mode == "tier-shrink":
            # A complete guide redraw makes the same safe band too short for
            # the 900 px tier. The test preserves the paused intro sample.
            redraw += (
                b"\x1b[?2026h"
                b"\x1b[5;3HTo get started, describe a task or try one of these commands:"
                b"\x1b[7;3H/init - create an AGENTS.md file with instructions for Codex"
                b"\x1b[8;3H/status - show current session configuration"
                b"\x1b[9;3H/permissions - choose what Codex is allowed to do"
                b"\x1b[10;3H/model - choose what model and reasoning effort to use"
                b"\x1b[11;3H/review - review any changes and find issues"
                b"\x1b[55;3H\x1b[?2026l"
            )
        (root / "repaint.bin").write_bytes(redraw)
    if mode == "outside-frame":
        (root / "outside-frame.bin").write_bytes(OUTSIDE_FRAME_UPDATE)
    child = root / "child"
    update = b"\x1b[2;7H" if mode == "header-only" else b"\x1b[20;10H"
    child.write_text(
        f"#!{sys.executable}\n"
        "import os,pathlib,signal,time,tty\n"
        "signal.alarm(10)\ntty.setraw(0)\n"
        "os.write(1,pathlib.Path('startup.bin').read_bytes())\n"
        "if pathlib.Path('hide.bin').exists():\n"
        " while not pathlib.Path('hide_welcome').exists(): time.sleep(0.002)\n"
        " os.write(1,pathlib.Path('hide.bin').read_bytes())\n"
        " time.sleep(0.65)\n"
        " os.write(1,pathlib.Path('repaint.bin').read_bytes())\n"
        "if pathlib.Path('outside-frame.bin').exists():\n"
        " while not pathlib.Path('outside_frame').exists(): time.sleep(0.002)\n"
        " os.write(1,pathlib.Path('outside-frame.bin').read_bytes())\n"
        "data=bytearray()\n"
        "while b'GO\\n' not in data: data.extend(os.read(0,4096))\n"
        "pathlib.Path('input.bin').write_bytes(data)\n"
        f"os.write(1,{update + b'AFTER_INPUT'!r})\nraise SystemExit(29)\n"
    )
    child.chmod(0o700)
    return child


def reply(**fields):
    return b"\x1b_G" + b",".join(k.encode() + b"=" + v for k, v in fields.items())


class Peer:
    def __init__(self, mode, blobs, master, root):
        self.mode = mode
        self.first_changed_blob = 3 if mode == "tier-shrink" else 1
        self.blobs = blobs
        self.master = master
        self.root = root
        self.pending = bytearray()
        self.stream = bytearray()
        self.action_barrier = None
        self.nonces = set()
        self.slots = {}
        self.ready = None
        self.current = 1
        self.placed = False
        self.deleted = False
        self.sent_input = False
        self.selected_blobs = []
        self.frames = 0
        self.hold_until = None
        self.held_barrier = None
        self.late_reply = None
        self.removal_fenced = False
        self.allocations = []
        self.image_id = None
        self.hide_requested = False
        self.resumed_place_fenced = False

    def send_input(self):
        assert not self.sent_input
        os.write(self.master, b"GO\n")
        self.sent_input = True

    def send(self, data):
        os.write(self.master, data)

    def accept(self, data):
        self.stream.extend(data)
        self.pending.extend(data)
        while match := TOKEN.search(self.pending):
            body = match[1]
            del self.pending[: match.end()]
            if body is None:
                self.send(b"\x1b[6;20;10t")
                continue
            header, _, payload = body.partition(b";")
            fields = dict(item.split(b"=", 1) for item in header.split(b","))
            assert fields.get(b"m") != b"1", "fixture PNG fits one message"
            self.handle(fields, base64.b64decode(payload, validate=True))

    def handle(self, fields, png):
        action = fields[b"a"]
        if action == b"q":
            nonce = fields[b"i"]
            assert nonce not in self.nonces and nonce not in (b"7", b"8")
            self.nonces.add(nonce)
            barrier = reply(i=nonce) + b";OK\x1b\\"
            if self.mode == "late-frame" and self.action_barrier == b"f":
                self.late_reply += barrier
            elif self.mode == "late-select" and self.action_barrier == b"a":
                self.late_reply = barrier
            elif (
                self.mode in ("late-frame", "late-select")
                and self.action_barrier == b"d"
            ):
                # The upload or selection timed out. Neither can be promoted
                # by the earlier reply. The removal barrier must still work.
                self.send(self.late_reply + barrier)
                self.removal_fenced = True
            elif self.mode == "slow-frame" and self.action_barrier == b"f":
                self.held_barrier = barrier
                self.hold_until = time.monotonic() + 0.225
            elif self.action_barrier == b"p" and len(self.allocations) == 2:
                self.held_barrier = barrier
                self.hold_until = time.monotonic() + 0.2
            elif self.action_barrier == b"d" or (
                self.action_barrier == b"f" and self.mode != "negative-frame"
            ):
                # Keep ACK and ordering evidence separate, so early select
                # cannot accidentally pass by sharing the same terminal read.
                self.held_barrier = barrier
                self.hold_until = time.monotonic() + 0.025
            else:
                self.send(barrier)
            if (
                self.mode == "outside-frame"
                and self.action_barrier == b"f"
                and self.frames == 1
            ):
                self.hold_until = time.monotonic() + 0.2
                (self.root / "outside_frame").touch()
            self.action_barrier = None
            return

        assert self.action_barrier is None, (
            "second action before its predecessor's barrier"
        )
        assert self.held_barrier is None, "second action before frame barrier"
        self.action_barrier = action
        if action == b"t":
            assert not self.slots and png in self.blobs and b"i" not in fields
            self.allocations.append(self.blobs.index(png))
            self.image_id = str(6 + len(self.allocations)).encode()
            self.slots[1] = png
            self.send(reply(i=self.image_id, I=fields[b"I"]) + b";OK\x1b\\")
        elif action == b"p":
            assert (
                fields[b"i"] == self.image_id
                and fields[b"C"] == b"1"
                and not self.placed
            )
            self.placed = True
            self.send(reply(i=self.image_id, p=fields[b"p"]) + b";OK\x1b\\")
        elif action == b"f":
            assert self.placed and not self.deleted and fields[b"i"] == self.image_id
            assert not self.mode.startswith(("unknown-", "limited-")), (
                "unknown ceiling allowed a frame"
            )
            assert fields[b"X"] == b"1" and png in self.blobs
            self.frames += 1
            if len(self.slots) == 1:
                assert b"r" not in fields, "the second frame must first be allocated"
                slot = 2
            else:
                slot = int(fields[b"r"])
            assert slot == 3 - self.current, "frame upload overwrote active slot"
            self.slots[slot] = png
            self.ready = slot
            if self.mode == "late-frame":
                self.late_reply = (
                    reply(i=self.image_id, r=str(slot).encode()) + b";OK\x1b\\"
                )
            elif self.mode == "negative-frame":
                assert self.frames == 1
                self.send(
                    reply(i=self.image_id, r=str(slot).encode())
                    + b";EINVAL:fixture rejection\x1b\\"
                )
            else:
                self.send(reply(i=self.image_id, r=str(slot).encode()) + b";OK\x1b\\")
            if self.mode == "interrupt-frame":
                assert self.frames == 1
                self.send_input()
        elif action == b"a":
            assert self.mode in (
                "success",
                "slow-frame",
                *RECOVERY_MODES,
                "late-select",
                "outside-frame",
                "native-copy",
            ), "frame selected after rejection or interruption"
            assert fields[b"i"] == self.image_id and fields[b"s"] == b"1"
            assert int(fields[b"c"]) == self.ready and self.ready != self.current
            self.current = self.ready
            self.ready = None
            self.selected_blobs.append(self.blobs.index(self.slots[self.current]))
            # A silent select is accepted after the standalone ordering fence.
        elif action == b"d":
            assert (
                not self.deleted
                and fields[b"i"] == self.image_id
                and fields[b"d"] == b"I"
            )
            self.deleted = True
        else:
            raise AssertionError(f"unexpected KGP action {action!r}")

    def tick(self):
        if self.deleted and not self.removal_fenced:
            assert b"AFTER_INPUT" not in self.stream, (
                "application output preceded removal fence"
            )
        if (
            self.mode in RECOVERY_MODES
            and len(self.allocations) == 1
            and self.deleted
            and not self.removal_fenced
        ):
            assert HIDE_WELCOME not in self.stream, "full erase preceded removal fence"
        if (
            self.mode == "outside-frame"
            and self.frames == 1
            and not self.selected_blobs
            and self.held_barrier is not None
            and self.hold_until is not None
            and time.monotonic() >= self.hold_until
        ):
            assert OUTSIDE_FRAME_UPDATE in self.stream and not self.deleted, (
                "safe app output did not pass the outstanding frame barrier"
            )
        if self.hold_until is not None and time.monotonic() >= self.hold_until:
            self.send(self.held_barrier)
            self.removal_fenced = self.deleted
            self.held_barrier = None
            self.hold_until = None
            if self.mode in RECOVERY_MODES:
                if self.removal_fenced and len(self.allocations) == 1:
                    self.slots.clear()
                    self.ready = None
                    self.current = 1
                    self.placed = self.deleted = self.removal_fenced = False
                elif not self.deleted and len(self.allocations) == 2 and self.placed:
                    self.resumed_place_fenced = True
        if (
            self.mode in RECOVERY_MODES
            and self.selected_blobs == [self.first_changed_blob]
            and not self.hide_requested
        ):
            (self.root / "hide_welcome").touch()
            self.hide_requested = True
        if not self.sent_input and (
            (
                self.mode in ("negative-frame", "late-frame", "late-select")
                and self.removal_fenced
            )
            or (self.mode == "slow-frame" and len(self.selected_blobs) == 2)
            or (self.mode == "header-only" and self.placed)
            or (
                self.mode in ("success", "outside-frame", "native-copy")
                and self.selected_blobs[:3] == [1, 0, 1]
            )
            or (
                self.mode in RECOVERY_MODES
                and self.selected_blobs == [self.first_changed_blob, 0]
            )
        ):
            self.send_input()


def exercise(binary, mode):
    with tempfile.TemporaryDirectory(prefix="ps-owned-playback-") as directory:
        root = Path(directory).resolve()
        cache, key, blobs = create_cache(root, mode)
        child = create_child(root, mode)
        env = os.environ.copy()
        for key_name in (
            "TMUX",
            "TMUX_PANE",
            "STY",
            "SSH_CONNECTION",
            "SSH_TTY",
            "SSH_CLIENT",
        ):
            env.pop(key_name, None)
        env.update(HOME=str(root), TERM_PROGRAM="ghostty")
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 58, 160, 1600, 1160))
        before = termios.tcgetattr(slave)

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        process = None
        peer = Peer(mode, blobs, master, root)
        try:
            process = subprocess.Popen(
                [
                    str(binary),
                    str(cache),
                    key,
                    str(child),
                    str(root / "summary.json"),
                    mode
                    if mode.startswith(("unknown-", "limited-"))
                    or mode in ("native-copy", "header-only")
                    else "known",
                ],
                stdin=slave,
                stdout=slave,
                stderr=slave,
                cwd=root,
                env=env,
                preexec_fn=controlling_terminal,
            )
            started = time.monotonic()
            deadline = started + 8
            while time.monotonic() < deadline:
                data = b""
                if select.select([master], [], [], 0.005)[0]:
                    try:
                        data = os.read(master, 65536)
                    except OSError as error:
                        if error.errno != errno.EIO:
                            raise
                        data = b""
                    peer.accept(data)
                peer.tick()
                if (
                    mode.startswith(("unknown-", "limited-"))
                    and not peer.sent_input
                    and time.monotonic() > started + 0.65
                ):
                    peer.send_input()
                if process.poll() is not None and (
                    b"AFTER_INPUT" in peer.stream or not data
                ):
                    break
            else:
                raise AssertionError(
                    f"{mode} deadline: placed={peer.placed} frames={peer.frames} "
                    f"selected={peer.selected_blobs} deleted={peer.deleted} queries={peer.nonces} "
                    f"tail={bytes(peer.stream[-430:])!r}"
                )
            assert process.returncode == 29, bytes(peer.stream[-1000:])
            admitted = not mode.startswith(("unknown-", "limited-"))
            assert peer.sent_input and peer.placed == peer.deleted == admitted
            if admitted:
                assert peer.stream.index(b"\x1b_Ga=d,") < peer.stream.index(
                    b"AFTER_INPUT"
                )
            else:
                assert not peer.nonces
            assert b"AFTER_INPUT" in peer.stream
            assert (root / "input.bin").read_bytes() == b"GO\n"
            assert termios.tcgetattr(master) == before
            summary = json.loads((root / "summary.json").read_text())
            if not admitted:
                assert summary["diagnostics"] == ["PS_ANIMATION_RATE_UNAVAILABLE"], (
                    summary
                )
            assert summary["query_acknowledged"] == admitted
            hero_presented = admitted and mode != "header-only"
            assert summary["allocation_acknowledged"] == hero_presented
            assert summary["placement_acknowledged"] == hero_presented
            assert summary["removal_barrier_observed"] == hero_presented
            assert summary["title_placements_acknowledged"] == int(
                mode == "header-only"
            )
            if mode == "late-select":
                assert peer.selected_blobs == [1] and peer.frames == 1
                assert summary["frame_updates_acknowledged"] == 0, summary
                assert "PS_GRAPHICS_UNAVAILABLE" in summary["diagnostics"]
            else:
                assert summary["frame_updates_acknowledged"] == len(peer.selected_blobs)
            expected_allocations = (
                []
                if not admitted
                else [2 if mode in ("tier-shrink", "header-only") else 0]
            )
            if mode == "native-copy":
                assert summary["copy_updates_acknowledged"] == 1, summary
                assert (
                    peer.stream.index("盤古 NATIVE COPY".encode())
                    < peer.stream.index(b"\x1b[16X")
                    < peer.stream.index(b"\x1b_Ga=d,")
                    < peer.stream.index(b"AFTER_INPUT")
                )
            if mode in RECOVERY_MODES:
                expected_allocations.append(1)
                assert peer.resumed_place_fenced
                assert peer.selected_blobs == [peer.first_changed_blob, 0], summary
                delete = b"\x1b_Ga=d,"
                assert (
                    peer.stream.index(delete)
                    < peer.stream.index(HIDE_WELCOME)
                    < peer.stream.rindex(b"\x1b_Ga=p,")
                    < peer.stream.rindex(delete)
                    < peer.stream.index(b"AFTER_INPUT")
                )
            assert peer.allocations == expected_allocations, summary
            if mode in ("success", "outside-frame", "native-copy"):
                assert peer.selected_blobs == [1, 0, 1], summary
            elif mode == "slow-frame":
                assert len(peer.selected_blobs) >= 2, summary
            elif mode not in RECOVERY_MODES and mode != "late-select":
                expected_frames = 0 if not hero_presented else 1
                assert peer.frames == expected_frames, summary
                assert not peer.selected_blobs, summary
            print(f"{mode}: passed (scripted PTY peer)")
        finally:
            os.close(master)
            os.close(slave)
            if process is not None and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    modes = (
        "success",
        "unknown-terminal",
        "unknown-host",
        "limited-host",
        "negative-frame",
        "late-frame",
        "late-select",
        "slow-frame",
        "interrupt-frame",
        *RECOVERY_MODES,
        "outside-frame",
        "native-copy",
        "header-only",
    )
    parser.add_argument("--case", action="append", choices=modes)
    args = parser.parse_args()
    for mode in args.case or modes:
        exercise(args.binary.resolve(), mode)


if __name__ == "__main__":
    main()
