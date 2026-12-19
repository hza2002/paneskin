//! Terminal diagnostics only at an exec or exit boundary. Never write from the reactor.

use std::fmt::{Arguments, Write as _};
use std::fs::File;
use std::io::{self, ErrorKind, Write as _};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::diagnostics::Report;

// A slow reader can recover after the drain timeout itself generated a warning.
// In the PTY trials recovery took up to 1.4 s more. Give the entire summary one
// independent window, including the log link, regardless of warning count.
const REPORT_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Notices(String);

impl Notices {
    pub(crate) fn line(&mut self, message: Arguments<'_>) {
        let _ = writeln!(self.0, "{message}");
    }

    pub(crate) fn finish(mut self, report: &Report) {
        if report.failed || report.limited || report.dropped > 0 {
            self.line(format_args!(
                "[PaneSkin 警告] PS_LOG_INCOMPLETE: diagnostics incomplete (dropped={}, storage_failed={}, limit_reached={}); check log-directory permissions and available space.",
                report.dropped, report.failed, report.limited
            ));
        }
        if self.0.is_empty() {
            return;
        }
        if let Some(path) = &report.path {
            self.line(format_args!(
                "Log: {} — inspect with `paneskin logs --session {}`",
                path.display().to_string().escape_debug(),
                report.session_id
            ));
        }
        deliver(self.0, REPORT_WAIT);
    }
}

pub(crate) fn emit_stderr(message: Arguments<'_>) {
    deliver(format!("{message}\n"), REPORT_WAIT);
}

#[cfg(feature = "graphics-lab")]
pub(crate) fn before_exec(message: Arguments<'_>) {
    // Never wait for capacity before launching the app. Bound even the race
    // between readiness and write by D61's candidate p95 latency budget.
    const EXEC_WAIT: Duration = Duration::from_millis(5);
    if writable(&io::stderr(), Instant::now()) {
        deliver(format!("{message}\n"), EXEC_WAIT);
    }
}

fn deliver(message: String, allowance: Duration) {
    let deadline = Instant::now() + allowance;
    let Ok(fd) = io::stderr().as_fd().try_clone_to_owned() else {
        return;
    };
    // Another writer can consume space after poll. A duplicate shares status
    // flags with the caller, so setting O_NONBLOCK would change their streams.
    // A stuck write can only live until this process exits or execs the app.
    let (done, completed) = mpsc::sync_channel(1);
    let _ = std::thread::Builder::new()
        .name("paneskin-notice".into())
        .spawn(move || {
            write_until(File::from(fd), message.as_bytes(), deadline);
            let _ = done.send(());
        });
    let _ = completed.recv_timeout(deadline.saturating_duration_since(Instant::now()));
}

fn write_until(mut sink: File, mut rest: &[u8], deadline: Instant) {
    while !rest.is_empty() && Instant::now() < deadline && writable(&sink, deadline) {
        match sink.write(rest) {
            Ok(0) => break,
            Ok(n) => rest = &rest[n..],
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {
                continue;
            }
            Err(_) => break,
        }
    }
}

fn writable(sink: &impl AsRawFd, deadline: Instant) -> bool {
    let mut event = libc::pollfd {
        fd: sink.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        // SAFETY: the descriptor and the one initialized event remain live through poll.
        let ready = unsafe { libc::poll(&mut event, 1, wait.as_millis() as i32) };
        if ready >= 0 {
            return ready > 0 && event.revents & libc::POLLOUT != 0;
        }
        if wait.is_zero() || io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return false;
        }
    }
}
