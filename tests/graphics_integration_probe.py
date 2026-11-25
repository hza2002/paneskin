#!/usr/bin/env python3
"""Record graphics ownership and terminal state in a fresh, exclusively owned surface."""

import argparse
import base64
import os
from pathlib import Path
import re
import secrets
import select
import signal
import time

from graphics_terminal_probe import (
    DSR,
    DSR_REPLY,
    ESC,
    ST,
    ProbeError,
    Terminal,
    save_report,
    wrap,
)

KGP_START = ESC + b"_G"
MAX_RESPONSE = 4096
MAX_REPLIES = 16
FIXTURE = Path(__file__).parent / "fixtures" / "graphics" / "red.png"
RESET = ESC + b"[?6l" + ESC + b"[r" + ESC + b"[?7h" + ESC + b"[0m"


class UnsupportedProtocol(ProbeError):
    """The terminal explicitly rejected an identifiable request."""


class ProbeInterrupted(BaseException):
    """A termination signal requiring immediate owned terminal cleanup."""


def state_replies(raw):
    """Classify evidence without assigning default values to absent replies."""
    patterns = {
        "origin": rb"\x1b\[\?6;([0-4])\$y",
        "autowrap": rb"\x1b\[\?7;([0-4])\$y",
        "margins": rb"\x1bP([01])\$r[0-9;]{0,32}r\x1b\\",
        "sgr": rb"\x1bP([01])\$r[0-9;:]{0,128}m\x1b\\",
    }
    result = {}
    for name, pattern in patterns.items():
        matches = re.findall(pattern, raw)
        if len(matches) != 1:
            result[name] = "inconclusive"
        elif matches[0] == b"0":
            result[name] = "unsupported"
        else:
            result[name] = "observed"
    return result


def b64(data):
    return base64.b64encode(data).decode("ascii")


def packet(controls, payload=b""):
    return (
        KGP_START + controls.encode("ascii") + (b";" + payload if payload else b"") + ST
    )


def parse_replies(data):
    """Only well-formed, non-duplicate ID fields can supply ownership evidence."""
    replies = []
    offset = 0
    while (start := data.find(KGP_START, offset)) != -1:
        end = data.find(ST, start + len(KGP_START))
        if end == -1 or len(replies) == MAX_REPLIES:
            raise ProbeError("incomplete or excessive KGP replies")
        header, separator, message = data[start + len(KGP_START) : end].partition(b";")
        if not separator or not re.fullmatch(rb"[ -~]{1,256}", message):
            raise ProbeError("malformed KGP reply message")
        fields = {}
        for item in header.split(b","):
            key, equals, value = item.partition(b"=")
            if not equals or key not in (b"i", b"I", b"p", b"r") or key in fields:
                raise ProbeError("invalid or duplicate KGP reply field")
            if (
                not re.fullmatch(rb"[0-9]{1,10}", value)
                or not 1 <= int(value) <= 0xFFFFFFFF
            ):
                raise ProbeError("invalid KGP reply ID")
            fields[key] = int(value)
        replies.append(
            {
                "ids": {key.decode("ascii"): value for key, value in fields.items()},
                "message": message.decode("ascii"),
                "ok": message == b"OK",
            }
        )
        offset = end + len(ST)
    return replies


def collect_cursor(buffer, read, deadline):
    """Return the raw prefix through the cursor reply, retaining any suffix."""
    while True:
        match = DSR_REPLY.search(buffer)
        if match:
            row, column = int(match[1]), int(match[2])
            if row == 0 or column == 0:
                raise ProbeError("invalid zero cursor coordinate")
            end = match.end()
            prefix = bytes(buffer[:end])
            del buffer[:end]
            return (row, column), prefix
        part = read(deadline)
        if len(buffer) + len(part) > MAX_RESPONSE:
            buffer.extend(part[: MAX_RESPONSE - len(buffer)])
            raise ProbeError("terminal reply exceeds bounds")
        if not part:
            raise ProbeError("terminal input closed")
        buffer.extend(part)


def read_terminal(deadline):
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([0], [], [], remaining)[0]:
            raise ProbeError("terminal cursor reply deadline exceeded")
        try:
            return os.read(0, 1024)
        except BlockingIOError:
            continue


