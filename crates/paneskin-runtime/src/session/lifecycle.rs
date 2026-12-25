//! Child PTY ownership, monitor status and bounded disconnect handling.
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::{CHUNK, SessionExit, SessionIoError, context, raw_read};

pub(super) struct ChildGuard<'a> {
    pub(super) child: &'a mut Child,
    pub(super) reaped: Option<ExitStatus>,
    pub(super) monitor: &'a crate::monitor::Channel,
    pub(super) signals: &'a UnixStream,
    // Own the controller so every error path, including raw-mode setup failure,
    // closes it before waiting for the controlling session leader to terminate.
    pub(super) master: Option<File>,
}
impl ChildGuard<'_> {
    fn shutdown(&mut self) {
        if self.reaped.is_some() || self.master.is_none() {
            return;
        }
        // Ask the still-owning monitor to kill/reap its application. Do
        // not signal an application PID after another process reaped it.
        let _ = self.monitor.abort();
        // A crashed monitor can be stuck in PTY revocation while its child
        // is blocked writing. Release the controller before waiting for it.
        drop(self.master.take());
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut wake = [PollFd::new(self.signals, PollFlags::IN)];
        loop {
            // Drain before try_wait so a later SIGCHLD stays readable even
            // if it arrives before poll. Bound the drain to keep the deadline
            // effective under a stream of unrelated signals.
            let _ = raw_read(self.signals.as_raw_fd(), &mut [0; 256]);
            if let Ok(Some(status)) = self.child.try_wait() {
                self.reaped = Some(status);
                return;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let timeout = Timespec::try_from(remaining).expect("bounded shutdown timeout");
            match poll(&mut wake, Some(&timeout)) {
                Ok(_) if wake[0].revents().contains(PollFlags::IN) => {}
                Err(rustix::io::Errno::INTR) => {}
                _ => break,
            }
        }
        let _ = self.child.kill();
        self.reaped = self.child.wait().ok();
    }

    pub(super) fn hangup(&mut self) -> io::Result<SessionExit> {
        use crate::monitor::{EXITED, STARTED, STOPPED};

        let timeout = match finish_hangup(
            self.master
                .as_ref()
                .expect("live session owns its PTY master"),
            self.monitor,
            self.signals,
            (self.child.id(), &mut self.reaped),
        ) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => error,
            result => return result,
        };
        // The application may already have exited while its monitor was
        // descheduled. Abort on time, then inspect only reports the monitor
        // left on its nonblocking socket during normal teardown.
        self.shutdown();
        while let Ok(Some((kind, value))) = self.monitor.receive() {
            match kind {
                STARTED | STOPPED => continue,
                EXITED => {
                    let mut exit = SessionExit::new(ExitStatus::from_raw(value));
                    exit.terminal_hangup = true;
                    exit.transport_failed(timeout);
                    return Ok(exit);
                }
                _ => break,
            }
        }
        Err(timeout)
    }
}

