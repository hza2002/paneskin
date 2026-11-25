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

from owned_preview_smoke import ROOT, TOKEN


def create_cache(root):
    manifest = json.loads((ROOT / "tests/fixtures/assets/valid.json").read_text())
    original = manifest["clips"][0]
    manifest["clips"] = [
        {
            **original,
            "id": name,
            "native_fps": {"num": 10, "den": 1},
            "durations_us": [100_000] * len(indices),
            "variants": [{**original["variants"][0], "frame_blob_indices": indices}],
        }
        for name, indices in (("intro", [0, 1, 1, 1, 1]), ("idle", [0, 0, 0, 1, 1, 1]))
    ]
    encoded = json.dumps(manifest, separators=(",", ":")).encode()
    artifact = hashlib.sha256(encoded).hexdigest()
    cache = root / "cache"
    obj = cache / "objects" / artifact
    obj.mkdir(parents=True)
    (cache / "refs").mkdir()
    (cache / "catalog.lock").touch()
    (obj / "lease.lock").touch()
    (obj / "manifest.json").write_bytes(encoded)
    pack = (ROOT / "tests/fixtures/cache/frames.bin").read_bytes()
    (obj / "frames.bin").write_bytes(pack)
    key = manifest["build_key"]
    (cache / "refs" / f"{key}.json").write_text(json.dumps({"artifact_id": artifact}))
    blobs = [
        pack[blob["offset"] : blob["offset"] + blob["length"]]
        for blob in manifest["blobs"]
    ]
    return cache, key, blobs


def create_child(root):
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
    child = root / "child"
    child.write_text(
        f"#!{sys.executable}\n"
        "import os,pathlib,signal,tty\n"
        "signal.alarm(10)\ntty.setraw(0)\n"
        "os.write(1,pathlib.Path('startup.bin').read_bytes())\n"
        "data=bytearray()\n"
        "while b'GO\\n' not in data: data.extend(os.read(0,4096))\n"
        "pathlib.Path('input.bin').write_bytes(data)\n"
        "os.write(1,b'AFTER_INPUT')\nraise SystemExit(29)\n"
    )
    child.chmod(0o700)
    return child


def reply(**fields):
    return b"\x1b_G" + b",".join(k.encode() + b"=" + v for k, v in fields.items())


class Peer:
    def __init__(self, mode, blobs, master):
        self.mode = mode
        self.blobs = blobs
        self.master = master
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
        self.removal_fenced = False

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
            assert nonce not in self.nonces and nonce != b"7"
            self.nonces.add(nonce)
            barrier = reply(i=nonce) + b";OK\x1b\\"
            if self.action_barrier == b"d" or (
                self.action_barrier == b"f" and self.mode != "negative-frame"
            ):
                # Keep ACK and ordering evidence separate, so early select
                # cannot accidentally pass by sharing the same terminal read.
                self.held_barrier = barrier
                self.hold_until = time.monotonic() + 0.025
            else:
                self.send(barrier)
            self.action_barrier = None
            return

        assert self.action_barrier is None, (
            "second action before its predecessor's barrier"
        )
        assert self.held_barrier is None, "second action before frame barrier"
        self.action_barrier = action
        if action == b"t":
            assert not self.slots and png == self.blobs[0] and b"i" not in fields
            self.slots[1] = png
            self.send(reply(i=b"7", I=fields[b"I"]) + b";OK\x1b\\")
        elif action == b"p":
            assert fields[b"i"] == b"7" and fields[b"C"] == b"1" and not self.placed
            self.placed = True
            self.send(reply(i=b"7", p=fields[b"p"]) + b";OK\x1b\\")
        elif action == b"f":
            assert self.placed and not self.deleted and fields[b"i"] == b"7"
            assert not self.mode.startswith("unknown-"), (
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
            if self.mode == "negative-frame":
                assert self.frames == 1
                self.send(
                    reply(i=b"7", r=str(slot).encode())
                    + b";EINVAL:fixture rejection\x1b\\"
                )
            else:
                self.send(reply(i=b"7", r=str(slot).encode()) + b";OK\x1b\\")
            if self.mode == "interrupt-frame":
                assert self.frames == 1
                self.send_input()
        elif action == b"a":
            assert self.mode == "success", (
                "frame selected after rejection or interruption"
            )
            assert fields[b"i"] == b"7" and fields[b"s"] == b"1"
            assert int(fields[b"c"]) == self.ready and self.ready != self.current
            self.current = self.ready
            self.ready = None
            self.selected_blobs.append(self.blobs.index(self.slots[self.current]))
            # A silent select is accepted after the standalone ordering fence.
        elif action == b"d":
            assert not self.deleted and fields[b"i"] == b"7" and fields[b"d"] == b"I"
            self.deleted = True
        else:
            raise AssertionError(f"unexpected KGP action {action!r}")

    def tick(self):
        if self.deleted and not self.removal_fenced:
            assert b"AFTER_INPUT" not in self.stream, (
                "application output preceded removal fence"
            )
        if self.hold_until is not None and time.monotonic() >= self.hold_until:
            self.send(self.held_barrier)
            self.removal_fenced = self.deleted
            self.held_barrier = None
            self.hold_until = None
        if not self.sent_input and (
            (self.mode == "negative-frame" and self.removal_fenced)
            or (self.mode == "success" and self.selected_blobs[:3] == [1, 0, 1])
        ):
            self.send_input()


def exercise(binary, mode):
    with tempfile.TemporaryDirectory(prefix="ps-owned-playback-") as directory:
        root = Path(directory).resolve()
        cache, key, blobs = create_cache(root)
        child = create_child(root)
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
        peer = Peer(mode, blobs, master)
        try:
            process = subprocess.Popen(
                [
                    str(binary),
                    str(cache),
                    key,
                    str(child),
                    str(root / "summary.json"),
                    mode if mode.startswith("unknown-") else "known",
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
                    mode.startswith("unknown-")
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
            admitted = not mode.startswith("unknown-")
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
            assert summary["query_acknowledged"] == admitted
            assert summary["allocation_acknowledged"] == admitted
            assert summary["placement_acknowledged"] == admitted
            assert summary["removal_barrier_observed"] == admitted
            assert summary["frame_updates_acknowledged"] == len(peer.selected_blobs)
            if mode == "success":
                assert peer.selected_blobs == [1, 0, 1], summary
            else:
                assert peer.frames == (0 if mode.startswith("unknown-") else 1), summary
                assert not peer.selected_blobs, summary
            print(f"{mode}: passed (scripted PTY peer)")
        finally:
            if process is not None and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=2)
            os.close(master)
            os.close(slave)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    for mode in (
        "success",
        "unknown-terminal",
        "unknown-host",
        "negative-frame",
        "interrupt-frame",
    ):
        exercise(args.binary.resolve(), mode)


if __name__ == "__main__":
    main()
