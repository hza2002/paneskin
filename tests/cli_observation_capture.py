#!/usr/bin/env python3
"""User-run output capture in a new, explicitly owned real terminal.

Application output can contain personal information. Artifacts remain private and
must be reviewed and sanitized before entering the repository. Input, including
terminal replies, is forwarded but never recorded. No synthetic reply is sent.
"""

import argparse
import base64
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import time
import tty

MAX_SECONDS = 60.0
MAX_OUTPUT = 256 * 1024
QUEUE_LIMIT = 64 * 1024
MAX_EVENTS = 4096
READ_SIZE = 16384


def write_private(path, value):
    encoded = json.dumps(value, indent=2) + "\n"
    if len(encoded.encode("utf-8")) > 1024 * 1024:
        raise ValueError("artifact exceeds 1 MiB admission bound")
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, "w") as stream:
        stream.write(encoded)


def verify_terminal(owned, environment):
    if not owned:
        raise ValueError("requires --owned-terminal in a new dedicated terminal")
    if any(environment.get(name) for name in ("TMUX", "TMUX_PANE", "STY")):
        raise ValueError("run directly in a new terminal, outside tmux/screen")
    if not all(os.isatty(fd) for fd in (0, 1)):
        raise ValueError("stdin and stdout must be the owned terminal")
    if os.fstat(0).st_rdev != os.fstat(1).st_rdev:
        raise ValueError("stdin and stdout must refer to the same terminal")
    if os.tcgetpgrp(0) != os.getpgrp():
        raise ValueError("capture must own the terminal foreground process group")


def capture(argv, workspace, terminal, *, seconds=MAX_SECONDS, output_limit=MAX_OUTPUT):
    """Relay one owned child; injectable command/limits are for private-PTY tests."""
    if not 0 < seconds <= MAX_SECONDS or not 0 < output_limit <= MAX_OUTPUT:
        raise ValueError("capture limits exceed admission bounds")
    original = termios.tcgetattr(terminal)
    master = slave = None
    child = None
    handlers = {}
    interrupted = []
    events = []
    input_queue = bytearray()
    output_queue = bytearray()
    output_bytes = 0
    displayed_bytes = 0
    reason = "capture error"
    error_kind = None
    cleanup = []
    started = time.monotonic()
    last_size = None
    eof = False

    def stop(number, _frame):
        interrupted.append(number)

    def now():
        return time.monotonic() - started

    def control_terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    try:
        master, slave = pty.openpty()
        termios.tcsetattr(slave, termios.TCSANOW, original)
        last_size = fcntl.ioctl(terminal, termios.TIOCGWINSZ, b"\0" * 8)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, last_size)
        rows, columns = termios.tcgetwinsize(terminal)
        events.append({"time": 0.0, "kind": "resize", "rows": rows, "columns": columns})
        for number in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            handlers[number] = signal.signal(number, stop)
        tty.setraw(terminal, termios.TCSANOW)
        child = subprocess.Popen(
            argv,
            cwd=workspace,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            preexec_fn=control_terminal,
            close_fds=True,
        )
        os.close(slave)
        slave = None
        os.set_blocking(master, False)
        while True:
            if interrupted:
                reason = "external signal"
                break
            if now() >= seconds:
                reason = "time limit"
                break
            if output_bytes >= output_limit:
                reason = "output limit"
                break
            if len(events) >= MAX_EVENTS:
                reason = "event limit"
                break
            size = fcntl.ioctl(terminal, termios.TIOCGWINSZ, b"\0" * 8)
            if size != last_size:
                fcntl.ioctl(master, termios.TIOCSWINSZ, size)
                last_size = size
                rows, columns = termios.tcgetwinsize(terminal)
                events.append(
                    {"time": now(), "kind": "resize", "rows": rows, "columns": columns}
                )
                if len(events) >= MAX_EVENTS:
                    reason = "event limit"
                    break
            if eof and not output_queue:
                reason = "PTY EOF"
                break
            readers = []
            if not eof and len(output_queue) < QUEUE_LIMIT:
                readers.append(master)
            if not eof and len(input_queue) < QUEUE_LIMIT:
                readers.append(terminal)
            writers = []
            if output_queue:
                writers.append(terminal)
            if input_queue and not eof:
                writers.append(master)
            readable, writable, _ = select.select(
                readers, writers, [], max(0, min(0.02, seconds - now()))
            )
            if terminal in writable:
                try:
                    written = os.write(terminal, output_queue[:READ_SIZE])
                except BlockingIOError:
                    written = 0
                displayed_bytes += written
                del output_queue[:written]
            if master in writable:
                try:
                    written = os.write(master, input_queue[:READ_SIZE])
                except BlockingIOError:
                    written = 0
                del input_queue[:written]
            if terminal in readable:
                data = os.read(terminal, min(READ_SIZE, QUEUE_LIMIT - len(input_queue)))
                if not data:
                    reason = "outer terminal EOF"
                    break
                input_queue.extend(data)
            if master in readable:
                try:
                    data = os.read(
                        master,
                        min(
                            READ_SIZE,
                            QUEUE_LIMIT - len(output_queue),
                            output_limit - output_bytes,
                        ),
                    )
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    data = b""
                if data:
                    output_bytes += len(data)
                    events.append(
                        {
                            "time": now(),
                            "kind": "output",
                            "base64": base64.b64encode(data).decode("ascii"),
                        }
                    )
                    output_queue.extend(data)
                else:
                    eof = True
    except (OSError, termios.error, ValueError, subprocess.SubprocessError) as error:
        error_kind = type(error).__name__
    finally:
        # Darwin can wait forever for a PTY session leader if an undrained master
        # remains open. Close our controller before any process wait.
        for descriptor in (master, slave):
            if descriptor is not None:
                try:
                    os.close(descriptor)
                except OSError:
                    cleanup.append("owned PTY descriptor close failed")
        try:
            if child is not None:
                try:
                    child.wait(timeout=0.25)
                except subprocess.TimeoutExpired:
                    # This group was created by control_terminal, never the user's.
                    try:
                        os.killpg(child.pid, signal.SIGTERM)
                    except OSError:
                        cleanup.append("owned child TERM dispatch failed")
                    try:
                        child.wait(timeout=0.25)
                    except subprocess.TimeoutExpired:
                        try:
                            os.killpg(child.pid, signal.SIGKILL)
                        except OSError:
                            cleanup.append("owned child KILL dispatch failed")
                        try:
                            child.wait(timeout=1)
                        except subprocess.TimeoutExpired:
                            cleanup.append(
                                "owned child did not reap within cleanup deadline"
                            )
                except (OSError, subprocess.SubprocessError):
                    cleanup.append("owned child wait failed")
        except (OSError, subprocess.SubprocessError):
            cleanup.append("owned child cleanup failed")
        finally:
            try:
                termios.tcsetattr(terminal, termios.TCSANOW, original)
            except (OSError, termios.error):
                cleanup.append("terminal attributes could not be restored")
            for number, handler in handlers.items():
                signal.signal(number, handler)
    return events, {
        "argv": argv,
        "elapsed_seconds": now(),
        "stop_reason": reason,
        "error_kind": error_kind,
        "returncode": None if child is None else child.returncode,
        "output_bytes": output_bytes,
        "displayed_output_bytes": displayed_bytes,
        "captured_output_fully_displayed": output_bytes == displayed_bytes,
        "PTY_EOF_observed": eof,
        "input_recorded": False,
        "synthetic_terminal_replies": False,
        "screen_present_verified": False,
        "limits": {
            "seconds": seconds,
            "output_bytes": output_limit,
            "events": MAX_EVENTS,
        },
        "cleanup_warnings": cleanup,
        "forced_exit_may_leave_application_terminal_modes": reason != "PTY EOF",
    }


