//! Private session monitor: keeps the application's process group non-orphaned.
use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};

use polling::{Event, Events, Poller};
use signal_hook::consts::signal::*;

use crate::session::{SessionError, SessionExit, SignalPipe, child_status};

const ENTRY: &str = "__paneskin-monitor";
pub(crate) const STARTED: i32 = 1;
pub(crate) const STOPPED: i32 = 2;
pub(crate) const EXITED: i32 = 3;
pub(crate) const FAILED: i32 = 4;
const CONTINUE: i32 = 5;
const ABORT: i32 = 6;
const SIGNAL: i32 = 7;

pub(crate) struct Channel {
    pub(crate) socket: UnixStream,
    pending: Cell<[u8; 8]>,
    used: Cell<usize>,
    failed: Cell<bool>,
}
impl Channel {
    fn new(socket: UnixStream) -> Self {
        Self {
            socket,
            pending: Cell::new([0; 8]),
            used: Cell::new(0),
            failed: Cell::new(false),
        }
    }
}
impl Channel {
    pub(crate) fn send(&self, kind: i32, value: i32) -> io::Result<()> {
        let mut socket = &self.socket;
        self.send_with(kind, value, |bytes| socket.write(bytes))
    }
    fn send_with(
        &self,
        kind: i32,
        value: i32,
        mut write: impl FnMut(&[u8]) -> io::Result<usize>,
    ) -> io::Result<()> {
        if self.failed.get() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let mut packet = [0; 8];
        packet[..4].copy_from_slice(&kind.to_ne_bytes());
        packet[4..].copy_from_slice(&value.to_ne_bytes());
        let mut offset = 0;
        while offset < packet.len() {
            match write(&packet[offset..]) {
                Ok(n) if n > 0 && n <= packet.len() - offset => offset += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => {
                    // A partially transmitted packet cannot be followed by a
                    // different packet. EOF makes the owning peer clean up;
                    // no caller may append ABORT/CONTINUE to a corrupt stream.
                    self.failed.set(true);
                    let _ = self.socket.shutdown(Shutdown::Both);
                    return match result {
                        Err(error) => Err(error),
                        Ok(_) => Err(io::ErrorKind::WriteZero.into()),
                    };
                }
            }
        }
        Ok(())
    }
    pub(crate) fn receive(&self) -> io::Result<Option<(i32, i32)>> {
        let mut packet = self.pending.get();
        let used = self.used.get();
        let mut socket = &self.socket;
        match socket.read(&mut packet[used..]) {
            Ok(0) => Err(io::ErrorKind::BrokenPipe.into()),
            Ok(n) if used + n == 8 => {
                self.used.set(0);
                Ok(Some((
                    i32::from_ne_bytes(packet[..4].try_into().unwrap()),
                    i32::from_ne_bytes(packet[4..].try_into().unwrap()),
                )))
            }
            Ok(n) => {
                self.pending.set(packet);
                self.used.set(used + n);
                Ok(None)
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    pub(crate) fn signal(&self, signal: i32) -> io::Result<()> {
        self.send(SIGNAL, signal)
    }
    pub(crate) fn abort(&self) -> io::Result<()> {
        self.send(ABORT, 0)
    }
    pub(crate) fn resume(&self) -> io::Result<()> {
        self.send(CONTINUE, 0)
    }
}

pub(crate) fn spawn(
    program: &OsStr,
    args: &[OsString],
    slave: File,
) -> io::Result<(Child, Channel)> {
    let (parent, monitor) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    monitor.set_nonblocking(true)?;
    let fd = monitor.as_raw_fd();
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(ENTRY)
        .arg(fd.to_string())
        .arg(program)
        .args(args)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    // SAFETY: only async-signal-safe system calls run before exec. The endpoint
    // must survive this exec; monitor_entry immediately reinstates CLOEXEC.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            crate::session::reset_child_signals()
        });
    }
    let child = command.spawn()?;
    Ok((child, Channel::new(parent)))
}

/// Dispatch the private monitor invocation before the embedding binary parses CLI
/// options. Ordinary application arguments never enter this path. The executable
/// must call this helper before starting threads or installing signal handlers.
pub fn monitor_entry() -> Option<Result<SessionExit, SessionError>> {
    let mut args = std::env::args_os();
    args.next();
    if args.next().as_deref() != Some(OsStr::new(ENTRY)) {
        return None;
    }
    Some((|| {
        let fd: i32 = args
            .next()
            .and_then(|s| s.to_str().and_then(|s| s.parse().ok()))
            .filter(|fd| *fd >= 3)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid monitor descriptor")
            })?;
        // SAFETY: querying descriptor/process state uses valid scalar arguments.
        if unsafe { libc::getsid(0) != libc::getpid() || libc::tcgetpgrp(0) != libc::getpgrp() } {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "monitor requires its own controlling session",
            ));
        }
        let mut kind: libc::c_int = 0;
        let mut length = std::mem::size_of_val(&kind) as libc::socklen_t;
        // SAFETY: kind/length are valid writable buffers, and this is a query.
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut i32).cast(),
                &mut length,
            )
        } == -1
            || kind != libc::SOCK_STREAM
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "monitor requires a stream socket",
            ));
        }
        // SAFETY: the validated inherited descriptor is owned by this private
        // invocation and converted exactly once, then protected from child exec.
        let channel = Channel::new(unsafe { UnixStream::from_raw_fd(fd) });
        // SAFETY: fd is live and owned by channel.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
        channel.socket.set_nonblocking(true)?;
        let program = args.next().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing monitor application")
        })?;
        monitor(&channel, &program, &args.collect::<Vec<_>>())
    })())
}

