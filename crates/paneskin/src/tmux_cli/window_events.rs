//! One bounded tmux command client to read a route and wait for its next change.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Instant;

use super::{OBSERVATION_TIMEOUT, read_chunk, wait_success};

const SNAPSHOT_END: &str = "PANESKIN_SNAPSHOT_END";
const WAITERS_END: &str = "PANESKIN_WAITERS_END";
const WINDOW_EVENT: &str = "session-window-changed";
/// The normal reconciliation interval is shorter. This alarm also bounds an
/// unattached waiter after the parent dies. Such clients ignore stdin EOF.
const ORPHAN_TIMEOUT_SECONDS: libc::c_uint = 3;

pub(super) struct WindowEvents {
    child: Child,
    stdout: ChildStdout,
}

impl WindowEvents {
    /// The command must end with the read-only route snapshot. tmux's command
    /// queue prints the snapshot and arms the waiter in order. With a previous
    /// waiter, also report whether it had already left the server's wait list.
    pub(super) fn start(
        mut command: Command,
        filter: &str,
        previous: Option<u32>,
    ) -> io::Result<(Self, String, bool)> {
        command.args([";", "display-message", "-p", SNAPSHOT_END]);
        if previous.is_some() {
            command.args([
                ";",
                "wait-for",
                "-E",
                "-l",
                WINDOW_EVENT,
                ";",
                "display-message",
                "-p",
                WAITERS_END,
            ]);
        }
        command.args([";", "wait-for", "-E", "-F", filter, WINDOW_EVENT]);
        let deadline = Instant::now() + OBSERVATION_TIMEOUT;
        // SAFETY: the callback only uses async-signal-safe libc calls with
        // stack storage, and runs in the child before exec.
        unsafe {
            command.pre_exec(|| {
                let mut signals = std::mem::zeroed();
                if libc::sigemptyset(&mut signals) != 0
                    || libc::sigaddset(&mut signals, libc::SIGALRM) != 0
                    || libc::sigprocmask(libc::SIG_UNBLOCK, &signals, std::ptr::null_mut()) != 0
                    || libc::signal(libc::SIGALRM, libc::SIG_DFL) == libc::SIG_ERR
                {
                    return Err(io::Error::last_os_error());
                }
                libc::alarm(ORPHAN_TIMEOUT_SECONDS);
                Ok(())
            });
        }
        let mut child = command
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().expect("stdout was piped");
        let mut events = Self { child, stdout };
        let mut output = Vec::new();
        let snapshot_end = events.read_to_marker(&mut output, 0, SNAPSHOT_END, deadline)?;
        let after_snapshot = snapshot_end + SNAPSHOT_END.len() + 1;
        let (previous_finished, expected_length) = if let Some(previous) = previous {
            let waiters_end =
                events.read_to_marker(&mut output, after_snapshot, WAITERS_END, deadline)?;
            let name = format!("client-{previous}");
            let listed = output[after_snapshot..waiters_end]
                .split(|&byte| byte == b'\n')
                .any(|line| line == name.as_bytes());
            (!listed, waiters_end + WAITERS_END.len() + 1)
        } else {
            (false, after_snapshot)
        };
        if expected_length != output.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        output.truncate(snapshot_end);
        let snapshot = String::from_utf8(output).map_err(io::Error::other)?;
        Ok((events, snapshot, previous_finished))
    }

    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    fn read_to_marker(
        &mut self,
        output: &mut Vec<u8>,
        mut scan: usize,
        marker: &str,
        deadline: Instant,
    ) -> io::Result<usize> {
        loop {
            while let Some(end) = output[scan..].iter().position(|&b| b == b'\n') {
                let end = scan + end;
                if output[scan..end] == *marker.as_bytes() {
                    return Ok(scan);
                }
                scan = end + 1;
            }
            if !read_chunk(&mut self.stdout, output, deadline)? {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "tmux route snapshot",
                ));
            }
        }
    }

    /// Call after stdout becomes readable or hangs up. tmux's one-shot wait
    /// prints nothing and exits successfully when the event fires.
    pub(super) fn finish(mut self) -> io::Result<bool> {
        let deadline = Instant::now() + OBSERVATION_TIMEOUT;
        if read_chunk(&mut self.stdout, &mut Vec::new(), deadline)? {
            return Ok(false);
        }
        if wait_success(&mut self.child, deadline)? {
            return Ok(true);
        }
        // This status has already been reaped. A suspended host can outlive
        // the alarm even while the PaneSkin parent remains active.
        if self.child.try_wait()?.and_then(|status| status.signal()) == Some(libc::SIGALRM) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(false)
    }
}

impl AsRawFd for WindowEvents {
    fn as_raw_fd(&self) -> RawFd {
        self.stdout.as_raw_fd()
    }
}

impl Drop for WindowEvents {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
