#!/usr/bin/env python3
"""Developer probe for an explicitly owned, newly created terminal surface."""

import argparse
import base64
import binascii
import fcntl
import json
import os
from pathlib import Path
import re
import select
import signal
import termios
import time
import tty

ESC = b"\x1b"
ST = ESC + b"\\"
DSR = ESC + b"[6n"
DSR_REPLY = re.compile(rb"\x1b\[\??([0-9]{1,5});([0-9]{1,5})R")
KGP_REPLY = re.compile(rb"\x1b_G([^\x1b]*)\x1b\\")
MAX_FIXTURE = 4 * 1024 * 1024
MAX_COMMAND = 512 * 1024
MAX_RESPONSE = 64 * 1024
MAX_RESULT = 256 * 1024


class ProbeError(Exception):
    pass


def unwrap(data, transport):
    if transport == "direct":
        return data
    prefix = ESC + b"Ptmux;"
    if not data.startswith(prefix) or not data.endswith(ST):
        raise ProbeError("tmux command must be one complete passthrough envelope")
    source = data[len(prefix) : -len(ST)]
    result = bytearray()
    offset = 0
    while offset < len(source):
        byte = source[offset]
        result.append(byte)
        offset += 1
        if byte == 0x1B:
            if offset >= len(source) or source[offset] != 0x1B:
                raise ProbeError("tmux envelope contains an unescaped ESC")
            offset += 1
    return bytes(result)


def wrap(data, transport):
    if transport == "direct":
        return data
    return ESC + b"Ptmux;" + data.replace(ESC, ESC + ESC) + ST


def validate_command(command, transport, owned):
    if (
        not isinstance(command, dict)
        or not isinstance(command.get("name"), str)
        or not 1 <= len(command["name"]) <= 128
    ):
        raise ProbeError("command requires a name")
    try:
        data = base64.b64decode(command["bytes_base64"], validate=True)
    except (KeyError, ValueError, TypeError, binascii.Error) as error:
        raise ProbeError("invalid command base64") from error
    if not data or len(data) > MAX_COMMAND:
        raise ProbeError("command exceeds byte limit")
    if not isinstance(command.get("expect_reply"), bool):
        raise ProbeError("command requires expect_reply boolean")
    if command.get("image_id") not in owned:
        raise ProbeError("command metadata references an unowned image")
    raw = unwrap(data, transport)
    offset = 0
    while offset < len(raw):
        if not raw.startswith(ESC + b"_G", offset):
            raise ProbeError("fixture commands may contain only KGP packets")
        end = raw.find(ST, offset + 3)
        if end < 0:
            raise ProbeError("incomplete KGP packet")
        content = raw[offset + 3 : end]
        header, separator, payload = content.partition(b";")
        if not re.fullmatch(rb"[A-Za-z0-9=,\-]+", header):
            raise ProbeError("invalid KGP header")
        if separator and not re.fullmatch(rb"[A-Za-z0-9+/=]*", payload):
            raise ProbeError("invalid KGP payload")
        try:
            fields = dict(field.split(b"=", 1) for field in header.split(b","))
        except ValueError as error:
            raise ProbeError("invalid KGP field") from error
        if b"I" in fields:
            raise ProbeError("fixture requires explicit private image IDs")
        if b"i" in fields:
            try:
                image_id = int(fields[b"i"])
            except ValueError as error:
                raise ProbeError("invalid image ID") from error
            if image_id not in owned or image_id != command["image_id"]:
                raise ProbeError("packet references an unowned image")
        if fields.get(b"a") == b"d" and (
            fields.get(b"d") not in (b"i", b"I", b"f", b"F") or b"i" not in fields
        ):
            raise ProbeError("global or unowned image deletion is forbidden")
        offset = end + len(ST)
    return {**command, "data": data}


