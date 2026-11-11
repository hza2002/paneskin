use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use polling::{Event, Events, Poller};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize};
use signal_hook::consts::signal::*;

const CAPACITY: usize = 256 * 1024;
const CHUNK: usize = 16 * 1024;
const TERMINAL: usize = 1;
const CHILD: usize = 2;
const SIGNAL: usize = 3;
static SESSION_STARTED: AtomicBool = AtomicBool::new(false);

pub type SessionError = io::Error;

/// Exact Unix child termination status. Signal termination is not flattened to 1.
#[derive(Debug)]
pub struct SessionExit(ExitStatus);

impl SessionExit {
    pub fn code(&self) -> Option<i32> {
        self.0.code()
    }
    pub fn signal(&self) -> Option<i32> {
        self.0.signal()
    }
}

/// Run a program in an isolated controlling PTY and transparently forward bytes.
///
/// Arguments, environment and working directory retain normal `Command` semantics.
/// Input and output must both be the controlling terminal; redirected streams are
/// rejected before starting the child. This is a one-shot process-owning API:
/// the caller must have no competing signal handlers and exit after it returns.
/// Default and ignored inherited signal behavior is retained after the session;
/// preexisting custom handlers for managed signals are rejected.
/// A second call is rejected; terminal mode and signals are process-global.
pub fn run(program: &OsStr, args: &[OsString]) -> Result<SessionExit, SessionError> {
    if SESSION_STARTED.swap(true, Ordering::SeqCst) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a session has already been started in this process",
        ));
    }
    // kqueue cannot register the /dev/tty alias on macOS. Resolve the real tty
    // and open it independently so O_NONBLOCK never changes the shell's fd.
    let stdin = io::stdin();
    let tty_name = rustix::termios::ttyname(&stdin, Vec::new())?;
    let terminal = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(OsStr::from_bytes(tty_name.as_bytes()))?;
    verify_stdio(&terminal).map_err(|e| context("validate terminal", e))?;
    let signals = SignalPipe::new().map_err(|e| context("register signals", e))?;
    let original = tcgetattr(&terminal).map_err(|e| context("read terminal modes", e.into()))?;
    let size = tcgetwinsize(&terminal).map_err(|e| context("read terminal size", e.into()))?;
    let pty = rustix_openpty::openpty(Some(&original), Some(&size))
        .map_err(|e| context("open child PTY", e.into()))?;
    let master = File::from(pty.controller);
    set_nonblocking(master.as_raw_fd())?;
    let mut child = spawn(program, args, pty.user.into()).map_err(|e| context("spawn child", e))?;
    let mut guard = ChildGuard {
        child: &mut child,
        reaped: false,
    };
    let mut mode =
        TerminalMode::new(&terminal, original).map_err(|e| context("enter raw terminal", e))?;
    let result = relay(
        &terminal,
        &master,
        &mut mode,
        &signals,
        guard.child.id(),
        &mut guard.reaped,
    );
    mode.restore()?;
    result
}

fn context(operation: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{operation}: {error}"))
}

fn verify_stdio(terminal: &File) -> io::Result<()> {
    // /dev/tty is an alias device on Linux, so its st_rdev is not the pts device.
    // Compare stdio with each other and require the foreground controlling group.
    let mut device = None;
    // SAFETY: tcgetpgrp/getpgrp operate on live scalar descriptors/process state.
    let foreground = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
    // SAFETY: getpgrp has no pointer arguments or side effects.
    let our_group = unsafe { libc::getpgrp() };
    if foreground < 0 || foreground != our_group {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "paneskin run requires a foreground controlling terminal",
        ));
    }
    for fd in [0, 1] {
        // SAFETY: standard descriptors are borrowed only for these system calls.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        let stat = rustix::fs::fstat(borrowed)?;
        // SAFETY: fd is a borrowed live standard descriptor.
        let group = unsafe { libc::tcgetpgrp(fd) };
        if !rustix::termios::isatty(borrowed)
            || device.is_some_and(|previous| previous != stat.st_rdev)
            || group != foreground
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "paneskin run requires stdin and stdout on the controlling terminal",
            ));
        }
        device = Some(stat.st_rdev);
    }
    Ok(())
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl reads/updates flags on a live, independently owned descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a live independently owned descriptor; flags is a valid mask.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn spawn(program: &OsStr, args: &[OsString], slave: File) -> io::Result<Child> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    // SAFETY: only async-signal-safe libc operations run between fork and exec.
    // std installs the supplied stdio before this callback; use fd 0 for the tty.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            for signal in [
                SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGTSTP, SIGTTIN, SIGTTOU, SIGPIPE, SIGCHLD,
            ] {
                if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                    return Err(io::Error::last_os_error());
                }
            }
            let mut mask = std::mem::zeroed();
            if libc::sigemptyset(&mut mask) == -1
                || libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut()) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