impl Drop for ChildGuard<'_> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) fn child_status(pid: u32) -> io::Result<Option<(i32, bool)>> {
    let mut status = 0;
    let result = loop {
        // SAFETY: waitpid writes to a valid local status; this is the sole wait owner.
        let result = unsafe {
            libc::waitpid(
                pid as i32,
                &mut status,
                libc::WNOHANG | libc::WUNTRACED | libc::WCONTINUED,
            )
        };
        if result != -1 {
            break result;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    if result == 0 {
        return Ok(None);
    }
    Ok(Some((status, libc::WIFSTOPPED(status))))
}

pub(super) fn check_monitor(
    pid: u32,
    reaped: &mut Option<ExitStatus>,
    monitor_open: bool,
    status: Option<ExitStatus>,
) -> io::Result<()> {
    if reaped.is_none()
        && let Some((raw, _)) = child_status(pid).map_err(|e| context("wait for monitor", e))?
        && (libc::WIFEXITED(raw) || libc::WIFSIGNALED(raw))
    {
        *reaped = Some(ExitStatus::from_raw(raw));
    }
    // EOF can arrive a turn after waitpid. Conversely, a reaped monitor can
    // still have a complete application exit report queued on its socket.
    if reaped.is_some() && !monitor_open && status.is_none() {
        return Err(io::Error::other(SessionIoError {
            operation: "receive application status",
            source: io::Error::other("session monitor exited without application status"),
            monitor_status: *reaped,
            restore_error: None,
        }));
    }
    Ok(())
}

// SIGHUP may also be sent explicitly while the terminal is still usable.
// Test the real tty (not the /dev/tty alias) only on a signal or I/O error.
pub(super) fn terminal_hung_up(terminal: &File) -> bool {
    let mut fds = [PollFd::new(terminal, PollFlags::IN)];
    rustix::io::retry_on_intr(|| poll(&mut fds, Some(&Timespec::default()))).is_ok()
        && fds[0].revents().contains(PollFlags::HUP)
}

pub(super) fn monitor_disconnected(error: &io::Error) -> bool {
    // Linux can report ECONNRESET if the peer died with an unread command.
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

// Once the outer terminal is gone, neither its EOF nor a later SIGHUP should
// signal the application twice. Keep the child PTY open while its handler runs.
// Drain into fixed scratch space so a final write cannot block the exit report.
pub(crate) fn finish_hangup(
    master: &File,
    monitor: &crate::monitor::Channel,
    signals: &UnixStream,
    (pid, reaped): (u32, &mut Option<ExitStatus>),
) -> io::Result<SessionExit> {
    use crate::monitor::{EXITED, FAILED, STARTED, STOPPED};
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut fds = [
        PollFd::new(&monitor.socket, PollFlags::IN),
        PollFd::new(master, PollFlags::IN),
    ];
    let mut master_open = true;
    let mut monitor_open = true;
    let mut sent = false;
    let mut bytes = [0; CHUNK];
    loop {
        if monitor_open {
            // Consume queued reports before attempting a send. The monitor
            // can exit with STARTED and EXITED both waiting on the socket.
            match monitor.receive() {
                Ok(Some((EXITED, raw))) => {
                    let mut exit = SessionExit::new(ExitStatus::from_raw(raw));
                    exit.terminal_hangup = true;
                    return Ok(exit);
                }
                Ok(Some((FAILED, code))) => {
                    return Err(context(
                        "start application",
                        io::Error::from_raw_os_error(code),
                    ));
                }
                Ok(Some((STARTED | STOPPED, _))) => {
                    if Instant::now() < deadline {
                        continue;
                    }
                }
                Ok(Some(_)) => {
                    return Err(context(
                        "read monitor after hangup",
                        io::ErrorKind::InvalidData.into(),
                    ));
                }
                Ok(None) if !sent => {
                    sent = true;
                    if let Err(e) = monitor.hangup() {
                        if monitor_disconnected(&e) {
                            continue;
                        }
                        return Err(context("forward terminal hangup", e));
                    }
                }
                Ok(None) => {}
                Err(e) if monitor_disconnected(&e) => {
                    // Socket EOF may precede waitpid. Keep draining the PTY
                    // until SIGCHLD so the monitor can finish tty revocation.
                    monitor_open = false;
                    fds[0] = PollFd::new(signals, PollFlags::IN);
                }
                Err(e) => return Err(context("read monitor after hangup", e)),
            }
        }
        if !monitor_open {
            let _ = raw_read(signals.as_raw_fd(), &mut bytes);
            check_monitor(pid, reaped, false, None)?;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(context(
                "wait for application after terminal hangup",
                io::ErrorKind::TimedOut.into(),
            ));
        };
        let timeout = Timespec::try_from(remaining).expect("bounded hangup timeout");
        let active = if master_open { 2 } else { 1 };
        match poll(&mut fds[..active], Some(&timeout)) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(context("poll after hangup", e.into())),
            Ok(_) => {}
        }
        if master_open && !fds[1].revents().is_empty() {
            match raw_read(master.as_raw_fd(), &mut bytes) {
                Ok(0) => master_open = false,
                Err(e) if super::retryable_io(&e) => {}
                Err(_) => master_open = false,
                Ok(_) => {}
            }
        }
    }
}
