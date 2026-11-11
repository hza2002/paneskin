# PTY job control and private monitor

2026-11-11. Implementation evidence for the transparent-proxy foundation, not a
new public theme or application capability.

## Facts and reference mechanism

A process group whose members have no parent in the same session outside that
process group is orphaned. Default job-control stop signals can be ignored for
such a group. Merely putting the wrapped application behind `setsid` creates this
condition; observing an explicit SIGSTOP does not test keyboard Ctrl-Z behavior.

The mature reference is sudo's PTY execution path: a session-leading monitor owns
the controlling PTY, while the application runs in a separate process group. The
monitor remains its parent in the same session, making ordinary job control work.
The monitor observes application wait status and reports stop/exit to the outer
proxy. Mechanism references, not copied implementation:

- [sudo monitor source](https://github.com/sudo-project/sudo/blob/main/src/exec_monitor.c)
- [sudo outer PTY source](https://github.com/sudo-project/sudo/blob/main/src/exec_pty.c)
- [glibc job-control signals](https://www.gnu.org/software/libc/manual/html_node/Job-Control-Signals.html)

## PaneSkin implementation

One private monitor process is created per invocation, by reexecuting the current
binary through a reserved internal first argument. This preserves std::Command's
exec-error handling and restricts pre_exec to async-signal-safe system calls. The
CLI dispatches it before normal parsing or logging. It is not a daemon, plugin,
public subcommand, shell wrapper or per-frame process.

The monitor owns the new session and controlling slave terminal. Its application
child creates a separate process group and claims the terminal foreground before
exec, while SIGTTOU is temporarily ignored. The child then resets dispositions
and the signal mask before executing the original program directly. Arguments,
environment and working directory use Command semantics.

A private inherited UnixStream carries fixed-size, bounded control packets:
application started/stopped/exited, exec error, continue and abort. Reads preserve
partial packets; socket EOF provides parent-death cleanup without an idle polling
timer. External signals travel through this channel to the monitor, which targets the PTY
foreground group while it still owns the application wait state. Application signal
handlers remain authoritative; the outer process never signals a potentially reaped
application PID. An incomplete control write poisons and closes the channel, so no
later packet can be appended to corrupt framing. On application stop, the outer process restores host termios
and stops; after continuation it restores raw mode. The registered SIGCONT event is
the single source of the resume request, preventing duplicate application callbacks.

No special byte interception is used: raw Ctrl-Z, canonical quoted Ctrl-Z, custom
VSUSP values and application SIGTSTP handlers retain their distinct behaviors.

The application raw wait status is reported independently of monitor termination.
Once known, output-drain, post-exit transport or terminal restoration failures are
bounded typed diagnostics; they do not overwrite the child outcome. Fatal errors
before a known outcome remain ordinary session errors. The owning monitor handles
application termination on abort; the outer process does not send signals to an
application PID that the monitor may already have reaped.

## Observed verification

On macOS/aarch64, the independent PTY harness reproduced the old canonical Ctrl-Z
failure and old blocked-output exit23-to-exit1 failure before this change. New code
passed the expanded isolated scenarios, including Ctrl-Z stop/resume, custom VSUSP, raw/quoted
Ctrl-Z, custom SIGTSTP handler, slow output with preserved exit23, resize and signals.
Runtime unit tests also cover split control packets, partial write followed by
WouldBlock with fail-closed framing, peer closure and numeric wait status. These are local observations, not Linux or real Ghostty/tmux acceptance.

The tests are in tests/pty_smoke.py and crates/paneskin-runtime. Full shell job-control
workflows and external forced process death remain additional adversarial coverage;
SIGKILL cannot guarantee terminal recovery.