def load_fixture(path):
    with path.open("rb") as source:
        data = source.read(MAX_FIXTURE + 1)
    if len(data) > MAX_FIXTURE:
        raise ProbeError("fixture exceeds size limit")
    fixture = json.loads(data)
    transport = fixture.get("transport")
    if transport not in ("direct", "tmux"):
        raise ProbeError("unsupported transport")
    ids = fixture.get("image_ids")
    if (
        not isinstance(ids, list)
        or not 1 <= len(ids) <= 16
        or any(type(value) is not int or not 1 <= value <= 0xFFFFFFFF for value in ids)
        or len(set(ids)) != len(ids)
    ):
        raise ProbeError("invalid private image IDs")
    entries = fixture.get("commands", []) + fixture.get("cleanup_commands", [])
    if not isinstance(entries, list) or not 1 <= len(entries) <= 64:
        raise ProbeError("fixture needs 1..64 commands")
    commands = [validate_command(command, transport, set(ids)) for command in entries]
    names = [command["name"] for command in commands]
    if len(set(names)) != len(names):
        raise ProbeError("duplicate command names")
    cursor = fixture.get("cursor_placement")
    if cursor is not None and cursor not in names:
        raise ProbeError("unknown cursor placement command")
    # Extra cleanup_commands are cleanup-only even without the per-entry marker.
    body_count = len(fixture.get("commands", []))
    for command in commands[body_count:]:
        command["cleanup"] = True
    if cursor is not None:
        target = commands[names.index(cursor)]
        raw = unwrap(target["data"], transport)
        if (
            target.get("cleanup")
            or not raw.startswith(ESC + b"_Ga=p,")
            or b",C=1" not in raw
        ):
            raise ProbeError("cursor check requires a current-cursor C=1 placement")
    return transport, ids, commands, cursor