struct ChildGuard<'a> {
    child: &'a mut Child,
    reaped: bool,
}
impl Drop for ChildGuard<'_> {
    fn drop(&mut self) {
        if !self.reaped {
            // SAFETY: child owns a distinct process group created by setsid.
            unsafe {
                libc::kill(-(self.child.id() as i32), SIGKILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct TerminalMode<'a> {
    fd: &'a File,
    original: Termios,
    raw: bool,
}
impl<'a> TerminalMode<'a> {
    fn new(fd: &'a File, original: Termios) -> io::Result<Self> {
        let mut mode = Self {
            fd,
            original,
            raw: false,
        };
        mode.enter()?;
        Ok(mode)
    }
    fn enter(&mut self) -> io::Result<()> {
        let mut raw = self.original.clone();
        raw.make_raw();
        tcsetattr(self.fd, OptionalActions::Now, &raw)?;
        self.raw = true;
        Ok(())
    }
    fn restore(&mut self) -> io::Result<()> {
        if self.raw {
            tcsetattr(self.fd, OptionalActions::Now, &self.original)?;
            self.raw = false;
        }
        Ok(())
    }
}
impl Drop for TerminalMode<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

struct SignalPipe {
    read: UnixStream,
    flags: Vec<(i32, Arc<AtomicBool>)>,
    ids: Vec<signal_hook::SigId>,
    defaults: Arc<AtomicBool>,
}
impl SignalPipe {
    fn new() -> io::Result<Self> {
        let (read, write) = UnixStream::pair()?;
        read.set_nonblocking(true)?;
        write.set_nonblocking(true)?;
        let mut pipe = Self {
            read,
            flags: Vec::new(),
            ids: Vec::new(),
            defaults: Arc::new(AtomicBool::new(false)),
        };
        for signal in [
            SIGCHLD, SIGWINCH, SIGTERM, SIGHUP, SIGINT, SIGQUIT, SIGTSTP, SIGCONT,
        ] {
            // SAFETY: sigaction with null new action only reads the current
            // disposition into a valid initialized structure.
            let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: previous is valid writable storage, no handler is changed.
            if unsafe { libc::sigaction(signal, std::ptr::null(), &mut previous) } == -1 {
                return Err(io::Error::last_os_error());
            }
            if previous.sa_sigaction != libc::SIG_DFL && previous.sa_sigaction != libc::SIG_IGN {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "session requires exclusive ownership of managed signal handlers",
                ));
            }
            // This fallback intentionally remains registered after the one-shot
            // session. An empty signal-hook handler itself preserves SIG_IGN.
            if previous.sa_sigaction == libc::SIG_DFL {
                signal_hook::flag::register_conditional_default(signal, pipe.defaults.clone())?;
            }
            let flag = Arc::new(AtomicBool::new(false));
            pipe.ids
                .push(signal_hook::flag::register(signal, flag.clone())?);
            pipe.ids.push(signal_hook::low_level::pipe::register(
                signal,
                write.try_clone()?,
            )?);
            pipe.flags.push((signal, flag));
        }
        Ok(pipe)
    }
    fn pending(&self) -> Vec<i32> {
        let mut bytes = [0; 256];
        while raw_read(self.read.as_raw_fd(), &mut bytes).is_ok_and(|n| n > 0) {}
        self.flags
            .iter()
            .filter_map(|(signal, flag)| flag.swap(false, Ordering::Relaxed).then_some(*signal))
            .collect()
    }
}
impl Drop for SignalPipe {
    fn drop(&mut self) {
        self.defaults.store(true, Ordering::SeqCst);
        for id in &self.ids {
            signal_hook::low_level::unregister(*id);
        }
    }
}

fn signal_foreground(master: &File, child: u32, signal: i32) -> io::Result<()> {
    // SAFETY: tcgetpgrp and kill use scalar descriptors/PIDs only.
    let foreground = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    let group = if foreground > 0 {
        foreground
    } else {
        child as i32
    };
    // SAFETY: group is a positive foreground process-group ID, never zero.
    if unsafe { libc::kill(-group, signal) } == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
}

fn child_status(pid: u32) -> io::Result<Option<(i32, bool)>> {
    let mut status = 0;
    // SAFETY: waitpid writes to a valid local status; this is the sole wait owner.
    let result = unsafe {
        libc::waitpid(
            pid as i32,
            &mut status,
            libc::WNOHANG | libc::WUNTRACED | libc::WCONTINUED,
        )
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    if result == 0 {
        return Ok(None);
    }
    Ok(Some((status, libc::WIFSTOPPED(status))))
}

fn relay(
    terminal: &File,
    master: &File,
    mode: &mut TerminalMode<'_>,
    signals: &SignalPipe,
    pid: u32,
    reaped: &mut bool,
) -> io::Result<SessionExit> {
    let poller = Poller::new()?;
    // SAFETY: descriptors outlive poller and are removed by its destruction.
    unsafe {
        poller
            .add(terminal, Event::readable(TERMINAL))
            .map_err(|e| context("poll terminal", e))?;
        poller
            .add(master, Event::readable(CHILD))
            .map_err(|e| context("poll child", e))?;
        poller
            .add(&signals.read, Event::readable(SIGNAL))
            .map_err(|e| context("poll signals", e))?;
    }
    let mut events = Events::new();
    let mut input = VecDeque::with_capacity(CAPACITY);
    let mut output = VecDeque::with_capacity(CAPACITY);
    let mut master_open = true;
    let mut input_open = true;
    let mut status = None;
    let mut drain_deadline = None;
    loop {
        for signal in signals.pending() {
            if status.is_some() {
                continue;
            }
            match signal {
                SIGCHLD => {}
                SIGWINCH => tcsetwinsize(master, tcgetwinsize(terminal)?)?,
                SIGCONT => {
                    mode.enter()?;
                    tcsetwinsize(master, tcgetwinsize(terminal)?)?;
                    signal_foreground(master, pid, SIGCONT)?;
                }
                SIGTSTP => {
                    signal_foreground(master, pid, SIGTSTP)?;
                    suspend(mode)?;
                    signal_foreground(master, pid, SIGCONT)?;
                }
                other => signal_foreground(master, pid, other)?,
            }
        }
        if status.is_none()
            && let Some((raw, stopped)) = child_status(pid)?
        {
            if stopped {
                suspend(mode)?;
                signal_foreground(master, pid, SIGCONT)?;
            } else if libc::WIFEXITED(raw) || libc::WIFSIGNALED(raw) {
                *reaped = true;
                status = Some(ExitStatus::from_raw(raw));
                drain_deadline = Some(Instant::now() + Duration::from_secs(2));
                input.clear();
            }
        }
        if let Some(exit) = status
            && ((!master_open && output.is_empty())
                || drain_deadline.is_some_and(|end| Instant::now() >= end))
        {
            if master_open || !output.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "terminal output remained blocked after child exit",
                ));
            }
            return Ok(SessionExit(exit));
        }
        poller.modify(
            terminal,
            Event::new(
                TERMINAL,
                status.is_none() && input_open && input.len() < CAPACITY,
                !output.is_empty(),
            ),
        )?;
        poller.modify(
            master,
            Event::new(
                CHILD,
                master_open && output.len() < CAPACITY,
                status.is_none() && !input.is_empty(),
            ),
        )?;
        poller.modify(&signals.read, Event::readable(SIGNAL))?;
        events.clear();
        match poller.wait(
            &mut events,
            drain_deadline.map(|end| end.saturating_duration_since(Instant::now())),
        ) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        // Input is serviced before output regardless of backend event ordering.
        if events.iter().any(|e| e.key == TERMINAL && e.readable)
            && status.is_none()
            && read_queue(terminal.as_raw_fd(), &mut input)? == Some(0)
        {
            input_open = false;
            signal_foreground(master, pid, SIGHUP)?;
        }
        if events.iter().any(|e| e.key == CHILD && e.writable) && status.is_none() {
            write_queue(master.as_raw_fd(), &mut input)?;
        }
        if events.iter().any(|e| e.key == CHILD && e.readable) && master_open {
            match read_queue(master.as_raw_fd(), &mut output) {
                Ok(Some(0)) => master_open = false,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => master_open = false,
                Err(e) => return Err(e),
                _ => {}
            }
        }
        if events.iter().any(|e| e.key == TERMINAL && e.writable) {
            write_queue(terminal.as_raw_fd(), &mut output)?;
        }
    }
}

