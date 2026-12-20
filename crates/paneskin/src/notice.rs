//! Terminal diagnostics only at an exec or exit boundary. Never write from the reactor.

use std::fmt::{Arguments, Write as _};
use std::fs::File;
use std::io::{self, ErrorKind, Write as _};
use std::os::fd::AsFd;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};
use rustix::process::{Resource, getrlimit};

use crate::diagnostics::Report;
use crate::wait::poll_until;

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
        let limited = report.record_limited || report.file_limited;
        if report.timed_out {
            // Pending records may still be in the queue. A drop count would
            // say nothing about how many records actually reached disk.
            self.line(format_args!(
                "[PaneSkin 警告] PS_LOG_INCOMPLETE: log writer timed out. Some records may be missing. Check for a busy log directory or slow storage."
            ));
        } else if report.failed || limited || report.dropped > 0 {
            let next = if report.file_limited {
                "Check the inherited file size limit with `ulimit -f`."
            } else if report.failed {
                "Check log-directory permissions and available space."
            } else if report.record_limited {
                "Report the oversized diagnostic record to PaneSkin."
            } else {
                "Check whether the log directory is on a slow or busy drive."
            };
            self.line(format_args!(
                "[PaneSkin 警告] PS_LOG_INCOMPLETE: diagnostics incomplete (dropped={}, storage_failed={}, limit_reached={limited}). {next}",
                report.dropped, report.failed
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
    // Cap the entire attempt at D61's candidate p95 latency budget.
    const EXEC_WAIT: Duration = Duration::from_millis(5);
    deliver(format!("{message}\n"), EXEC_WAIT);
}

fn deliver(message: String, allowance: Duration) {
    let deadline = Instant::now() + allowance;
    let Ok(fd) = io::stderr().as_fd().try_clone_to_owned() else {
        return;
    };
    // A duplicate shares status flags with the caller, so setting O_NONBLOCK
    // here would also change the shell's streams.
    // A stuck write can only live until this process exits or execs the app.
    let (done, completed) = mpsc::sync_channel(1);
    let _ = std::thread::Builder::new()
        .name("paneskin-notice".into())
        .spawn(move || {
            if catch_file_limit() {
                write_until(File::from(fd), message.as_bytes(), deadline);
            }
            let _ = done.send(());
        });
    let _ = completed.recv_timeout(deadline.saturating_duration_since(Instant::now()));
}

fn catch_file_limit() -> bool {
    if getrlimit(Resource::Fsize).current.is_none() {
        return true;
    }
    // Darwin can deliver SIGXFSZ to a different thread on a redirected
    // stderr write. Catch the default fatal signal so write returns EFBIG.
    // An ignored signal must stay ignored. A caught handler resets on exec.
    // SAFETY: sigaction only queries the disposition and the handler is empty.
    unsafe {
        let mut action = std::mem::zeroed::<libc::sigaction>();
        libc::sigaction(libc::SIGXFSZ, std::ptr::null(), &mut action) == 0
            && (action.sa_sigaction != libc::SIG_DFL
                || signal_hook::low_level::register(libc::SIGXFSZ, || {}).is_ok())
    }
}

fn write_until(mut sink: File, mut rest: &[u8], deadline: Instant) {
    // A short report can fit below POLLOUT. Scheduling can also consume
    // the entire wait. Always try once on this disposable worker. Only
    // retries need time left, and the caller keeps its original deadline.
    while !rest.is_empty() {
        match sink.write(rest) {
            Ok(0) => break,
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let now = Instant::now();
                let retry = now + deadline.saturating_duration_since(now) / 2;
                let mut events = [PollFd::new(&sink, PollFlags::OUT)];
                if poll_until(&mut events, retry).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_late_worker_still_attempts_a_writable_sink_once() {
        const MESSAGE: &[u8] = b"notice\n";
        for nonblocking in [false, true] {
            let (mut reader, writer) = UnixStream::pair().unwrap();
            writer.set_nonblocking(nonblocking).unwrap();
            write_until(File::from(OwnedFd::from(writer)), MESSAGE, Instant::now());
            let mut received = Vec::new();
            reader.read_to_end(&mut received).unwrap();
            assert_eq!(received, MESSAGE);
        }
    }
}