class WireTerminal(Terminal):
    def __init__(self, transport, report):
        super().__init__(transport, ())
        self.report = report
        self.used_nonces = set()

    def enter(self):
        super().enter()
        if self.transport == "tmux":
            baseline = ESC + b"[?1049h" + RESET + ESC + b"[2J" + ESC + b"[H"
            self.exchange("outer_baseline", baseline)

    def nonce(self):
        while True:
            nonce = secrets.randbelow(0x7FFFFFFF) + 0x80000000
            if nonce not in self.owned and nonce not in self.used_nonces:
                self.used_nonces.add(nonce)
                return nonce

    def exchange(self, name, data, *, tagged=False):
        # tmux invalidates its outer terminal state after each passthrough.
        # Setup, action and observation must therefore share one envelope.
        tag = self.nonce() if tagged else None
        request = data
        if tag is not None:
            request += packet(f"a=q,i={tag},t=d,f=24,s=1,v=1", b"AAAA")
        request = wrap(request + DSR, self.transport)
        record = {
            "name": name,
            "request_base64": b64(request),
            "response_base64": "",
            "query_id": tag,
            "replies": [],
        }
        self.report["exchanges"].append(record)
        try:
            self.write(request)
            cursor, raw = collect_cursor(
                self.buffer, read_terminal, time.monotonic() + 1.0
            )
        except BaseException:
            record["response_base64"] = b64(self.buffer)
            raise
        record["response_base64"] = b64(raw)
        record["cursor"] = list(cursor)
        replies = parse_replies(raw)
        record["replies"] = replies
        matching_query = [r for r in replies if r["ids"] == {"i": tag}]
        record["tagged_query_ok"] = (
            tag is not None and len(matching_query) == 1 and matching_query[0]["ok"]
        )
        return record

    def graphics(self, name, controls, payload=b"", *, prefix=b"", suffix=b""):
        return self.exchange(
            name,
            prefix + packet(controls, payload) + suffix,
            tagged=True,
        )

    def allocate(self, number, payload):
        self.report["allocation_pending"] = number
        record = self.graphics(
            "assigned_upload", f"a=t,I={number},t=d,f=100,q=0", payload
        )
        candidates = [r for r in record["replies"] if r["ids"].get("I") == number]
        if (
            len(candidates) == 1
            and not candidates[0]["ok"]
            and candidates[0]["ids"] == {"I": number}
        ):
            self.report["allocation_pending"] = None
            raise UnsupportedProtocol("terminal declined image-number allocation")
        if (
            len(candidates) != 1
            or not candidates[0]["ok"]
            or set(candidates[0]["ids"]) != {"i", "I"}
        ):
            raise ProbeError(
                "cannot establish allocation ownership from terminal reply"
            )
        image = candidates[0]["ids"]["i"]
        if image in self.owned or image in self.used_nonces:
            raise ProbeError("terminal-assigned ID is not distinct")
        self.owned.add(image)
        self.report["allocated_ids"].append(image)
        self.report["allocation_pending"] = None
        require_action(record, image, positive=True, number=number)
        return image

    def tagged_probe(self):
        # An RGB query does not retain an image.
        before = self.exchange("tagged_query", b"", tagged=True)
        replies = before["replies"]
        if (
            len(replies) == 1
            and replies[0]["ids"] == {"i": before["query_id"]}
            and not replies[0]["ok"]
        ):
            raise UnsupportedProtocol("terminal declined the tagged query")
        require_action(before)

    def assigned_observations(self):
        with FIXTURE.open("rb") as source:
            image = source.read(3073)
        if not image.startswith(b"\x89PNG\r\n\x1a\n") or len(image) > 3072:
            raise ProbeError("expected a tiny single-packet PNG fixture")
        png = base64.b64encode(image)
        number = self.nonce()
        first = self.allocate(number, png)
        second = self.allocate(number, png)
        placement = self.nonce()
        place = f"a=p,i={first},p={placement},c=1,r=1,C=1,q=0"
        record = self.graphics("place", place)
        require_action(record, first, positive=True, placement=placement)
        for name, controls, payload in (
            ("append_frame", f"a=f,t=d,f=100,i={first},X=1,q=0", png),
            ("replace_frame", f"a=f,t=d,f=100,i={first},r=2,X=1,q=0", png),
            ("select_frame", f"a=a,i={first},s=1,c=2,q=0", b""),
        ):
            require_action(
                self.graphics(name, controls, payload),
                first,
                positive=name != "select_frame",
                frame=2 if name != "select_frame" else None,
            )
        self.cursor_observations(first, placement, place)
        for image in (first, second):
            require_action(self.graphics("delete", f"a=d,d=I,i={image},q=0"), image)

    def cursor_observations(self, image, placement, place):
        size = os.get_terminal_size(0)
        if size.columns < 12 or size.lines < 12:
            raise ProbeError("cursor fixture requires at least 12x12 cells")

        def cup(row, column):
            return ESC + f"[{row};{column}H".encode()

        margin = ESC + f"[2;{size.lines - 2}r".encode()
        last_column = cup(8, size.columns)
        checks = self.report["cursor_checks"]

        def check(name, before, after, expected=None):
            checks.append(
                {
                    "name": name,
                    "before": before,
                    "after": after,
                    "expected": expected,
                    "passed": before == after
                    and (expected is None or before == expected),
                }
            )

        def observe_cursor(name, setup):
            return self.exchange(name, setup)["cursor"]

        def observe_placement(prefix=b"", suffix=b""):
            result = self.graphics(
                "cursor_placement", place, prefix=prefix, suffix=suffix
            )
            require_action(result, image, positive=True, placement=placement)
            return result["cursor"]

        # Each comparison establishes identical state independently. No outer
        # state is assumed to survive between tmux passthrough envelopes.
        setup = RESET + cup(3, 7)
        before = observe_cursor("current_cursor_before", setup)
        check("current_cursor", before, observe_placement(prefix=setup), [3, 7])
        setup = RESET + cup(2, 5) + ESC + b"7" + cup(4, 9)
        restore = ESC + b"8"
        before = observe_cursor("application_saved_cursor_control", setup + restore)
        restored = observe_placement(prefix=setup, suffix=restore)
        check("application_saved_cursor", before, restored, [2, 5])
        setup = RESET + last_column + b"A"
        control = observe_cursor("pending_wrap_control", setup + b"B")
        # A cursor query in between could perturb pending wrap on some terminals.
        check(
            "pending_wrap",
            control,
            observe_placement(prefix=setup, suffix=b"B"),
            [9, 2],
        )
        setup = RESET + margin + ESC + b"[?6h" + cup(3, 4)
        before = observe_cursor("origin_and_margins", setup)
        # CPR coordinate conventions in origin mode vary. This case observes
        # only relative preservation. Independent CUP/wrap points are above.
        check("origin_and_margins", before, observe_placement(prefix=setup))

    def alternate_observations(self):
        if self.transport != "direct":
            return "not_applicable"
        state = ESC + b"[2;9r" + ESC + b"[?6h" + ESC + b"[?7l" + ESC + b"[31;1m"
        queries = (
            ESC + b"[?6$p" + ESC + b"[?7$p" + ESC + b"P$qr" + ST + ESC + b"P$qm" + ST
        )
        states = {}
        for name, setup in (
            ("before_alternate_reenter", RESET + state),
            ("after_alternate_reenter", ESC + b"[?1049l" + ESC + b"[?1049h"),
        ):
            record = self.exchange(name, setup + queries)
            replies = state_replies(base64.b64decode(record["response_base64"]))
            record["state_replies"] = replies
            states[name] = replies
        summary = {
            status for snapshot in states.values() for status in snapshot.values()
        }
        if "inconclusive" in summary:
            return "inconclusive"
        if "unsupported" in summary:
            return "unsupported"
        return "passed"

    def probe(self):
        for name, run in (
            ("tagged_query", self.tagged_probe),
            ("alternate_state", self.alternate_observations),
            ("assigned_graphics", self.assigned_observations),
        ):
            try:
                status = run() or "passed"
            except (OSError, ProbeError) as error:
                self.report["errors"].append(f"{name}: {error}"[:512])
                if (
                    name == "assigned_graphics"
                    and self.report["allocation_pending"] is not None
                ):
                    self.report["errors"].append(
                        "allocation ownership unknown; only acknowledged IDs can be deleted"
                    )
                status = (
                    "unsupported_protocol"
                    if isinstance(error, UnsupportedProtocol)
                    else "failed"
                )
            self.report["cases"][name] = status

    def cleanup(self):
        try:
            for image in sorted(self.owned):
                request = wrap(packet(f"a=d,d=I,i={image},q=2"), self.transport)
                entry = {
                    "image_id": image,
                    "request_base64": b64(request),
                    "sent": False,
                }
                self.report["cleanup"].append(entry)
                try:
                    self.write(request, timeout=0.2)
                    entry["sent"] = True
                except (OSError, ProbeError) as error:
                    self.report["errors"].append(
                        f"owned cleanup {image}: {error}"[:256]
                    )
        finally:
            try:
                self.write(wrap(RESET + ESC + b"[?1049l", self.transport), timeout=0.2)
            finally:
                self.restore()