class Terminal:
    def __init__(self, transport, owned):
        self.transport = transport
        self.owned = set(owned)
        self.buffer = bytearray()
        self.original = termios.tcgetattr(0)
        self.flags = {fd: fcntl.fcntl(fd, fcntl.F_GETFL) for fd in (0, 1)}

    def enter(self):
        tty.setraw(0, when=termios.TCSANOW)
        for fd in (0, 1):
            os.set_blocking(fd, False)
        self.write(
            ESC
            + b"[?1049h"
            + ESC
            + b"[?6l"
            + ESC
            + b"[r"
            + ESC
            + b"[?7h"
            + ESC
            + b"[2J"
            + ESC
            + b"[H"
        )

    def write(self, data, timeout=1.0):
        deadline = time.monotonic() + timeout
        offset = 0
        while offset < len(data):
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([], [1], [], remaining)[1]:
                raise ProbeError("terminal output deadline exceeded")
            try:
                offset += os.write(1, data[offset : offset + 4096])
            except BlockingIOError:
                continue

    def barrier(self, timeout=1.0):
        # tmux answers a plain DSR itself. Query the same outer parser that
        # consumes passthrough KGP so this barrier cannot overtake the upload.
        self.write(wrap(DSR, self.transport))
        deadline = time.monotonic() + timeout
        while True:
            match = DSR_REPLY.search(self.buffer)
            if match:
                # re.Match retains its bytearray subject. Capture values before
                # consuming it, or groups can become empty or read the next reply.
                cursor = (int(match[1]), int(match[2]))
                prior = bytes(self.buffer[: match.start()])
                del self.buffer[: match.end()]
                replies = []
                for reply in KGP_REPLY.finditer(prior):
                    header, _, message = reply[1].partition(b";")
                    fields = dict(
                        field.split(b"=", 1)
                        for field in header.split(b",")
                        if b"=" in field
                    )
                    try:
                        image_id = int(fields.get(b"i", b"0"))
                    except ValueError as error:
                        raise ProbeError("invalid response image ID") from error
                    if image_id not in self.owned:
                        raise ProbeError("response belongs to an unowned image")
                    replies.append(
                        {
                            "image_id": image_id,
                            "message": message.decode("ascii", "replace")[:256],
                            "ok": message == b"OK",
                        }
                    )
                    if len(replies) > 64:
                        raise ProbeError("too many terminal replies")
                return cursor, replies
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([0], [], [], remaining)[0]:
                raise ProbeError("terminal cursor response deadline exceeded")
            try:
                data = os.read(0, 4096)
            except BlockingIOError:
                continue
            if not data:
                raise ProbeError("terminal input closed")
            self.buffer.extend(data)
            if len(self.buffer) > MAX_RESPONSE:
                raise ProbeError("terminal response exceeds limit")

    def command(self, command, suffix=b""):
        self.write(command["data"] + suffix)
        cursor, replies = self.barrier()
        failures = [reply for reply in replies if not reply["ok"]]
        if failures:
            raise ProbeError("KGP action rejected: " + failures[0]["message"])
        if command["expect_reply"] and not any(
            reply["image_id"] == command["image_id"] and reply["ok"]
            for reply in replies
        ):
            raise ProbeError("expected owned KGP acknowledgment was absent")
        return {
            "name": command["name"],
            "cursor": list(cursor),
            "replies": replies,
            "verified_by": "owned_reply"
            if command["expect_reply"]
            else "cursor_barrier_no_error",
            "status": "passed",
        }

    def cursor_checks(self, placement):
        if self.transport == "tmux":
            raise ProbeError(
                "legacy cursor checks cannot validate tmux passthrough boundaries; "
                "use graphics_review_bundle.py prepare --integration"
            )
        size = os.get_terminal_size(0)
        if size.columns < 12 or size.lines < 12:
            raise ProbeError("cursor fixture requires at least 12x12 cells")
        checks = []
        self.write(ESC + b"[?6l" + ESC + b"[r" + ESC + b"[3;7H")
        before, _ = self.barrier()
        after = self.command(placement)["cursor"]
        checks.append(
            {
                "name": "current_cursor",
                "before": list(before),
                "after": after,
                "passed": list(before) == after == [3, 7],
            }
        )
        self.write(ESC + b"[2;5H" + ESC + b"7" + ESC + b"[4;9H")
        self.command(placement)
        self.write(ESC + b"8")
        restored, _ = self.barrier()
        checks.append(
            {
                "name": "application_saved_cursor",
                "expected": [2, 5],
                "after": list(restored),
                "passed": restored == (2, 5),
            }
        )
        last_column = ESC + f"[8;{size.columns}H".encode()
        self.write(ESC + b"[?7h" + last_column + b"AB")
        control, _ = self.barrier()
        self.write(last_column + b"A")
        after = self.command(placement, suffix=b"B")["cursor"]
        checks.append(
            {
                "name": "pending_wrap",
                "control": list(control),
                "after": after,
                "passed": list(control) == after == [9, 2],
            }
        )
        self.write(
            ESC + f"[2;{size.lines - 2}r".encode() + ESC + b"[?6h" + ESC + b"[3;4H"
        )
        before, _ = self.barrier()
        after = self.command(placement)["cursor"]
        checks.append(
            {
                "name": "origin_and_margins",
                "before": list(before),
                "after": after,
                "passed": list(before) == after,
            }
        )
        self.write(ESC + b"[?6l" + ESC + b"[r")
        return checks

    def restore(self):
        # A failed protocol reset or termios operation must not skip restoring
        # either descriptor's original blocking flags. Re-raise after all attempts.
        actions = [
            lambda: self.write(
                ESC + b"[?6l" + ESC + b"[r" + ESC + b"[?1049l", timeout=0.2
            ),
            lambda: termios.tcsetattr(0, termios.TCSANOW, self.original),
        ]
        actions.extend(
            lambda fd=fd, flags=flags: fcntl.fcntl(fd, fcntl.F_SETFL, flags)
            for fd, flags in self.flags.items()
        )
        first_error = None
        for action in actions:
            try:
                action()
            except BaseException as error:
                if first_error is None:
                    first_error = error
        if first_error is not None:
            raise first_error