fn monitor(channel: &Channel, program: &OsStr, args: &[OsString]) -> io::Result<SessionExit> {
    let signals = SignalPipe::new()?;
    // The monitor is background while the command owns the tty. It must be able
    // to restore foreground ownership after a stop. The command resets this.
    // SAFETY: this private single-threaded process owns its signal dispositions.
    if unsafe { libc::signal(SIGTTOU, libc::SIG_IGN) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    let mut command = Command::new(program);
    command.args(args);
    // SAFETY: all calls below are async-signal-safe. Establish foreground in the
    // child before exec so it cannot race a read against the parent's tcsetpgrp.
    unsafe {
        command.pre_exec(|| {
            if libc::setpgid(0, 0) == -1 || libc::tcsetpgrp(0, libc::getpid()) == -1 {
                return Err(io::Error::last_os_error());
            }
            crate::session::reset_child_signals()
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            channel.send(FAILED, error.raw_os_error().unwrap_or(libc::EIO))?;
            return Err(error);
        }
    };
    let pid = child.id() as i32;
    let mut reaped = false;
    let result = (|| {
        channel.send(STARTED, pid)?;
        let poller = Poller::new()?;
        // SAFETY: both owned sockets outlive this poller.
        unsafe {
            poller.add(&channel.socket, Event::readable(1))?;
            poller.add(&signals.read, Event::readable(2))?;
        }
        let mut events = Events::new();
        let mut stopped_group = None;
        loop {
            for signal in signals.pending() {
                if signal == SIGCONT {
                    resume_application(&mut stopped_group, pid)?;
                } else if signal != SIGCHLD && signal != SIGWINCH {
                    signal_foreground(pid, signal)?;
                }
            }
            if let Some((status, stopped)) = child_status(child.id())? {
                if stopped {
                    stopped_group = Some(foreground_group(pid));
                    channel.send(STOPPED, libc::WSTOPSIG(status))?;
                } else if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
                    reaped = true;
                    channel.send(EXITED, status)?;
                    return Ok(SessionExit::new(ExitStatus::from_raw(status)));
                }
            }
            if let Some((kind, value)) = channel.receive()? {
                match kind {
                    ABORT => return Err(io::ErrorKind::Interrupted.into()),
                    CONTINUE => resume_application(&mut stopped_group, pid)?,
                    SIGNAL if matches!(value, SIGTERM | SIGHUP | SIGINT | SIGQUIT | SIGTSTP) => {
                        signal_foreground(pid, value)?
                    }
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
            }
            poller.modify(&channel.socket, Event::readable(1))?;
            poller.modify(&signals.read, Event::readable(2))?;
            events.clear();
            match poller.wait(&mut events, None) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    })();
    if !reaped {
        let _ = send_group(pid, SIGKILL);
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn foreground_group(application: i32) -> i32 {
    // SAFETY: the monitor owns fd0's controlling session. If its tty has been
    // revoked, the unreaped application still owns its original process ID.
    let group = unsafe { libc::tcgetpgrp(0) };
    if group > 0 { group } else { application }
}
fn signal_foreground(application: i32, signal: i32) -> io::Result<()> {
    send_group(foreground_group(application), signal)
}
fn resume_application(stopped_group: &mut Option<i32>, application: i32) -> io::Result<()> {
    if let Some(group) = stopped_group.take() {
        foreground(group)?;
        send_group(group, SIGCONT)
    } else {
        // An explicit SIGCONT is observable even while the application runs.
        signal_foreground(application, SIGCONT)
    }
}

fn foreground(pid: i32) -> io::Result<()> {
    // SAFETY: the monitor owns this controlling terminal and ignores SIGTTOU.
    if unsafe { libc::tcsetpgrp(0, pid) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn send_group(pid: i32, signal: i32) -> io::Result<()> {
    // SAFETY: pid is the positive application process-group ID, never zero.
    if unsafe { libc::kill(-pid, signal) } == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_reassembles_partial_packets_and_reports_peer_close() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let channel = Channel::new(reader);
        writer.write_all(&STOPPED.to_ne_bytes()).unwrap();
        assert_eq!(channel.receive().unwrap(), None);
        writer.write_all(&SIGTSTP.to_ne_bytes()).unwrap();
        assert_eq!(channel.receive().unwrap(), Some((STOPPED, SIGTSTP)));
        assert_eq!(channel.receive().unwrap(), None);
        drop(writer);
        assert_eq!(
            channel.receive().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn incomplete_send_closes_channel_and_rejects_following_packets() {
        let (writer, mut reader) = UnixStream::pair().unwrap();
        let channel = Channel::new(writer);
        let mut socket = &channel.socket;
        let mut calls = 0;
        let result = channel.send_with(CONTINUE, 0, |bytes| {
            calls += 1;
            if calls == 1 {
                socket.write(&bytes[..3])
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            }
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(
            channel.abort().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        let mut received = Vec::new();
        reader.read_to_end(&mut received).unwrap();
        assert_eq!(
            received.len(),
            3,
            "no later packet can corrupt the truncated packet"
        );
    }

    #[test]
    fn channel_round_trip_preserves_native_wait_status() {
        let (left, right) = UnixStream::pair().unwrap();
        let left = Channel::new(left);
        let right = Channel::new(right);
        left.send(EXITED, 23 << 8).unwrap();
        assert_eq!(right.receive().unwrap(), Some((EXITED, 23 << 8)));
    }
}