fn suspend(mode: &mut TerminalMode<'_>) -> io::Result<()> {
    mode.restore()?;
    // SAFETY: stopping our own process lets the outer shell regain the terminal.
    if unsafe { libc::kill(libc::getpid(), SIGSTOP) } == -1 {
        return Err(io::Error::last_os_error());
    }
    mode.enter()
}

fn raw_read(fd: RawFd, bytes: &mut [u8]) -> io::Result<usize> {
    // SAFETY: valid descriptor and writable slice, bounded by its length.
    let n = unsafe { libc::read(fd, bytes.as_mut_ptr().cast(), bytes.len()) };
    if n == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}
fn read_queue(fd: RawFd, queue: &mut VecDeque<u8>) -> io::Result<Option<usize>> {
    let mut bytes = [0; CHUNK];
    let available = CHUNK.min(CAPACITY - queue.len());
    if available == 0 {
        return Ok(None);
    }
    match raw_read(fd, &mut bytes[..available]) {
        Ok(n) => {
            queue.extend(&bytes[..n]);
            Ok(Some(n))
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
fn write_queue(fd: RawFd, queue: &mut VecDeque<u8>) -> io::Result<()> {
    let (first, _) = queue.as_slices();
    if first.is_empty() {
        return Ok(());
    }
    let bytes = &first[..first.len().min(CHUNK)];
    // SAFETY: valid descriptor and readable slice, bounded by its length.
    let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if n == -1 {
        let e = io::Error::last_os_error();
        if !matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ) {
            return Err(e);
        }
    } else if n == 0 {
        return Err(io::ErrorKind::WriteZero.into());
    } else {
        queue.drain(..n as usize);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn bounded_queue_preserves_binary_bytes_under_backpressure() {
        let (mut source, sink) = UnixStream::pair().unwrap();
        source.set_nonblocking(true).unwrap();
        sink.set_nonblocking(true).unwrap();
        let expected: Vec<_> = (0..CAPACITY * 2).map(|i| (i % 256) as u8).collect();
        let mut sent = 0;
        let mut queue = VecDeque::new();
        let mut received = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while received.len() < expected.len() {
            assert!(
                Instant::now() < deadline,
                "bounded queue failed to progress"
            );
            if sent < expected.len() {
                match source.write(&expected[sent..]) {
                    Ok(n) => sent += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("{e}"),
                }
            }
            read_queue(sink.as_raw_fd(), &mut queue).unwrap();
            assert!(queue.len() <= CAPACITY);
            if queue.len() == CAPACITY || sent == expected.len() {
                received.extend(queue.drain(..));
            }
        }
        assert_eq!(received, expected);
    }

    #[test]
    fn partial_writes_retain_unsent_bytes_in_order() {
        let (writer, mut reader) = UnixStream::pair().unwrap();
        writer.set_nonblocking(true).unwrap();
        reader.set_nonblocking(true).unwrap();
        let send_buffer: libc::c_int = 4096;
        // SAFETY: send_buffer points to a valid integer socket option value.
        assert_eq!(
            // SAFETY: send_buffer points to a valid integer socket option value.
            unsafe {
                libc::setsockopt(
                    writer.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&send_buffer as *const libc::c_int).cast(),
                    std::mem::size_of_val(&send_buffer) as libc::socklen_t,
                )
            },
            0
        );
        let expected: Vec<_> = (0..CAPACITY).map(|i| (i % 251) as u8).collect();
        let mut queue = VecDeque::from(expected.clone());
        // Fill the socket until writes encounter backpressure, without a reader.
        for _ in 0..100 {
            write_queue(writer.as_raw_fd(), &mut queue).unwrap();
        }
        assert!(
            !queue.is_empty(),
            "fixture must exercise actual backpressure"
        );
        let mut received = Vec::new();
        let mut bytes = [0; 8192];
        let deadline = Instant::now() + Duration::from_secs(5);
        while received.len() < expected.len() {
            assert!(Instant::now() < deadline);
            write_queue(writer.as_raw_fd(), &mut queue).unwrap();
            match reader.read(&mut bytes) {
                Ok(n) => received.extend_from_slice(&bytes[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("{e}"),
            }
        }
        assert!(queue.is_empty());
        assert_eq!(received, expected);
    }

    #[test]
    fn isolated_terminal_guard_restores_modes_on_drop() {
        let pty = rustix_openpty::openpty(None, None).unwrap();
        let slave = File::from(pty.user);
        let original = tcgetattr(&slave).unwrap();
        {
            let _mode = TerminalMode::new(&slave, original.clone()).unwrap();
            assert_ne!(tcgetattr(&slave).unwrap().local_modes, original.local_modes);
        }
        let restored = tcgetattr(&slave).unwrap();
        // macOS sets PENDIN during raw -> canonical transition; it is kernel
        // pending-input bookkeeping, not an unrestored configured mode.
        assert_eq!(
            restored.local_modes - rustix::termios::LocalModes::PENDIN,
            original.local_modes - rustix::termios::LocalModes::PENDIN
        );
        assert_eq!(restored.input_modes, original.input_modes);
        assert_eq!(restored.output_modes, original.output_modes);
        assert_eq!(restored.control_modes, original.control_modes);
    }

    #[test]
    fn isolated_child_has_controlling_tty_and_numeric_exit() {
        let pty = rustix_openpty::openpty(None, None).unwrap();
        let master = File::from(pty.controller);
        let mut child = spawn(
            OsStr::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from(
                    "test -t 0 && test -t 1 && test -t 2 || exit 99; printf terminal-ok; exit 23",
                ),
            ],
            pty.user.into(),
        )
        .unwrap();
        let mut reader = master;
        let mut output = [0; 64];
        let count = reader.read(&mut output).unwrap();
        assert_eq!(&output[..count], b"terminal-ok");
        let status = SessionExit(child.wait().unwrap());
        assert_eq!(status.code(), Some(23));
        assert_eq!(status.signal(), None);
    }

    #[test]
    fn signal_exit_is_not_flattened() {
        let pty = rustix_openpty::openpty(None, None).unwrap();
        let mut child = spawn(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("kill -TERM $$")],
            pty.user.into(),
        )
        .unwrap();
        let status = SessionExit(child.wait().unwrap());
        assert_eq!(status.code(), None);
        assert_eq!(status.signal(), Some(SIGTERM));
    }

    #[test]
    fn signalpipe_drop_probe() {
        let Some(mode) = std::env::var_os("PANESKIN_SIGNAL_PROBE") else {
            return;
        };
        let signals = SignalPipe::new().unwrap();
        drop(signals);
        signal_hook::low_level::raise(SIGTERM).unwrap();
        assert_eq!(
            mode, "ignored",
            "default SIGTERM should terminate the subprocess"
        );
    }

    #[test]
    fn signalpipe_drop_retains_default_and_ignored_behavior() {
        for ignored in [false, true] {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "session::tests::signalpipe_drop_probe",
                    "--test-threads=1",
                ])
                .env(
                    "PANESKIN_SIGNAL_PROBE",
                    if ignored { "ignored" } else { "default" },
                )
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            // SAFETY: sets the child-only disposition using async-signal-safe
            // signal before exec; this never changes the test runner's signals.
            unsafe {
                command.pre_exec(move || {
                    if libc::signal(
                        SIGTERM,
                        if ignored {
                            libc::SIG_IGN
                        } else {
                            libc::SIG_DFL
                        },
                    ) == libc::SIG_ERR
                    {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let output = command.output().unwrap();
            if ignored {
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            } else {
                assert_eq!(output.status.signal(), Some(SIGTERM));
            }
        }
    }
}