def require_action(
    record, image=None, *, positive=False, placement=None, number=None, frame=None
):
    other = [r for r in record["replies"] if r["ids"] != {"i": record["query_id"]}]
    record["action_positive_ack"] = False
    if not record["tagged_query_ok"]:
        raise ProbeError("tagged query did not return one matching positive reply")
    for reply in other:
        ids = reply["ids"]
        if (
            image is None
            or ids.get("i") != image
            or ids.get("p") != placement
            or ids.get("I") != number
            or ids.get("r") != frame
            or not reply["ok"]
        ):
            raise ProbeError("unmatched or rejected graphics reply")
    if len(other) > 1 or (positive and len(other) != 1):
        raise ProbeError("missing or duplicate action acknowledgment")
    record["action_positive_ack"] = len(other) == 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--transport", choices=("direct", "tmux"), required=True)
    parser.add_argument("--result", type=Path, required=True)
    args = parser.parse_args()
    if os.environ.get("PANESKIN_OWNED_TERMINAL_PROBE") != "1" or not all(
        os.isatty(fd) for fd in (0, 1)
    ):
        parser.error(
            "requires a fresh, owned terminal and PANESKIN_OWNED_TERMINAL_PROBE=1"
        )
    if args.result.exists() or args.result.is_symlink():
        parser.error("result path must not exist")
    report = {
        "schema_version": 1,
        "scope": "owned terminal protocol evidence",
        "transport": args.transport,
        "status": "failed",
        "screen_present_verified": False,
        "cursor_scope": "single_transport_envelope",
        "restoration_ok": False,
        "failure_kind": None,
        "allocated_ids": [],
        "allocation_pending": None,
        "cases": {},
        "exchanges": [],
        "cursor_checks": [],
        "cleanup": [],
        "errors": [],
    }
    terminal = None

    def alarm(_signum, _frame):
        raise ProbeInterrupted("overall probe deadline exceeded")

    def interrupted(signum, _frame):
        raise ProbeInterrupted(signal.Signals(signum).name)

    handlers = {
        signal.SIGALRM: signal.signal(signal.SIGALRM, alarm),
        signal.SIGTERM: signal.signal(signal.SIGTERM, interrupted),
        signal.SIGHUP: signal.signal(signal.SIGHUP, interrupted),
    }
    signal.alarm(30)
    try:
        terminal = WireTerminal(args.transport, report)
        terminal.enter()
        terminal.probe()
        if not all(check["passed"] for check in report["cursor_checks"]):
            raise ProbeError("cursor preservation check failed")
    except (Exception, KeyboardInterrupt, ProbeInterrupted) as error:
        report["errors"].append(f"{type(error).__name__}: {error}"[:512])
        if report["allocation_pending"] is not None:
            report["errors"].append(
                "allocation ownership unknown; only acknowledged IDs can be deleted"
            )
    finally:
        signal.alarm(0)
        for signum in (signal.SIGTERM, signal.SIGHUP):
            signal.signal(signum, signal.SIG_IGN)
        try:
            if terminal is not None:
                errors_before_cleanup = len(report["errors"])
                terminal.cleanup()
                report["restoration_ok"] = (
                    len(report["errors"]) == errors_before_cleanup
                )
        except (Exception, KeyboardInterrupt) as error:
            report["errors"].append(
                f"restore failed: {type(error).__name__}: {error}"[:256]
            )
        finally:
            statuses = list(report["cases"].values())
            if (
                report["restoration_ok"]
                and report["allocation_pending"] is None
                and "unsupported_protocol" in statuses
                and "failed" not in statuses
                and len(statuses) == 3
                and all(check["passed"] for check in report["cursor_checks"])
            ):
                report["failure_kind"] = "unsupported_protocol"
            report["status"] = (
                "failed"
                if report["errors"] or not statuses
                else "passed"
                if all(status in ("passed", "not_applicable") for status in statuses)
                else "inconclusive"
            )
            try:
                save_report(args.result, report)
            finally:
                for signum, previous in handlers.items():
                    signal.signal(signum, previous)
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