def application_command(application, executable, workspace):
    if application == "codex":
        return [
            executable,
            "--no-daemon",
            "--sandbox",
            "read-only",
            "--ask-for-approval",
            "never",
            "--disable",
            "hooks",
            "--disable",
            "plugins",
            "--disable",
            "apps",
            "--disable",
            "shell_snapshot",
            "-c",
            "mcp_servers={}",
            "--cd",
            str(workspace),
        ]
    if application == "claude":
        return [executable, "--safe-mode", "--strict-mcp-config", "--tools", ""]
    raise ValueError("unsupported capture application")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--owned-terminal", action="store_true")
    application_args = parser.add_mutually_exclusive_group()
    application_args.add_argument(
        "--claude", type=Path, help="absolute Claude executable path"
    )
    application_args.add_argument(
        "--codex", type=Path, help="absolute Codex executable path"
    )
    args = parser.parse_args()
    try:
        verify_terminal(args.owned_terminal, os.environ)
        application = "codex" if args.codex is not None else "claude"
        requested = args.codex if args.codex is not None else args.claude
        executable = (
            str(requested) if requested is not None else shutil.which(application)
        )
        if (
            executable is None
            or not os.path.isabs(executable)
            or not os.access(executable, os.X_OK)
        ):
            raise ValueError(f"{application} executable is unavailable")
        bundle = Path(
            tempfile.mkdtemp(prefix=f"ps-{application}-real-", dir="/tmp")
        ).resolve()
        workspace = bundle / "workspace"
        workspace.mkdir(mode=0o700)
        terminal = os.open(
            os.ttyname(0), os.O_RDWR | os.O_NONBLOCK | os.O_NOCTTY | os.O_CLOEXEC
        )
        try:
            events, metadata = capture(
                application_command(application, executable, workspace),
                workspace,
                terminal,
            )
        finally:
            os.close(terminal)
        metadata["application"] = application
        metadata["environment"] = {
            name: os.environ.get(name)
            for name in (
                "TERM",
                "COLORTERM",
                "TERM_PROGRAM",
                "TERM_PROGRAM_VERSION",
                "LANG",
                "LC_CTYPE",
            )
        }
        metadata["raw_private_unreviewed"] = True
        metadata["application_version"] = (
            "not recorded separately; verify from reviewed startup output"
        )
        metadata["initial_screen_known"] = False
        write_private(bundle / "events.json", events)
        write_private(bundle / "metadata.json", metadata)
        print(f"\nPaneSkin capture saved privately: {bundle}")
        print(
            f"Stop: {metadata['stop_reason']}; output: {metadata['output_bytes']} bytes"
        )
        return (
            0
            if metadata["stop_reason"] == "PTY EOF"
            and metadata["returncode"] == 0
            and not metadata["cleanup_warnings"]
            else 1
        )
    except (OSError, termios.error, ValueError) as error:
        # Do not print child output, argv, environment or arbitrary exception text.
        print(
            f"PaneSkin capture could not run: {type(error).__name__}", file=sys.stderr
        )
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