def cleanup_terminal(terminal, cleanup, report):
    try:
        cleanup_deadline = time.monotonic() + 3.0
        for command in cleanup:
            if time.monotonic() >= cleanup_deadline:
                report["errors"].append("cleanup deadline exceeded")
                report["status"] = "failed"
                break
            try:
                report["cleanup"].append(terminal.command(command))
            except Exception as error:
                report["cleanup"].append(
                    {
                        "name": command["name"],
                        "status": "failed",
                        "error": str(error)[:256],
                    }
                )
                report["status"] = "failed"
        # Only these IDs were allocated in this exclusively owned fixture.
        for image_id in terminal.owned:
            if time.monotonic() >= cleanup_deadline:
                report["status"] = "failed"
                break
            try:
                terminal.write(
                    wrap(
                        ESC + f"_Ga=d,d=I,i={image_id},q=2".encode() + ST,
                        terminal.transport,
                    ),
                    timeout=0.2,
                )
            except Exception as error:
                report["errors"].append("owned image cleanup: " + str(error)[:256])
                report["status"] = "failed"
    except BaseException:
        report["status"] = "failed"
        report["errors"].append("cleanup interrupted")
        raise
    finally:
        try:
            terminal.restore()
        except Exception as error:
            report["errors"].append("terminal restore: " + str(error)[:256])
            report["status"] = "failed"
        except BaseException:
            report["errors"].append("terminal restore interrupted")
            report["status"] = "failed"
            raise


def save_report(path, report):
    encoded = json.dumps(report, ensure_ascii=True, indent=2).encode() + b"\n"
    if len(encoded) > MAX_RESULT:
        report["status"] = "failed"
        encoded = b'{"schema_version":1,"status":"failed","errors":["result limit exceeded"]}\n'
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as output:
        output.write(encoded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--result", type=Path, required=True)
    args = parser.parse_args()
    if (
        os.environ.get("PANESKIN_OWNED_TERMINAL_PROBE") != "1"
        or not os.isatty(0)
        or not os.isatty(1)
    ):
        parser.error(
            "requires a separately created owned terminal and PANESKIN_OWNED_TERMINAL_PROBE=1"
        )
    report = {
        "schema_version": 1,
        "status": "failed",
        "screen_present_verified": False,
        "commands": [],
        "cursor_checks": [],
        "cleanup": [],
        "errors": [],
    }
    terminal = None
    cleanup = []

    def alarm(_signal, _frame):
        raise ProbeError("overall probe deadline exceeded")

    signal.signal(signal.SIGALRM, alarm)
    signal.alarm(30)
    try:
        transport, ids, commands, cursor_name = load_fixture(args.fixture)
        report["transport"] = transport
        report["image_ids"] = ids
        terminal = Terminal(transport, ids)
        terminal.enter()
        cleanup = [command for command in commands if command.get("cleanup")]
        for command in commands:
            if not command.get("cleanup"):
                try:
                    report["commands"].append(terminal.command(command))
                except (ProbeError, OSError) as error:
                    report["commands"].append(
                        {
                            "name": command["name"],
                            "status": "failed",
                            "error": str(error)[:256],
                        }
                    )
                    raise
        if cursor_name is not None:
            placement = next(
                command for command in commands if command["name"] == cursor_name
            )
            report["cursor_checks"] = terminal.cursor_checks(placement)
            if not all(case["passed"] for case in report["cursor_checks"]):
                raise ProbeError("cursor preservation check failed")
        report["status"] = "passed"
    except Exception as error:
        report["errors"].append(type(error).__name__ + ": " + str(error)[:512])
    except BaseException:
        report["status"] = "failed"
        report["errors"].append("probe interrupted")
        raise
    finally:
        signal.alarm(0)
        try:
            if terminal is not None:
                cleanup_terminal(terminal, cleanup, report)
        finally:
            # Unexpected cleanup errors must not erase the observed outcome.
            save_report(args.result, report)
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
