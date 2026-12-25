use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
#[cfg(test)]
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
#[cfg(test)]
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use polling::{Event, Events, Poller};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize};
use signal_hook::consts::signal::*;

#[cfg(all(test, feature = "graphics-lab"))]
mod graphics_allocation;
mod lifecycle;
pub(super) use lifecycle::child_status;
#[cfg(test)]
pub(super) use lifecycle::finish_hangup;
use lifecycle::{ChildGuard, check_monitor, monitor_disconnected, terminal_hung_up};
#[cfg(feature = "graphics-lab")]
mod output;
#[cfg(feature = "graphics-lab")]
mod owned;
#[cfg(feature = "graphics-lab")]
mod owned_copy;
#[cfg(feature = "graphics-lab")]
mod owned_geometry;
#[cfg(feature = "graphics-lab")]
mod owned_trust;
#[cfg(feature = "graphics-lab")]
pub use owned::{
    CellRegion, OverlayFailure, OwnedHeroSizing, OwnedMedia, OwnedOverlay, OwnedSummary,
    OwnedTargetLocator, OwnedTargets, OwnedTheme, OwnedThemeCandidate, OwnedThemeChoice,
    TmuxBlankProbe, TmuxBlankRequest, TmuxBlankResult, TmuxCapturedCell, TmuxLayout,
    TmuxObservationRequest,
};
#[cfg(feature = "graphics-lab")]
pub use owned_copy::{OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan};
#[cfg(all(test, feature = "graphics-lab"))]
mod recognition_timing;

const CAPACITY: usize = 256 * 1024;
// Bound one application or graphics transfer per turn, independently
// of the queue's capacity and the total encoded transaction size.
const CHUNK: usize = 16 * 1024;
// A descendant can retain the child PTY after the primary process exits.
// Limit the tail drain without replacing the primary process's status.
const OUTPUT_DRAIN_LIMIT: Duration = Duration::from_secs(2);
// Allow a racing monitor report the same grace as terminal hangup.
const EXIT_REPORT_GRACE: Duration = Duration::from_millis(250);
// Limit control traffic per turn so a burst cannot starve terminal input.
const MAX_MONITOR_REPORTS_PER_TURN: usize = 8;
#[cfg(feature = "graphics-lab")]
const SYNCHRONIZED_JOIN_LIMIT: Duration = Duration::from_millis(12);
const TERMINAL: usize = 1;
const CHILD: usize = 2;
const SIGNAL: usize = 3;
const MONITOR: usize = 4;
static SESSION_STARTED: AtomicBool = AtomicBool::new(false);

pub type SessionError = io::Error;

/// Preserve bounded presentation evidence when the PTY relay fails before
/// receiving the application's exit status.
#[cfg(feature = "graphics-lab")]
#[derive(Debug)]
pub struct PresentationFailure {
    pub source: io::Error,
    pub summary: OwnedSummary,
}

#[cfg(feature = "graphics-lab")]
impl std::fmt::Display for PresentationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.source.fmt(f)
    }
}

#[cfg(feature = "graphics-lab")]
impl std::error::Error for PresentationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Exact Unix child termination status. Signal termination is not flattened to 1.
#[derive(Debug)]
pub struct SessionExit {
    status: ExitStatus,
    diagnostics: Vec<SessionDiagnostic>,
    terminal_hangup: bool,
    transport_error: Option<io::Error>,
    restore_error: Option<io::Error>,
    #[cfg(feature = "graphics-lab")]
    owned: Option<OwnedSummary>,
}

/// Nonfatal session cleanup failures; the application outcome remains authoritative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionDiagnostic {
    OutputDrainTimedOut,
    TerminalRestoreFailed,
    TransportFailed,
    GraphicsUnavailable,
    NoEligibleTheme,
    CacheStale,
    HeroFrameUnavailable,
    OverlayUnavailable,
    AnimationRateUnavailable,
    IdleActionsUnavailable,
    HeroResolutionLimitedByTransport,
    TmuxReentryUnverified,
    TmuxSplitUnverified,
    TmuxWidthsChanged,
    GraphicsRevoked,
    GraphicsCleanupUncertain,
    TitleDoesNotFit,
}
impl SessionDiagnostic {
    pub fn code(self) -> &'static str {
        match self {
            Self::OutputDrainTimedOut => "PS_OUTPUT_DRAIN_TIMEOUT",
            Self::TerminalRestoreFailed => "PS_TERMINAL_RESTORE_FAILED",
            Self::TransportFailed => "PS_TRANSPORT_FAILED",
            Self::GraphicsUnavailable => "PS_GRAPHICS_UNAVAILABLE",
            Self::NoEligibleTheme => "PS_NO_ELIGIBLE_THEME",
            Self::CacheStale => "PS_CACHE_STALE",
            Self::HeroFrameUnavailable => "PS_HERO_FRAME_UNAVAILABLE",
            Self::OverlayUnavailable => "PS_OVERLAY_UNAVAILABLE",
            Self::AnimationRateUnavailable => "PS_ANIMATION_RATE_UNAVAILABLE",
            Self::IdleActionsUnavailable => "PS_IDLE_ACTIONS_UNAVAILABLE",
            Self::HeroResolutionLimitedByTransport => "PS_HERO_RESOLUTION_LIMITED_BY_TRANSPORT",
            Self::TmuxWidthsChanged => "PS_TMUX_WIDTHS_CHANGED",
            Self::TmuxSplitUnverified => "PS_TMUX_SPLIT_UNVERIFIED",
            Self::TmuxReentryUnverified => "PS_TMUX_REENTRY_UNVERIFIED",
            Self::GraphicsRevoked => "PS_GRAPHICS_REVOKED",
            Self::GraphicsCleanupUncertain => "PS_GRAPHICS_CLEANUP_UNCERTAIN",
            Self::TitleDoesNotFit => "PS_TITLE_DOES_NOT_FIT",
        }
    }
}
impl SessionExit {
    pub(super) fn new(status: ExitStatus) -> Self {
        Self {
            status,
            diagnostics: Vec::new(),
            terminal_hangup: false,
            transport_error: None,
            restore_error: None,
            #[cfg(feature = "graphics-lab")]
            owned: None,
        }
    }

    fn after_drain(
        status: ExitStatus,
        complete: bool,
        deadline: Instant,
        now: Instant,
    ) -> Option<Self> {
        if !complete && now < deadline {
            return None;
        }
        let mut outcome = Self::new(status);
        if !complete {
            outcome
                .diagnostics
                .push(SessionDiagnostic::OutputDrainTimedOut);
        }
        Some(outcome)
    }

    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }
    pub fn signal(&self) -> Option<i32> {
        self.status.signal()
    }
    #[cfg(feature = "graphics-lab")]
    pub fn owned_summary(&self) -> Option<&OwnedSummary> {
        self.owned.as_ref()
    }
    pub fn terminal_hangup(&self) -> bool {
        self.terminal_hangup
    }
    pub fn diagnostic_error(&self, warning: SessionDiagnostic) -> Option<&io::Error> {
        match warning {
            SessionDiagnostic::TransportFailed => self.transport_error.as_ref(),
            SessionDiagnostic::TerminalRestoreFailed => self.restore_error.as_ref(),
            _ => None,
        }
    }
    fn transport_failed(&mut self, error: io::Error) {
        if self.transport_error.is_none() {
            self.transport_error = Some(error);
            self.diagnostics.push(SessionDiagnostic::TransportFailed);
        }
    }
    pub fn diagnostics(&self) -> &[SessionDiagnostic] {
        &self.diagnostics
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
/// The embedding executable must dispatch [`crate::monitor_entry`] before its
/// normal argument parsing, since the private monitor reexecutes that executable.
pub fn run(program: &OsStr, args: &[OsString]) -> Result<SessionExit, SessionError> {
    run_session(
        program,
        args,
        #[cfg(feature = "graphics-lab")]
        None,
    )
}

/// Run a static-art experiment on an explicitly owned, fresh direct terminal.
/// The caller must arrange exclusive use of that surface, which will be reset
/// before launching the child. The ordinary session one-shot rules still apply.
#[cfg(feature = "graphics-lab")]
pub fn run_owned(
    program: &OsStr,
    args: &[OsString],
    theme: impl Into<OwnedThemeChoice>,
) -> Result<SessionExit, SessionError> {
    run_owned_with_files(program, args, theme, false)
}

/// Like [run_owned], for a terminal proven to be a local Ghostty process
/// using the caller's controlling PTY and filesystem.
#[cfg(feature = "graphics-lab")]
pub fn run_local_owned(
    program: &OsStr,
    args: &[OsString],
    theme: impl Into<OwnedThemeChoice>,
) -> Result<SessionExit, SessionError> {
    run_owned_with_files(program, args, theme, true)
}

#[cfg(feature = "graphics-lab")]
fn run_owned_with_files(
    program: &OsStr,
    args: &[OsString],
    theme: impl Into<OwnedThemeChoice>,
    local_files: bool,
) -> Result<SessionExit, SessionError> {
    owned::validate_environment()?;
    run_session(
        program,
        args,
        Some((
            theme.into(),
            Surface::Direct {
                seed: owned::seed()?,
                local_files,
            },
        )),
    )
}

/// Client snapshot value for a valid route with no current viewers.
#[cfg(feature = "graphics-lab")]
pub const TMUX_HIDDEN_SNAPSHOT: u64 = u64::MAX;

/// Client snapshot value while an out-of-band pane baseline is being checked.
#[cfg(feature = "graphics-lab")]
pub const TMUX_PENDING_SNAPSHOT: u64 = u64::MAX - 1;

/// Every tmux passthrough recipient was verified to be in a local terminal.
#[cfg(feature = "graphics-lab")]
pub const TMUX_LOCAL_FILE_CLIENT: u64 = 1 << 63;

/// Run a themed session in the caller's tmux pane. The packed client snapshot
/// contains cell width, height, a nonzero 31-bit incarnation, and locality in
/// increasing bit order. The two special snapshots are outside this layout.
/// The caller verifies the initial pane is in the primary screen with normal
/// margins and absolute addressing, with autowrap enabled, insert mode and
/// synchronized output disabled. The baseline may arrive concurrently with
/// child startup, before the first application output reaches the pane. A zero
/// snapshot withdraws the theme without affecting application traffic.
/// When publishing an asynchronous baseline, call the probe's
/// [completion notifier](TmuxBlankProbe::completion_notifier) after the store
/// to wake the relay immediately. Otherwise it checks at the next I/O event
/// or at the first-output deadline.
#[cfg(feature = "graphics-lab")]
pub fn run_tmux(
    program: &OsStr,
    args: &[OsString],
    theme: impl Into<OwnedThemeChoice>,
    clients: Arc<std::sync::atomic::AtomicU64>,
    blank_probe: Option<TmuxBlankProbe>,
) -> Result<SessionExit, SessionError> {
    let Ok(lease) = crate::graphics::id_lease::ImageIdLease::reserve() else {
        let mut exit = run(program, args)?;
        exit.diagnostics
            .push(SessionDiagnostic::GraphicsUnavailable);
        return Ok(exit);
    };
    let theme = theme.into();
    // Pane titles are native text. Only raster layers need an image ID.
    let badge_lease = theme
        .any(|candidate| candidate.badge.is_some())
        .then(crate::graphics::id_lease::ImageIdLease::reserve)
        .and_then(Result::ok);
    run_session(
        program,
        args,
        Some((
            theme,
            Surface::Tmux {
                clients: PaneClients::pending(clients),
                lease,
                badge_lease,
                blank_probe,
            },
        )),
    )
}

/// Keep the accepted baseline through startup replay. A later route update
/// (including a hidden pane) is processed by the normal client transition.
#[cfg(feature = "graphics-lab")]
struct PaneClients {
    current: Arc<std::sync::atomic::AtomicU64>,
    baseline: u64,
}

#[cfg(feature = "graphics-lab")]
impl PaneClients {
    fn pending(current: Arc<std::sync::atomic::AtomicU64>) -> Self {
        Self {
            current,
            baseline: TMUX_PENDING_SNAPSHOT,
        }
    }
}

#[cfg(feature = "graphics-lab")]
enum Surface {
    Direct {
        seed: u32,
        local_files: bool,
    },
    Tmux {
        clients: PaneClients,
        lease: crate::graphics::id_lease::ImageIdLease,
        badge_lease: Option<crate::graphics::id_lease::ImageIdLease>,
        blank_probe: Option<TmuxBlankProbe>,
    },
}

fn run_session(
    program: &OsStr,
    args: &[OsString],
    #[cfg(feature = "graphics-lab")] theme: Option<(OwnedThemeChoice, Surface)>,
) -> Result<SessionExit, SessionError> {
    if SESSION_STARTED.swap(true, Ordering::SeqCst) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a session has already been started in this process",
        ));
    }
    // kqueue cannot register the /dev/tty alias on macOS. Resolve the real tty
    // and open it independently so O_NONBLOCK never changes the shell's fd.
    let stdin = io::stdin();
    let tty_name = rustix::termios::ttyname(&stdin, Vec::new())
        .map_err(|e| context("resolve terminal", e.into()))?;
    let terminal = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(OsStr::from_bytes(tty_name.as_bytes()))
        .map_err(|e| context("open terminal", e))?;
    verify_stdio(&terminal).map_err(|e| context("validate terminal", e))?;
    let signals = SignalPipe::new().map_err(|e| context("register signals", e))?;
    let original = tcgetattr(&terminal).map_err(|e| context("read terminal modes", e.into()))?;
    let size = tcgetwinsize(&terminal).map_err(|e| context("read terminal size", e.into()))?;
    let pty = rustix_openpty::openpty(Some(&original), Some(&size))
        .map_err(|e| context("open child PTY", e.into()))?;
    let master = File::from(pty.controller);
    set_nonblocking(master.as_raw_fd())?;
    #[cfg(feature = "graphics-lab")]
    let mut mode = None;
    #[cfg(feature = "graphics-lab")]
    let mut cell_dimensions = None;
    #[cfg(feature = "graphics-lab")]
    let mut startup_input = Vec::new();
    #[cfg(feature = "graphics-lab")]
    if matches!(
        theme.as_ref().map(|(_, surface)| surface),
        Some(Surface::Direct { .. })
    ) {
        mode = Some(
            TerminalMode::new(&terminal, original.clone())
                .map_err(|e| context("enter raw terminal", e))?,
        );
        owned::reset(&terminal).map_err(|e| context("initialize owned terminal", e))?;
        (cell_dimensions, startup_input) = owned_geometry::measure(&terminal)
            .map_err(|error| context("measure owned terminal cell pixels", error))?;
        // A resize while measuring changes the basis for the cell measurement.
        if tcgetwinsize(&terminal).ok().is_none_or(|current| {
            (
                current.ws_row,
                current.ws_col,
                current.ws_xpixel,
                current.ws_ypixel,
            ) != (size.ws_row, size.ws_col, size.ws_xpixel, size.ws_ypixel)
        }) {
            cell_dimensions = None;
        }
    }

    let (mut child, monitor) = crate::monitor::spawn(program, args, pty.user.into())
        .map_err(|e| context("spawn session monitor", e))?;
    let mut guard = ChildGuard {
        child: &mut child,
        reaped: None,
        monitor: &monitor,
        signals: &signals.read,
        master: Some(master),
    };
    #[cfg(not(feature = "graphics-lab"))]
    let mode = None;
    let mut mode = match mode {
        Some(mode) => mode,
        None => {
            TerminalMode::new(&terminal, original).map_err(|e| context("enter raw terminal", e))?
        }
    };
    let result = relay(
        &terminal,
        &mut mode,
        &signals,
        &mut guard,
        #[cfg(feature = "graphics-lab")]
        theme.map(|(theme, surface)| OwnedStart {
            theme,
            surface,
            size,
            cell_dimensions,
            startup_input,
        }),
    );
    with_restoration(result, mode.restore())
}

fn with_restoration(
    result: io::Result<SessionExit>,
    restored: io::Result<()>,
) -> io::Result<SessionExit> {
    let Err(error) = restored else {
        return result;
    };
    let restore_error = Some(context("restore terminal", error));
    match result {
        Ok(mut outcome) => {
            outcome.restore_error = restore_error;
            outcome
                .diagnostics
                .push(SessionDiagnostic::TerminalRestoreFailed);
            Ok(outcome)
        }
        Err(failure) => {
            let attach = |primary: io::Error| {
                let kind = primary.kind();
                let mut detail = primary
                    .downcast::<SessionIoError>()
                    .unwrap_or_else(|source| SessionIoError {
                        operation: "relay session",
                        source,
                        monitor_status: None,
                        restore_error: None,
                    });
                detail.restore_error = restore_error;
                io::Error::new(kind, detail)
            };
            #[cfg(feature = "graphics-lab")]
            let failure = match failure.downcast::<PresentationFailure>() {
                Ok(mut presentation) => {
                    presentation.source = attach(presentation.source);
                    return Err(io::Error::new(presentation.source.kind(), presentation));
                }
                Err(primary) => primary,
            };
            Err(attach(failure))
        }
    }
}

/// Static operation labels are safe to log. Source error text can contain
/// application data and is for display at the restored terminal only.
#[derive(Debug)]
pub struct SessionIoError {
    pub operation: &'static str,
    pub source: io::Error,
    pub monitor_status: Option<ExitStatus>,
    pub restore_error: Option<io::Error>,
}

impl std::fmt::Display for SessionIoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.operation, self.source)
    }
}

impl std::error::Error for SessionIoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

fn context(operation: &'static str, source: io::Error) -> io::Error {
    io::Error::new(
        source.kind(),
        SessionIoError {
            operation,
            source,
            monitor_status: None,
            restore_error: None,
        },
    )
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

#[cfg(test)]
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
            reset_child_signals()?;
            Ok(())
        });
    }
    spawn_test_child(&mut command)
}

#[cfg(test)]
fn spawn_test_child(command: &mut Command) -> io::Result<Child> {
    // Exclude cache fixtures only until exec closes inherited descriptors.
    #[cfg(feature = "assets")]
    let _guard = crate::assets::store::CACHE_TEST_FORK_GUARD.write().unwrap();
    command.spawn()
}

// SAFETY contract: called only in an async-signal-safe pre_exec callback.
pub(super) unsafe fn reset_child_signals() -> io::Result<()> {
    for signal in [
        SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGTSTP, SIGTTIN, SIGTTOU, SIGPIPE, SIGCHLD,
    ] {
        // SAFETY: signal disposition is changed in the single-threaded fork child.
        if unsafe { libc::signal(signal, libc::SIG_DFL) } == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: initialized sigset storage is passed to async-signal-safe functions.
    let mut mask = unsafe { std::mem::zeroed() };
    // SAFETY: mask is valid storage, no references to shared parent state.
    if unsafe {
        libc::sigemptyset(&mut mask) == -1
            || libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut()) == -1
    } {
        return Err(io::Error::last_os_error());
    }
    Ok(())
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

pub(super) struct SignalPipe {
    pub(super) read: UnixStream,
    flags: Vec<(i32, Arc<AtomicBool>)>,
    ids: Vec<signal_hook::SigId>,
    defaults: Arc<AtomicBool>,
}
impl SignalPipe {
    pub(super) fn new() -> io::Result<Self> {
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
    pub(super) fn pending(&self) -> Vec<i32> {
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

// The worker may retain an Arc<Poller> beyond relay. Register private duplicates
// so unregistering never depends on Poller destruction or borrowed FD lifetime.
// Only four session sources exist; keys are the fixed constants above.
struct PollerSources {
    poller: Arc<Poller>,
    sources: [Option<OwnedFd>; 4],
}
impl PollerSources {
    fn new(poller: Arc<Poller>) -> Self {
        Self {
            poller,
            sources: std::array::from_fn(|_| None),
        }
    }

    fn add(&mut self, source: BorrowedFd<'_>, event: Event) -> io::Result<()> {
        let slot = self
            .sources
            .get_mut(event.key.wrapping_sub(1))
            .ok_or(io::ErrorKind::InvalidInput)?;
        if slot.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        *slot = Some(source.try_clone_to_owned()?);
        let owned = slot.as_ref().ok_or(io::ErrorKind::NotFound)?;
        // SAFETY: this guard owns the registered descriptor. finish/Drop deletes
        // it before close; an uncertain delete retains the descriptor permanently.
        // Store it before add because a backend can partially register then fail.
        if let Err(error) = unsafe { self.poller.add(owned, event) } {
            return match self.finish() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(io::Error::new(
                    error.kind(),
                    format!("{error}; poll source cleanup failed: {cleanup}"),
                )),
            };
        }
        Ok(())
    }

    fn rearm(&self, event: Event) -> io::Result<()> {
        // Poller is one-shot. On Linux even an empty interest mask rearms
        // EPOLLHUP, spinning on a closed peer while the outer writer stalls.
        // An earlier arm may still fire once. Dispatch checks current interest.
        if !event.readable && !event.writable {
            return Ok(());
        }
        let source = self
            .sources
            .get(event.key.wrapping_sub(1))
            .and_then(Option::as_ref)
            .ok_or_else(|| context("update poll interest", io::ErrorKind::NotFound.into()))?;
        self.poller
            .modify(source, event)
            .map_err(|e| context("update poll interest", e))
    }

    fn wait(&self, events: &mut Events, deadline: Option<Instant>) -> io::Result<()> {
        events.clear();
        let timeout = deadline.map(|end| end.saturating_duration_since(Instant::now()));
        match self.poller.wait(events, timeout) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                events.clear();
                Ok(())
            }
            Err(e) => Err(context("wait for events", e)),
        }
    }

    fn wait_for_report(&self, events: &mut Events, deadline: Instant) -> io::Result<bool> {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        self.rearm(Event::readable(MONITOR))?;
        self.wait(events, Some(deadline))?;
        // Even a timeout gets one last nonblocking receive before giving up.
        Ok(true)
    }

    fn finish(&mut self) -> io::Result<()> {
        let mut first_error = None;
        for source in &mut self.sources {
            if let Some(source) = source.take()
                && let Err(error) = release_poll_source(source, |fd| self.poller.delete(fd))
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}
impl Drop for PollerSources {
    fn drop(&mut self) {
        // Normal return reports finish's error. This fallback cannot panic or
        // close a still-registered descriptor during unwinding/early return.
        let _ = self.finish();
    }
}

fn release_poll_source(
    source: OwnedFd,
    delete: impl FnOnce(BorrowedFd<'_>) -> io::Result<()>,
) -> io::Result<()> {
    if let Err(error) = delete(source.as_fd()) {
        // Do not recycle this descriptor number while another Arc can keep the
        // registration alive. At most four descriptors can be retained per
        // one-shot Session. This bounded leak is safer than violating add's
        // lifetime contract; it is reported on the normal finish path.
        std::mem::forget(source);
        return Err(error);
    }
    Ok(())
}

// Raw receipt can lead actual terminal output while the bounded queue waits.
// Syntax state is observational only; neither side authorizes decoration.
#[derive(Default)]
struct OutputObservation {
    #[cfg(feature = "graphics-lab")]
    received: crate::observation::TerminalObservation,
    #[cfg(feature = "graphics-lab")]
    committed: crate::observation::TerminalObservation,
}
impl OutputObservation {
    fn new(terminal: &File) -> Self {
        #[cfg(feature = "graphics-lab")]
        {
            // Observation setup must not turn a failed geometry read into an
            // application failure. Invalid/unknown geometry disables prediction.
            let (rows, columns) = tcgetwinsize(terminal)
                .map(|size| (size.ws_row, size.ws_col))
                .unwrap_or((0, 0));
            Self {
                received: crate::observation::TerminalObservation::new(rows, columns),
                committed: crate::observation::TerminalObservation::new(rows, columns),
            }
        }
        #[cfg(not(feature = "graphics-lab"))]
        {
            let _ = terminal;
            Self::default()
        }
    }

    fn resize(&mut self, rows: u16, columns: u16) {
        #[cfg(feature = "graphics-lab")]
        {
            self.received.resize(rows, columns);
            self.committed.resize(rows, columns);
        }
        #[cfg(not(feature = "graphics-lab"))]
        let _ = (rows, columns);
    }

    fn received(&mut self, bytes: &[u8]) {
        #[cfg(feature = "graphics-lab")]
        self.received.advance(bytes);
        #[cfg(not(feature = "graphics-lab"))]
        let _ = bytes;
    }
    fn committed(&mut self, bytes: &[u8]) {
        #[cfg(feature = "graphics-lab")]
        self.committed.advance(bytes);
        #[cfg(not(feature = "graphics-lab"))]
        let _ = bytes;
    }
}

// This is the terminal's only dispatch point. A started graphics envelope
// excludes application output until completion; input forwarding remains separate.
#[derive(Default)]
struct TerminalWriter {
    #[cfg(feature = "graphics-lab")]
    graphics: output::TransactionWriter,
}

enum TerminalAttempt {
    Application(io::Result<()>),
    #[cfg(feature = "graphics-lab")]
    Graphics(output::Outcome),
}
impl TerminalAttempt {
    // Ordinary run has no graphics admission, so no image ledger to advance.
    // Fixture/future authorized callers must match the full Graphics outcome:
    // discarding its Sent/Failed token is not a valid image acknowledgment.
    fn result(self) -> io::Result<()> {
        match self {
            Self::Application(result) => {
                result.map_err(|e| context("write application output to terminal", e))
            }
            #[cfg(feature = "graphics-lab")]
            Self::Graphics(output::Outcome::Failed { error, .. }) => {
                Err(context("write graphics to terminal", error))
            }
            #[cfg(feature = "graphics-lab")]
            Self::Graphics(output::Outcome::Poisoned) => Err(context(
                "write graphics to terminal",
                io::Error::other("terminal graphics writer is poisoned"),
            )),
            #[cfg(feature = "graphics-lab")]
            Self::Graphics(_) => Ok(()),
        }
    }
}
/// Permission for a new envelope at the current committed output boundary.
/// Removal does not require a live scene lease. It still requires transport
/// permission and resource ownership at a legal boundary.
#[derive(Clone, Copy)]
enum GraphicsAdmission {
    Closed,
    #[cfg(feature = "graphics-lab")]
    RemovalOnly,
    #[cfg(feature = "graphics-lab")]
    Open,
}

impl TerminalWriter {
    #[cfg(feature = "graphics-lab")]
    fn graphics_next(&self, queue_empty: bool, admission: GraphicsAdmission) -> bool {
        if self.graphics.is_started() {
            return true;
        }
        match admission {
            GraphicsAdmission::Closed => false,
            GraphicsAdmission::RemovalOnly => self.graphics.is_removal(),
            GraphicsAdmission::Open => {
                self.graphics.is_removal() || (queue_empty && self.graphics.has_pending())
            }
        }
    }

    fn needs_write(&self, queue: &VecDeque<u8>, admission: GraphicsAdmission) -> bool {
        #[cfg(feature = "graphics-lab")]
        if self.graphics_next(queue.is_empty(), admission) {
            return true;
        }
        #[cfg(not(feature = "graphics-lab"))]
        let _ = admission;
        !queue.is_empty()
    }

    // Each write attempt needs current caller-owned permission. Parser ground
    // state alone does not establish a legal boundary or resource ownership.
    // Finishing an envelope only reports bytes sent. The caller still needs
    // protocol evidence before recording that the terminal removed a resource.
    fn write_once(
        &mut self,
        queue: &mut VecDeque<u8>,
        admission: GraphicsAdmission,
        write: impl FnOnce(&[u8]) -> io::Result<usize>,
        observe_application: impl FnMut(&[u8]),
    ) -> TerminalAttempt {
        #[cfg(feature = "graphics-lab")]
        if self.graphics.is_poisoned() || self.graphics_next(queue.is_empty(), admission) {
            return TerminalAttempt::Graphics(self.graphics.write_once(write, |_| {}));
        }
        #[cfg(not(feature = "graphics-lab"))]
        let _ = admission;
        TerminalAttempt::Application(write_queue_with(queue, write, observe_application))
    }
}

fn resize_child(
    master: &File,
    size: rustix::termios::Winsize,
    observation: &mut OutputObservation,
) -> io::Result<()> {
    observation.resize(size.ws_row, size.ws_col);
    tcsetwinsize(master, size).map_err(|e| context("resize child PTY", e.into()))?;
    Ok(())
}

#[cfg(feature = "graphics-lab")]
struct OwnedStart {
    theme: OwnedThemeChoice,
    surface: Surface,
    size: rustix::termios::Winsize,
    cell_dimensions: Option<(u16, u16)>,
    startup_input: Vec<u8>,
}

#[cfg(feature = "graphics-lab")]
#[derive(Default)]
struct ThemeStartup {
    waiting: Option<OwnedStart>,
    grace: Option<Instant>,
    unavailable: bool,
}

#[cfg(feature = "graphics-lab")]
impl ThemeStartup {
    // The pane-mode proof must precede the first outer write. Bound only that
    // hold by the D61 candidate p99 budget (docs/evidence/tmux-pane-2026-11-28).
    const FIRST_OUTPUT_GRACE: Duration = Duration::from_millis(16);

    fn new(waiting: Option<OwnedStart>, poller: &Arc<Poller>) -> Self {
        let startup = Self {
            waiting,
            ..Self::default()
        };
        // Bind before reading the snapshot. An earlier completion is visible
        // in ready(), a later one can wake the relay even if the child is idle.
        if let Some(probe) = startup.tmux_probe() {
            probe.bind(poller);
        }
        startup
    }

    fn tmux_probe(&self) -> Option<&TmuxBlankProbe> {
        match &self.waiting.as_ref()?.surface {
            Surface::Tmux { blank_probe, .. } => blank_probe.as_ref(),
            Surface::Direct { .. } => None,
        }
    }

    /// Allow a brief concurrent baseline check after the first application
    /// output arrives. Until then the child and input relay proceed normally.
    fn ready(&mut self, output_waiting: bool, now: Instant) -> Option<OwnedStart> {
        let start = self.waiting.as_mut()?;
        if let Surface::Tmux { clients, .. } = &mut start.surface {
            let mut snapshot = clients.current.load(Ordering::Acquire);
            if snapshot == TMUX_PENDING_SNAPSHOT {
                if !output_waiting {
                    return None;
                }
                let deadline = *self.grace.get_or_insert(now + Self::FIRST_OUTPUT_GRACE);
                if now < deadline {
                    return None;
                }
                snapshot = clients
                    .current
                    .compare_exchange(
                        TMUX_PENDING_SNAPSHOT,
                        0,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .err()
                    .unwrap_or(0);
            }
            self.grace = None;
            if matches!(snapshot, 0 | TMUX_HIDDEN_SNAPSHOT) {
                self.unavailable = true;
                self.waiting = None;
                return None;
            }
            clients.baseline = snapshot;
        }
        self.waiting.take()
    }
}

fn relay(
    terminal: &File,
    mode: &mut TerminalMode<'_>,
    signals: &SignalPipe,
    guard: &mut ChildGuard<'_>,
    #[cfg(feature = "graphics-lab")] theme: Option<OwnedStart>,
) -> io::Result<SessionExit> {
    use crate::monitor::{EXITED, FAILED, STARTED, STOPPED};
    let master = guard
        .master
        .as_ref()
        .expect("live session owns its PTY master");
    let monitor = guard.monitor;
    let (pid, reaped) = (guard.child.id(), &mut guard.reaped);
    let poller = Arc::new(Poller::new().map_err(|e| context("create session poller", e))?);
    let mut sources = PollerSources::new(poller.clone());
    for (fd, key, operation) in [
        (terminal.as_fd(), TERMINAL, "poll terminal"),
        (master.as_fd(), CHILD, "poll child"),
        (signals.read.as_fd(), SIGNAL, "poll signals"),
        (monitor.socket.as_fd(), MONITOR, "poll monitor"),
    ] {
        sources
            .add(fd, Event::readable(key))
            .map_err(|e| context(operation, e))?;
    }
    let mut events = Events::new();
    let mut input = VecDeque::with_capacity(CAPACITY);
    let mut output = VecDeque::with_capacity(CAPACITY);
    let mut observation = OutputObservation::new(terminal);
    let mut writer = TerminalWriter::default();
    #[cfg(feature = "graphics-lab")]
    let mut startup = ThemeStartup::new(theme, &poller);
    #[cfg(feature = "graphics-lab")]
    let mut owned = None::<owned::Owned>;
    #[cfg(feature = "graphics-lab")]
    let mut no_application = VecDeque::new();
    let mut suspend_wait_since = None;
    let mut resume_generation = 0i32;
    #[cfg(feature = "graphics-lab")]
    let mut join_until = None::<Instant>;
    let mut master_open = true;
    let mut input_open = true;
    let mut monitor_open = true;
    let mut status = None;
    let mut child_write_error = None;
    let mut drain_deadline = None;
    let mut disconnected = false;
    let mut check_disconnect = |_: &io::Error| disconnected = terminal_hung_up(terminal);
    let terminal_size =
        || tcgetwinsize(terminal).map_err(|e| context("read terminal size", e.into()));
    // None requests hangup handling after the poll sources are released.
    let result = (|| {
        loop {
            #[cfg(feature = "graphics-lab")]
            if let Some(start) = startup.ready(!output.is_empty(), Instant::now()) {
                let mut presenter = match start.surface {
                    Surface::Direct { seed, local_files } => owned::Owned::with_worker(
                        start.theme,
                        start.size,
                        start.cell_dimensions,
                        seed,
                        poller.clone(),
                        local_files,
                    ),
                    Surface::Tmux {
                        clients,
                        lease,
                        badge_lease,
                        blank_probe,
                    } => {
                        use crate::observation::TerminalObservation;
                        let size = tcgetwinsize(terminal).unwrap_or(start.size);
                        // A split can finish propagating while the baseline
                        // probe and child startup overlap. Keep the child PTY
                        // in step before any queued output reaches the pane.
                        if (size.ws_row, size.ws_col, size.ws_xpixel, size.ws_ypixel)
                            != (
                                start.size.ws_row,
                                start.size.ws_col,
                                start.size.ws_xpixel,
                                start.size.ws_ypixel,
                            )
                        {
                            if let Some(probe) = &blank_probe {
                                probe.hint_resize();
                            }
                            tcsetwinsize(master, size)
                                .map_err(|e| context("resize child PTY", e.into()))?;
                        }
                        observation.received =
                            TerminalObservation::new_tmux(size.ws_row, size.ws_col);
                        observation.committed =
                            TerminalObservation::new_tmux(size.ws_row, size.ws_col);
                        // Pending startup held every outer write. Replay only
                        // the received prefix into the seeded prediction.
                        for bytes in output.make_contiguous().chunks(CHUNK) {
                            observation.received(bytes);
                        }
                        owned::Owned::new_tmux(
                            start.theme,
                            size,
                            clients,
                            lease,
                            badge_lease,
                            blank_probe,
                            poller.clone(),
                        )
                    }
                };
                presenter.forward_startup_input(&start.startup_input, &mut input);
                if status.is_some() {
                    presenter.revoke(&mut writer, owned::RevokeReason::ChildExit);
                } else if suspend_wait_since.is_some() {
                    presenter.revoke(&mut writer, owned::RevokeReason::Suspend);
                }
                owned = Some(presenter);
            }
            // Read all bounded control reports before inspecting monitor exit.
            for _ in 0..MAX_MONITOR_REPORTS_PER_TURN {
                if !monitor_open {
                    break;
                }
                let report = match monitor.receive() {
                    Ok(report) => report,
                    Err(e) if monitor_disconnected(&e) => {
                        monitor_open = false;
                        None
                    }
                    Err(e) => return Err(context("read monitor", e)),
                };
                let Some((kind, value)) = report else {
                    break;
                };
                match kind {
                    STARTED => {}
                    // A stop observed before the monitor handled our last
                    // CONT can arrive after we resumed. Only a new stop
                    // should suspend us again.
                    STOPPED if value != resume_generation => continue,
                    STOPPED => {
                        if terminal_hung_up(terminal) {
                            return Ok(None);
                        }
                        // A stop report can be queued while this relay itself
                        // is stopped. Process any later EXITED or host CONT
                        // before deciding whether we still need to suspend.
                        suspend_wait_since.get_or_insert_with(Instant::now);
                        #[cfg(feature = "graphics-lab")]
                        if let Some(owned) = &mut owned {
                            owned.revoke(&mut writer, owned::RevokeReason::Suspend);
                        }
                    }
                    EXITED => {
                        status = Some(ExitStatus::from_raw(value));
                        suspend_wait_since = None;
                        drain_deadline = Some(Instant::now() + OUTPUT_DRAIN_LIMIT);
                        #[cfg(feature = "graphics-lab")]
                        if let Some(owned) = &mut owned {
                            owned.revoke(&mut writer, owned::RevokeReason::ChildExit);
                        }
                        input.clear();
                    }
                    FAILED => {
                        return Err(context(
                            "start application",
                            io::Error::from_raw_os_error(value),
                        ));
                    }
                    _ => return Err(context("read monitor", io::ErrorKind::InvalidData.into())),
                }
            }
            // A failed input write can race with a fragmented EXITED or a
            // burst of earlier reports. Never retry the failed descriptor.
            // Wait only for the monitor, without extending the grace on
            // partial reads. EXITED starts its own normal tail drain.
            if status.is_none()
                && let Some((deadline, error)) = child_write_error.take()
            {
                if !monitor_open || !sources.wait_for_report(&mut events, deadline)? {
                    return Err(error);
                }
                child_write_error = Some((deadline, error));
                continue;
            }
            // Drain the wakeup before waitpid so a later SIGCHLD stays
            // readable if the monitor exits between this check and poll.
            let pending_signals = signals.pending();
            check_monitor(pid, reaped, monitor_open, status)?;
            #[cfg(feature = "graphics-lab")]
            {
                observation.received.catch_up();
                observation.committed.catch_up();
            }
            // Consume application outcome reports before sending new commands:
            // a late host signal must not overwrite an already queued exit.
            for signal in pending_signals {
                if status.is_some() {
                    if signal == SIGHUP && terminal_hung_up(terminal) {
                        input_open = false;
                    }
                    continue;
                }
                match signal {
                    SIGCHLD => {}
                    SIGHUP if terminal_hung_up(terminal) => return Ok(None),
                    SIGWINCH => {
                        let size = terminal_size().inspect_err(&mut check_disconnect)?;
                        #[cfg(feature = "graphics-lab")]
                        if let Some(owned) = &mut owned {
                            owned.resize(size, &mut writer);
                        } else if let Some(probe) = startup.tmux_probe() {
                            // The initial observation may still describe the
                            // single pane that existed before this split.
                            probe.hint_resize();
                        }
                        resize_child(master, size, &mut observation)?;
                    }
                    SIGCONT => {
                        suspend_wait_since = None;
                        #[cfg(feature = "graphics-lab")]
                        if let Some(owned) = &mut owned {
                            owned.revoke(&mut writer, owned::RevokeReason::Resume);
                        } else if let Some(probe) = startup.tmux_probe() {
                            probe.hint_resize();
                        }
                        mode.enter()
                            .inspect_err(&mut check_disconnect)
                            .map_err(|e| context("resume terminal", e))?;
                        resize_child(
                            master,
                            terminal_size().inspect_err(&mut check_disconnect)?,
                            &mut observation,
                        )?;
                        resume_generation = resume_generation.wrapping_add(1);
                        monitor
                            .resume(resume_generation)
                            .map_err(|e| context("resume application", e))?;
                    }
                    // Wait for the actual application stop report before stopping
                    // the wrapper: applications may catch or ignore SIGTSTP.
                    other => monitor
                        .signal(other)
                        .map_err(|e| context("forward signal", e))?,
                }
            }
            #[cfg(feature = "graphics-lab")]
            if let Some(owned) = &mut owned {
                owned.release_input(&mut input, &mut writer);
                if join_until.is_some_and(|end| {
                    Instant::now() >= end
                        || !master_open
                        || !owned.may_join_application()
                        || !observation.received.awaiting_batch_end()
                }) {
                    join_until = None;
                    owned.app_bytes(output.make_contiguous(), &observation.received, &mut writer);
                }
                owned.retry_geometry(terminal);
                owned.tick(&mut writer, &observation.committed, output.is_empty());
            }
            #[cfg(feature = "graphics-lab")]
            let suspend_deadline = suspend_wait_since
                .and_then(|since| owned.as_mut()?.tmux_suspend_deadline(since, &mut writer));
            #[cfg(not(feature = "graphics-lab"))]
            let cleanup_pending = false;
            #[cfg(feature = "graphics-lab")]
            // A timed-out cleanup must not delay exit or suspension unless
            // the writer already owes the terminal a complete envelope.
            let cleanup_pending = writer.graphics.is_started()
                || owned.as_ref().is_some_and(owned::Owned::has_cleanup);
            if suspend_wait_since.is_some() && !cleanup_pending && monitor_open && reaped.is_none()
            {
                if terminal_hung_up(terminal) {
                    return Ok(None);
                }
                suspend(mode).inspect_err(&mut check_disconnect)?;
                suspend_wait_since = None;
                // Consume the registered SIGCONT before polling again. It
                // owns the resize and the single application resume request.
                continue;
            }
            if let Some((exit, deadline)) = status.zip(drain_deadline)
                && let Some(outcome) = SessionExit::after_drain(
                    exit,
                    !cleanup_pending && !master_open && output.is_empty() && reaped.is_some(),
                    deadline,
                    Instant::now(),
                )
            {
                return Ok(Some(outcome));
            }
            let may_read = status.is_none() && input_open && input.len() < CAPACITY;
            let queued = &output;
            let admission = GraphicsAdmission::Closed;
            let next_deadline = drain_deadline;
            #[cfg(feature = "graphics-lab")]
            let (may_read, queued, admission, next_deadline) = if let Some(owned) = &owned {
                (
                    input_open && owned.can_read(&input, status.is_some()),
                    if join_until.is_some() || owned.hold_application() {
                        &no_application
                    } else {
                        &output
                    },
                    owned.admission(&observation.committed),
                    [
                        drain_deadline,
                        owned.deadline(),
                        join_until,
                        suspend_deadline,
                    ]
                    .into_iter()
                    .flatten()
                    .min(),
                )
            } else {
                (
                    may_read,
                    if startup.waiting.is_some() {
                        &no_application
                    } else {
                        queued
                    },
                    admission,
                    [next_deadline, startup.grace].into_iter().flatten().min(),
                )
            };
            #[cfg(feature = "graphics-lab")]
            let next_deadline =
                if observation.received.has_pending() || observation.committed.has_pending() {
                    Some(Instant::now())
                } else {
                    next_deadline
                };
            let may_write = writer.needs_write(queued, admission);
            sources.rearm(Event::new(TERMINAL, may_read, may_write))?;
            let may_read_child = master_open && output.len() < CAPACITY;
            #[cfg(feature = "graphics-lab")]
            let may_read_child = may_read_child
                && (join_until.is_some()
                    || owned
                        .as_ref()
                        .is_none_or(|owned| owned.can_read_application(output.is_empty())));
            let waiting_to_write = status.is_none() && !input.is_empty();
            sources.rearm(Event::new(CHILD, may_read_child, waiting_to_write))?;
            sources.rearm(Event::readable(SIGNAL))?;
            sources.rearm(Event::new(MONITOR, monitor_open, false))?;
            sources.wait(&mut events, next_deadline)?;
            // A queued EXITED takes precedence over a same-turn PTY write
            // even in transparent sessions. Owned surfaces must also
            // reconcile resize and suspension before using any readiness.
            if monitor_open && events.iter().any(|e| e.readable && e.key == MONITOR) {
                continue;
            }
            #[cfg(feature = "graphics-lab")]
            if owned.is_some() && events.iter().any(|e| e.readable && e.key == SIGNAL) {
                continue;
            }
            if events.iter().any(|e| e.key == TERMINAL && e.readable) && may_read {
                let read_plain = |input: &mut VecDeque<u8>| {
                    read_queue(terminal.as_raw_fd(), input, |_| {}).map(|n| n == Some(0))
                };
                #[cfg(feature = "graphics-lab")]
                let read = match &mut owned {
                    Some(owned) => owned.read_input(
                        terminal.as_raw_fd(),
                        &mut input,
                        &mut writer,
                        status.is_some(),
                    ),
                    None => read_plain(&mut input),
                };
                #[cfg(not(feature = "graphics-lab"))]
                let read = read_plain(&mut input);
                if read
                    .inspect_err(&mut check_disconnect)
                    .map_err(|e| context("read terminal", e))?
                {
                    input_open = false;
                    if status.is_none() {
                        return Ok(None);
                    }
                }
            }
            // New input had no write interest at poll time. Try the nonblocking
            // master once before observing output. A blocked or partial write
            // leaves the suffix queued for writable readiness as usual.
            if status.is_none()
                && !input.is_empty()
                && (!waiting_to_write || events.iter().any(|e| e.key == CHILD && e.writable))
                && let Err(error) = write_queue(master.as_raw_fd(), &mut input, |_| {})
            {
                child_write_error = Some((
                    Instant::now() + EXIT_REPORT_GRACE,
                    context("write child PTY", error),
                ));
                continue;
            }
            let terminal_writable =
                may_write && events.iter().any(|e| e.key == TERMINAL && e.writable);
            let child_readable =
                may_read_child && events.iter().any(|e| e.key == CHILD && e.readable);
            #[cfg(feature = "graphics-lab")]
            let staged = writer.graphics.unstarted();
            #[cfg(feature = "graphics-lab")]
            let defer_read = child_readable
                && owned.as_mut().is_some_and(|owned| {
                    owned.defer_application_read(&writer, terminal_writable, output.is_empty())
                });
            #[cfg(feature = "graphics-lab")]
            let child_readable = child_readable && !defer_read;
            if child_readable {
                let read_limit = CHUNK;
                #[cfg(feature = "graphics-lab")]
                let read_limit = if join_until.is_some() {
                    CHUNK - output.len()
                } else {
                    read_limit
                };
                #[cfg(feature = "graphics-lab")]
                let batch_unstarted = join_until.is_some() || output.is_empty();
                match read_queue_with(
                    &mut output,
                    |bytes| {
                        let size = bytes.len().min(read_limit);
                        raw_read(master.as_raw_fd(), &mut bytes[..size])
                    },
                    |bytes| observation.received(bytes),
                ) {
                    #[cfg(feature = "graphics-lab")]
                    Ok(Some(n)) if n != 0 && batch_unstarted => {
                        if let Some(owned) = &mut owned {
                            // A read can end between synchronized redraw writes.
                            // Keep that batch off the terminal until its end can
                            // be checked against the live placement. If time or
                            // space runs out, the normal withdrawal path runs
                            // before forwarding any of its bytes.
                            if owned.may_join_application()
                                && output.len() < CHUNK
                                && observation.received.awaiting_batch_end()
                            {
                                join_until.get_or_insert_with(|| {
                                    Instant::now() + SYNCHRONIZED_JOIN_LIMIT
                                });
                            } else {
                                join_until = None;
                                owned.app_bytes(
                                    output.make_contiguous(),
                                    &observation.received,
                                    &mut writer,
                                );
                            }
                        }
                    }
                    Ok(Some(0)) => master_open = false,
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => master_open = false,
                    Err(e) => return Err(context("read child PTY", e)),
                    _ => {}
                }
            }
            if terminal_writable {
                #[cfg(feature = "graphics-lab")]
                if startup.waiting.is_some() {
                    continue;
                }
                #[cfg(feature = "graphics-lab")]
                if let Some(owned) = &mut owned {
                    if join_until.is_some() {
                        continue;
                    }
                    owned.tick(&mut writer, &observation.committed, output.is_empty());
                    owned.refresh_geometry(terminal, &mut writer);
                    // A route update in tick can replace the staged request.
                    if defer_read && writer.graphics.unstarted() != staged {
                        continue;
                    }
                    let admission = owned.admission(&observation.committed);
                    let target = if owned.hold_application() {
                        &mut no_application
                    } else {
                        &mut output
                    };
                    let attempt = writer.write_once(
                        target,
                        admission,
                        |bytes| raw_write(terminal.as_raw_fd(), bytes),
                        |bytes| {
                            observation.committed(bytes);
                            owned.committed(bytes);
                        },
                    );
                    match attempt {
                        TerminalAttempt::Graphics(output::Outcome::Sent(operation)) => {
                            owned.written(operation);
                            // A partial frame can take longer than the cleanup
                            // budget to drain. Give the next unsent removal a
                            // chance to use the newly writable terminal.
                            if let Some(since) = &mut suspend_wait_since {
                                *since = Instant::now();
                            }
                        }
                        other => other.result().inspect_err(&mut check_disconnect)?,
                    }
                    continue;
                }
                writer
                    .write_once(
                        &mut output,
                        GraphicsAdmission::Closed,
                        |bytes| raw_write(terminal.as_raw_fd(), bytes),
                        |bytes| observation.committed(bytes),
                    )
                    .result()
                    .inspect_err(&mut check_disconnect)?;
            }
        }
    })();
    let cleanup = sources.finish();
    let result = match (result, status) {
        (Ok(Some(exit)), _) => Ok(exit),
        (Ok(None), _) => guard.hangup(),
        (Err(error), Some(exit)) => {
            let mut outcome = SessionExit::new(exit);
            outcome.transport_failed(error);
            Ok(outcome)
        }
        // A terminal write can race ahead of the hangup signal.
        (Err(error), None) if monitor_open && disconnected => guard.hangup().map(|mut exit| {
            exit.transport_failed(error);
            exit
        }),
        (Err(error), None) => Err(error),
    };
    let result = result.map(|mut outcome| {
        outcome.terminal_hangup |= disconnected || !input_open;
        if let Some((_, error)) = child_write_error {
            outcome.transport_failed(error);
        }
        if let Err(error) = cleanup {
            outcome.transport_failed(context("unregister poll sources", error));
        }
        outcome
    });
    #[cfg(feature = "graphics-lab")]
    let result = (|| {
        let mut outcome = match result {
            Ok(outcome) => outcome,
            Err(source) => {
                let Some(owned) = owned else {
                    return Err(source);
                };
                let (_, summary) = owned.finish_session(false);
                return Err(io::Error::new(
                    source.kind(),
                    PresentationFailure { source, summary },
                ));
            }
        };
        if startup.unavailable {
            outcome
                .diagnostics
                .push(SessionDiagnostic::GraphicsUnavailable);
        }
        if let Some(owned) = owned {
            let (warnings, summary) = owned.finish_session(outcome.code() == Some(0));
            outcome.diagnostics.extend(warnings);
            outcome.owned = Some(summary);
        }
        Ok(outcome)
    })();
    result
}

fn suspend(mode: &mut TerminalMode<'_>) -> io::Result<()> {
    mode.restore().map_err(|e| context("restore terminal", e))?;
    // SAFETY: stopping our own process lets the outer shell regain the terminal.
    if unsafe { libc::kill(libc::getpid(), SIGSTOP) } == -1 {
        return Err(context("suspend session", io::Error::last_os_error()));
    }
    mode.enter().map_err(|e| context("resume terminal", e))
}

pub(super) fn retryable_io(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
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
fn read_queue(
    fd: RawFd,
    queue: &mut VecDeque<u8>,
    observe: impl FnMut(&[u8]),
) -> io::Result<Option<usize>> {
    read_queue_with(queue, |bytes| raw_read(fd, bytes), observe)
}

fn read_queue_with(
    queue: &mut VecDeque<u8>,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    mut observe: impl FnMut(&[u8]),
) -> io::Result<Option<usize>> {
    let mut bytes = [0; CHUNK];
    let available = CHUNK.min(CAPACITY - queue.len());
    if available == 0 {
        return Ok(None);
    }
    match read(&mut bytes[..available]) {
        Ok(n) if n <= available => {
            queue.extend(&bytes[..n]);
            if n != 0 {
                observe(&bytes[..n]);
            }
            Ok(Some(n))
        }
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if retryable_io(&e) => Ok(None),
        Err(e) => Err(e),
    }
}
fn write_queue(fd: RawFd, queue: &mut VecDeque<u8>, observe: impl FnMut(&[u8])) -> io::Result<()> {
    write_queue_with(queue, |bytes| raw_write(fd, bytes), observe)
}

fn raw_write(fd: RawFd, bytes: &[u8]) -> io::Result<usize> {
    // SAFETY: valid descriptor and readable slice, bounded by its length.
    let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if n == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn write_queue_with(
    queue: &mut VecDeque<u8>,
    write: impl FnOnce(&[u8]) -> io::Result<usize>,
    observe: impl FnMut(&[u8]),
) -> io::Result<()> {
    let n = write_chunk(queue.as_slices().0, write, observe)?;
    queue.drain(..n);
    Ok(())
}

// PTY and graphics writes share a per-attempt budget. Only the accepted
// prefix reaches the observer. Empty buffers and retries make no progress.
fn write_chunk(
    bytes: &[u8],
    write: impl FnOnce(&[u8]) -> io::Result<usize>,
    mut observe: impl FnMut(&[u8]),
) -> io::Result<usize> {
    if bytes.is_empty() {
        return Ok(0);
    }
    let bytes = &bytes[..bytes.len().min(CHUNK)];
    match write(bytes) {
        Ok(0) => Err(io::ErrorKind::WriteZero.into()),
        Ok(n) if n <= bytes.len() => {
            observe(&bytes[..n]);
            Ok(n)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "write count exceeds supplied bytes",
        )),
        Err(e) if retryable_io(&e) => Ok(0),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "graphics-lab")]
    use crate::graphics::Transport;
    use std::io::{Read, Write};

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn pane_baseline_only_holds_the_first_output_and_cannot_reopen_after_timeout() {
        use crate::graphics::id_lease::ImageIdLease;
        use std::sync::atomic::AtomicU64;
        let visible = (1 << 32) | (20 << 16) | 10;
        for baseline in [Some(visible), Some(0), Some(TMUX_HIDDEN_SNAPSHOT), None] {
            let poller = Arc::new(Poller::new().unwrap());
            let clients = Arc::new(AtomicU64::new(TMUX_PENDING_SNAPSHOT));
            let (mut probe, requests, _results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            let notify = probe.completion_notifier();
            let start = OwnedStart {
                theme: OwnedThemeChoice::Random(Vec::new()),
                surface: Surface::Tmux {
                    clients: PaneClients::pending(clients.clone()),
                    lease: ImageIdLease::reserve().unwrap(),
                    badge_lease: None,
                    blank_probe: Some(probe),
                },
                size: rustix::termios::Winsize {
                    ws_row: 24,
                    ws_col: 80,
                    ws_xpixel: 800,
                    ws_ypixel: 480,
                },
                cell_dimensions: None,
                startup_input: Vec::new(),
            };
            let mut startup = ThemeStartup::new(Some(start), &poller);
            let now = Instant::now();
            assert!(startup.ready(false, now).is_none());
            assert!(startup.grace.is_none());
            assert!(startup.ready(true, now).is_none());
            let end = now + ThemeStartup::FIRST_OUTPUT_GRACE;
            assert!(
                startup
                    .ready(true, now + ThemeStartup::FIRST_OUTPUT_GRACE / 2)
                    .is_none()
            );
            assert_eq!(startup.grace, Some(end));
            // A startup resize must invalidate only image admission. The
            // first app write still uses its original deadline and baseline.
            let old = layout.begin_audit();
            startup.tmux_probe().unwrap().hint_resize();
            assert!(matches!(
                requests.try_recv(),
                Ok(TmuxObservationRequest::Route)
            ));
            let midway = now + ThemeStartup::FIRST_OUTPUT_GRACE / 2;
            if let Some(snapshot) = baseline {
                clients.store(snapshot, Ordering::Release);
                notify();
            }
            let ready = startup.ready(true, if baseline.is_none() { end } else { midway });
            assert_eq!(ready.is_some(), baseline == Some(visible));
            assert!(!layout.finish_audit(old));
            assert!(layout.finish_audit(layout.begin_audit()));
            assert_eq!(startup.unavailable, ready.is_none());
            assert!(startup.grace.is_none() && startup.waiting.is_none());
            if baseline.is_none() {
                assert_eq!(
                    clients.compare_exchange(
                        TMUX_PENDING_SNAPSHOT,
                        visible,
                        Ordering::AcqRel,
                        Ordering::Acquire
                    ),
                    Err(0)
                );
                assert!(startup.ready(true, end).is_none());
            }
        }
    }

    pub(super) fn backpressured_socket() -> (UnixStream, UnixStream) {
        let (socket, terminal) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        terminal.set_nonblocking(true).unwrap();
        let send_buffer: libc::c_int = 4096;
        assert_eq!(
            // SAFETY: socket and integer option storage are valid for this call.
            unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&send_buffer as *const libc::c_int).cast(),
                    std::mem::size_of_val(&send_buffer) as libc::socklen_t,
                )
            },
            0,
        );
        (socket, terminal)
    }

    #[test]
    fn cleanup_preserves_all_exit_codes_and_the_first_transport_failure() {
        use SessionDiagnostic::{TerminalRestoreFailed, TransportFailed};

        for raw in (0..=255)
            .map(|code| code << 8)
            .chain([SIGHUP, SIGTERM, SIGKILL])
        {
            let mut exit = SessionExit::new(ExitStatus::from_raw(raw));
            exit.transport_failed(io::Error::from_raw_os_error(libc::EPIPE));
            exit.transport_failed(io::Error::from_raw_os_error(libc::EIO));
            let exit = with_restoration(Ok(exit), Err(io::ErrorKind::Other.into())).unwrap();
            assert_eq!(exit.status.into_raw(), raw);
            assert_eq!(
                exit.diagnostics(),
                &[TransportFailed, TerminalRestoreFailed]
            );
            assert_eq!(
                exit.diagnostic_error(TransportFailed)
                    .unwrap()
                    .raw_os_error(),
                Some(libc::EPIPE)
            );
        }
    }

    #[test]
    fn restore_failure_keeps_an_unlabelled_primary_error() {
        let failure = with_restoration(
            Err(io::Error::from_raw_os_error(libc::EBADF)),
            Err(io::Error::from_raw_os_error(libc::EIO)),
        )
        .unwrap_err();
        let detail = failure.downcast::<SessionIoError>().unwrap();
        assert_eq!(detail.source.raw_os_error(), Some(libc::EBADF));
        assert!(detail.restore_error.is_some());
    }

    #[test]
    fn restore_failure_keeps_the_primary_operation_and_errno() {
        let error = context("read child PTY", io::Error::from_raw_os_error(libc::EBADF));
        #[cfg(feature = "graphics-lab")]
        let error = io::Error::new(
            error.kind(),
            PresentationFailure {
                source: error,
                summary: OwnedSummary::default(),
            },
        );
        let failure =
            with_restoration(Err(error), Err(io::Error::from_raw_os_error(libc::EIO))).unwrap_err();
        #[cfg(feature = "graphics-lab")]
        let failure = failure.downcast::<PresentationFailure>().unwrap().source;
        let detail = failure.downcast::<SessionIoError>().unwrap();
        assert_eq!(detail.operation, "read child PTY");
        assert_eq!(detail.source.raw_os_error(), Some(libc::EBADF));
        let restore = detail
            .restore_error
            .unwrap()
            .downcast::<SessionIoError>()
            .unwrap();
        assert_eq!(restore.operation, "restore terminal");
        assert_eq!(restore.source.raw_os_error(), Some(libc::EIO));
    }

    #[test]
    fn exit_report_wait_rearms_for_fragments_and_control_bursts_without_extending_grace() {
        use crate::monitor::{EXITED, STARTED};
        let (mut reader, mut sender) = std::io::pipe().unwrap();
        set_nonblocking(reader.as_raw_fd()).unwrap();
        let mut sources = PollerSources::new(Arc::new(Poller::new().unwrap()));
        sources
            .add(reader.as_fd(), Event::readable(MONITOR))
            .unwrap();
        let mut events = Events::new();
        let deadline = Instant::now() + EXIT_REPORT_GRACE;
        let exit = [EXITED.to_ne_bytes(), (42i32 << 8).to_ne_bytes()].concat();
        let controls = [STARTED.to_ne_bytes(), 0i32.to_ne_bytes()]
            .concat()
            .repeat(MAX_MONITOR_REPORTS_PER_TURN);
        sender.write_all(&controls).unwrap();
        sender.write_all(&exit[..3]).unwrap();
        let mut batch = vec![0; controls.len()];
        reader.read_exact(&mut batch).unwrap();
        assert_eq!(batch, controls);
        let mut packet = [0; 8];
        assert!(sources.wait_for_report(&mut events, deadline).unwrap());
        assert_eq!(reader.read(&mut packet).unwrap(), 3);
        sender.write_all(&exit[3..]).unwrap();
        assert!(sources.wait_for_report(&mut events, deadline).unwrap());
        reader.read_exact(&mut packet[3..]).unwrap();
        assert_eq!(packet.as_slice(), exit);

        // An open but silent peer must not keep the failed relay alive.
        while sources.wait_for_report(&mut events, deadline).unwrap() {}
        assert!(Instant::now() >= deadline);
    }

    #[test]
    fn monitor_eof_after_reap_requires_an_application_report() {
        let mut reaped = Some(ExitStatus::from_raw(SIGKILL));
        check_monitor(0, &mut reaped, true, None).unwrap();
        let error = check_monitor(0, &mut reaped, false, None).unwrap_err();
        let cause = error
            .get_ref()
            .unwrap()
            .downcast_ref::<SessionIoError>()
            .unwrap();
        assert_eq!(cause.monitor_status.unwrap().signal(), Some(SIGKILL));
        check_monitor(0, &mut reaped, false, Some(ExitStatus::from_raw(23 << 8))).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn backpressured_sources_do_not_repeat_hangup_or_lose_the_tail() {
        let pty = rustix_openpty::openpty(None, None).unwrap();
        let (host, peer) = UnixStream::pair().unwrap();
        for (key, source, peer) in [
            (CHILD, pty.controller, pty.user),
            (MONITOR, host.into(), peer.into()),
        ] {
            let poller = Arc::new(Poller::new().unwrap());
            let mut sources = PollerSources::new(poller.clone());
            sources.add(source.as_fd(), Event::readable(key)).unwrap();
            let mut peer = File::from(peer);
            peer.write_all(b"tail").unwrap();
            drop(peer);

            let mut events = Events::new();
            let mut ready = |timeout| {
                events.clear();
                poller.wait(&mut events, Some(timeout)).unwrap();
                events.iter().any(|e| e.key == key && e.readable)
            };
            assert!(ready(Duration::from_secs(1)));
            // The outer writer is blocked. No work can be done on this
            // source until the queue has room, even if its peer has closed.
            sources.rearm(Event::none(key)).unwrap();
            assert!(!ready(Duration::ZERO), "repeated hangup for source {key}");
            sources.rearm(Event::readable(key)).unwrap();
            assert!(ready(Duration::from_secs(1)));
            let mut tail = [0; 4];
            File::from(source).read_exact(&mut tail).unwrap();
            assert_eq!(&tail, b"tail");
        }
    }

    #[test]
    fn every_poll_source_releases_only_its_duplicate_on_finish_or_setup_failure() {
        use rustix::io::{FdFlags, fcntl_getfd};

        for key in [TERMINAL, CHILD, SIGNAL, MONITOR] {
            let (mut writer, reader) = UnixStream::pair().unwrap();
            let retained = Arc::new(Poller::new().unwrap());
            let register = || {
                let mut sources = PollerSources::new(retained.clone());
                sources.add(reader.as_fd(), Event::readable(key)).unwrap();
                let source = sources.sources[key - 1].as_ref().unwrap();
                assert_ne!(source.as_raw_fd(), reader.as_raw_fd());
                assert!(fcntl_getfd(source).unwrap().contains(FdFlags::CLOEXEC));
                sources
            };
            let mut sources = register();
            sources.finish().unwrap();
            assert!(sources.sources.iter().all(Option::is_none));
            drop(sources);

            // The independent registration must survive a later setup failure.
            // SAFETY: reader remains live until after the matching delete below.
            unsafe { retained.add(&reader, Event::readable(17)).unwrap() };
            let mut partial = register();
            let duplicate = partial.add(reader.as_fd(), Event::readable(key));
            assert_eq!(duplicate.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            drop(partial);
            retained.modify(&reader, Event::readable(17)).unwrap();
            writer.write_all(b"ready").unwrap();
            let mut events = Events::new();
            retained
                .wait(&mut events, Some(Duration::from_secs(1)))
                .unwrap();
            assert!(events.iter().any(|event| event.key == 17 && event.readable));
            assert!(events.iter().all(|event| event.key == 17));
            retained.delete(&reader).unwrap();
        }
    }

    #[test]
    fn failed_poll_delete_retains_the_exact_registered_descriptor() {
        use std::os::fd::FromRawFd;

        let poller = Arc::new(Poller::new().unwrap());
        let (_writer, reader) = UnixStream::pair().unwrap();
        let source = reader.as_fd().try_clone_to_owned().unwrap();
        let raw = source.as_raw_fd();
        // SAFETY: release_poll_source retains source on the injected failure;
        // the test explicitly deletes it before reclaiming its ownership below.
        unsafe { poller.add(&source, Event::readable(31)).unwrap() };
        let result = release_poll_source(source, |_| Err(io::ErrorKind::Other.into()));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Other);
        // SAFETY: failed release intentionally preserved this exact descriptor.
        let retained = unsafe { BorrowedFd::borrow_raw(raw) };
        poller.modify(retained, Event::readable(31)).unwrap();
        poller.delete(retained).unwrap();
        // SAFETY: the former OwnedFd was forgotten; no other owner closes raw.
        drop(unsafe { OwnedFd::from_raw_fd(raw) });
    }

    #[cfg(feature = "graphics-lab")]
    pub(super) fn graphics_fixture(
        transport: Transport,
        png_length: usize,
    ) -> (crate::graphics::Image, crate::graphics::Prepared) {
        use crate::graphics::{Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId};
        // Header-only fixture admission deliberately does not claim PNG validity.
        let mut png = include_bytes!("../../../tests/fixtures/graphics/red.png").to_vec();
        png.resize(png.len().max(png_length), b'x');
        let png = HeaderCheckedPng::new(&png).unwrap();
        let mut image = Image::new(
            ImageId::new(1).unwrap(),
            PlacementId::new(1).unwrap(),
            png.size(),
            ImageKind::Static,
        );
        let prepared = image
            .stage_initial(
                &Encoder::new(transport, output::MAX_TRANSACTION_BYTES * 2).unwrap(),
                png,
            )
            .unwrap();
        (image, prepared)
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn terminal_dispatcher_serializes_real_socket_output_and_observes_only_application() {
        use crate::graphics::pending::RequestToken;
        use output::{Outcome, Revocation};

        let (mut image, prepared) = graphics_fixture(Transport::Tmux, 128 * 1024);
        let (_retained_ticket, request) = prepared.into_request();
        let token = RequestToken {
            generation: 5,
            sequence: 23,
        };
        let graphics_bytes = request.transaction().bytes().to_vec();
        let mut writer = TerminalWriter::default();
        writer.graphics.submit(request, token).unwrap();
        let (mut socket, mut terminal) = backpressured_socket();
        let mut application = VecDeque::from(b"before".to_vec());
        let mut application_committed = Vec::new();
        // Unstarted graphics cannot jump ahead of queued application output.
        let attempt = writer.write_once(
            &mut application,
            GraphicsAdmission::Open,
            |bytes| socket.write(bytes),
            |bytes| application_committed.extend_from_slice(bytes),
        );
        assert!(matches!(attempt, TerminalAttempt::Application(Ok(()))));
        assert!(application.is_empty());
        assert!(!writer.graphics.is_started());
        assert!(!writer.needs_write(&application, GraphicsAdmission::Closed));
        // Receipt/ground alone cannot start the pending graphics transaction.
        assert!(matches!(
            writer.write_once(
                &mut application,
                GraphicsAdmission::Closed,
                |_| panic!("no current start authorization"),
                |_| panic!("no application bytes")
            ),
            TerminalAttempt::Application(Ok(()))
        ));
        assert!(writer.needs_write(&application, GraphicsAdmission::Open));

        // This fixture owns its whole stream and explicitly authorizes this
        // boundary. Ordinary run never supplies this authorization.
        assert!(matches!(
            writer.write_once(
                &mut application,
                GraphicsAdmission::Open,
                |bytes| socket.write(bytes),
                |_| panic!("graphics is not application output")
            ),
            TerminalAttempt::Graphics(Outcome::Pending)
        ));
        assert!(writer.graphics.is_started());
        application.extend(b"after");
        let held = application.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline);
            let mut blocked = false;
            let attempt = writer.write_once(
                &mut application,
                GraphicsAdmission::Closed,
                |bytes| {
                    assert!(bytes.len() <= CHUNK);
                    let result = socket.write(bytes);
                    blocked = result
                        .as_ref()
                        .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock);
                    result
                },
                |_| panic!("started graphics cannot update application observation"),
            );
            assert!(matches!(
                attempt,
                TerminalAttempt::Graphics(Outcome::Pending)
            ));
            assert_eq!(application, held);
            if blocked {
                break;
            }
        }
        assert!(matches!(writer.graphics.revoke(5), Revocation::Finishing));
        let mut actual = Vec::new();
        let expected = [
            b"before".as_slice(),
            graphics_bytes.as_slice(),
            b"after".as_slice(),
        ]
        .concat();
        let mut bytes = [0; 8192];
        let mut sent = false;
        while actual.len() < expected.len() {
            assert!(Instant::now() < deadline);
            if writer.needs_write(&application, GraphicsAdmission::Closed) {
                match writer.write_once(
                    &mut application,
                    GraphicsAdmission::Closed,
                    |bytes| {
                        assert!(bytes.len() <= CHUNK);
                        socket.write(bytes)
                    },
                    |bytes| application_committed.extend_from_slice(bytes),
                ) {
                    TerminalAttempt::Application(result) => {
                        assert!(sent, "application cannot interleave into started graphics");
                        result.unwrap();
                    }
                    TerminalAttempt::Graphics(Outcome::Pending) => assert_eq!(application, held),
                    TerminalAttempt::Graphics(Outcome::Sent(operation)) => {
                        assert_eq!(operation.token, token);
                        assert!(operation.stale);
                        assert_eq!(application, held);
                        sent = true;
                    }
                    _ => panic!("unexpected terminal attempt"),
                }
            }
            match terminal.read(&mut bytes) {
                Ok(0) => panic!("unexpected terminal EOF"),
                Ok(count) => actual.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("{error}"),
            }
        }
        assert!(sent);
        assert_eq!(actual, expected);
        assert_eq!(application_committed, b"beforeafter");
        // Sending did not acknowledge the initial image or advance its ledger.
        let encoder =
            crate::graphics::Encoder::new(crate::graphics::Transport::Tmux, CAPACITY).unwrap();
        assert!(image.stage_place_at_cursor(&encoder, 1, 1, 1).is_err());
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn dispatcher_cancellation_reconciles_token_with_retained_image_ticket() {
        use crate::graphics::pending::RequestToken;
        use output::{Rejection, Revocation};

        let (mut image, prepared) = graphics_fixture(Transport::Tmux, 0);
        let (old_ticket, first) = prepared.into_request();
        let first_token = RequestToken {
            generation: 1,
            sequence: 2,
        };
        let second_token = RequestToken {
            generation: 2,
            sequence: 3,
        };
        let first_ptr = first.transaction().bytes().as_ptr();
        let mut writer = TerminalWriter::default();
        writer.graphics.submit(first, first_token).unwrap();
        let (mut other_image, other) = graphics_fixture(Transport::Tmux, 0);
        let (other_ticket, second) = other.into_request();
        let rejected = writer.graphics.submit(second, second_token).unwrap_err();
        assert_eq!(rejected.reason, Rejection::Busy);
        assert_eq!(rejected.token, second_token);
        other_image.cancel_unsent(other_ticket).unwrap();
        let Revocation::Cancelled { request, token } = writer.graphics.revoke(1) else {
            panic!("not started");
        };
        assert_eq!(token, first_token);
        assert_eq!(request.transaction().bytes().as_ptr(), first_ptr);
        image.cancel_unsent(old_ticket).unwrap();
        let encoder =
            crate::graphics::Encoder::new(crate::graphics::Transport::Tmux, CAPACITY).unwrap();
        let png = crate::graphics::HeaderCheckedPng::new(include_bytes!(
            "../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap();
        let replacement = image.stage_initial(&encoder, png).unwrap();
        assert_ne!(replacement.ticket(), old_ticket);
        assert!(image.cancel_unsent(old_ticket).is_err());
        writer
            .graphics
            .submit(
                replacement.into_request().1,
                RequestToken {
                    generation: 2,
                    sequence: 4,
                },
            )
            .unwrap();
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn poisoned_dispatcher_cannot_fall_back_into_application_output() {
        use crate::graphics::pending::RequestToken;
        use output::{Outcome, Revocation};

        let (_image, prepared) = graphics_fixture(Transport::Tmux, 0);
        let (_retained_ticket, request) = prepared.into_request();
        let token = RequestToken {
            generation: 3,
            sequence: 42,
        };
        let mut writer = TerminalWriter::default();
        writer.graphics.submit(request, token).unwrap();
        let mut application = VecDeque::new();
        assert!(matches!(
            writer.write_once(
                &mut application,
                GraphicsAdmission::Open,
                |_| Ok(3),
                |_| panic!("graphics is not application")
            ),
            TerminalAttempt::Graphics(Outcome::Pending)
        ));
        application.extend(b"protected");
        assert!(matches!(writer.graphics.revoke(3), Revocation::Finishing));
        match writer.write_once(
            &mut application,
            GraphicsAdmission::Closed,
            |_| Err(io::ErrorKind::BrokenPipe.into()),
            |_| panic!("failed write"),
        ) {
            TerminalAttempt::Graphics(Outcome::Failed { operation, error }) => {
                assert_eq!(operation.token, token);
                assert!(operation.stale);
                assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            }
            _ => panic!("hard failure must retain the operation identity"),
        }
        assert!(matches!(
            writer.write_once(
                &mut application,
                GraphicsAdmission::Closed,
                |_| panic!("poisoned stream cannot write application bytes"),
                |_| panic!("no committed bytes")
            ),
            TerminalAttempt::Graphics(Outcome::Poisoned)
        ));
        assert_eq!(application, b"protected");
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn authorized_removal_precedes_queued_application_after_frame_cancel() {
        use crate::graphics::{
            Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId, Transport,
            pending::RequestToken,
        };
        use output::{Outcome, Revocation};

        let png = HeaderCheckedPng::new(include_bytes!("../../../tests/fixtures/graphics/red.png"))
            .unwrap();
        for (transport, withdraw, admission, expected) in [
            (
                Transport::Direct,
                true,
                GraphicsAdmission::RemovalOnly,
                &b"\x1b_Ga=d,d=i,i=1,p=2,q=0\x1b\\"[..],
            ),
            (
                Transport::Tmux,
                false,
                GraphicsAdmission::Open,
                &b"\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=1,q=0\x1b\x1b\\\x1b\\"[..],
            ),
        ] {
            let encoder = Encoder::new(transport, CAPACITY).unwrap();
            let mut image = Image::from_uploaded(
                ImageId::new(1).unwrap(),
                PlacementId::new(2).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            let place = image.stage_place_at_cursor(&encoder, 1, 1, 1).unwrap();
            image.complete(place.ticket(), true).unwrap();

            let (image_ticket, frame) = image.stage_frame(&encoder, png).unwrap().into_request();
            let old = RequestToken {
                generation: 5,
                sequence: 1,
            };
            let mut writer = TerminalWriter::default();
            let mut application = VecDeque::new();
            writer.graphics.submit(frame, old).unwrap();
            assert!(!writer.needs_write(&application, GraphicsAdmission::RemovalOnly));
            let Revocation::Cancelled { token, .. } = writer.graphics.revoke(5) else {
                panic!("expected the unsent frame back");
            };
            assert_eq!(token, old);
            image.cancel_unsent(image_ticket).unwrap();

            let prepared = if withdraw {
                image.stage_withdraw(&encoder).unwrap()
            } else {
                image.stage_delete(&encoder).unwrap()
            };
            let token = RequestToken {
                generation: 5,
                sequence: 2,
            };
            writer
                .graphics
                .submit(prepared.into_request().1, token)
                .unwrap();
            assert!(!writer.needs_write(&application, GraphicsAdmission::Closed));
            application.extend(b"application");
            assert!(matches!(
                writer.write_once(
                    &mut application,
                    GraphicsAdmission::Closed,
                    |bytes| {
                        assert_eq!(bytes, b"application");
                        Err(io::ErrorKind::WouldBlock.into())
                    },
                    |_| panic!("blocked application write"),
                ),
                TerminalAttempt::Application(Ok(()))
            ));
            assert!(!writer.graphics.is_started());
            assert!(writer.needs_write(&application, admission));
            assert!(matches!(
                writer.write_once(
                    &mut application,
                    admission,
                    |bytes| {
                        assert_eq!(bytes, expected);
                        Err(io::ErrorKind::WouldBlock.into())
                    },
                    |_| panic!("removal write is not application output"),
                ),
                TerminalAttempt::Graphics(Outcome::Pending)
            ));
            assert!(!writer.graphics.is_started());

            let mut sent = Vec::new();
            assert!(matches!(
                writer.write_once(
                    &mut application,
                    admission,
                    |bytes| {
                        sent.extend_from_slice(&bytes[..4]);
                        Ok(4)
                    },
                    |_| panic!("removal write is not application output"),
                ),
                TerminalAttempt::Graphics(Outcome::Pending)
            ));
            assert!(matches!(writer.write_once(
                &mut application, GraphicsAdmission::Closed,
                |bytes| { sent.extend_from_slice(bytes); Ok(bytes.len()) },
                |_| panic!("removal write is not application output"),
            ), TerminalAttempt::Graphics(Outcome::Sent(operation)) if operation.token == token));
            assert_eq!(sent, expected);
            assert_eq!(application, b"application");
            assert!(image.is_placed(), "sending removal does not acknowledge it");
            writer
                .write_once(
                    &mut application,
                    GraphicsAdmission::Closed,
                    |bytes| {
                        sent.extend_from_slice(bytes);
                        Ok(bytes.len())
                    },
                    |bytes| assert_eq!(bytes, b"application"),
                )
                .result()
                .unwrap();
            assert_eq!(sent, [expected, b"application"].concat());
        }
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn a_query_is_neither_a_removal_nor_priority_output() {
        use crate::graphics::{
            Encoder, HeaderCheckedPng, ImageId, Transport, pending::RequestToken,
        };

        let png = HeaderCheckedPng::new(include_bytes!("../../../tests/fixtures/graphics/red.png"))
            .unwrap();
        let query = Encoder::new(Transport::Direct, CAPACITY)
            .unwrap()
            .query(ImageId::new(3).unwrap(), png)
            .unwrap();
        let mut writer = TerminalWriter::default();
        writer
            .graphics
            .submit(
                query,
                RequestToken {
                    generation: 1,
                    sequence: 1,
                },
            )
            .unwrap();
        let mut application = VecDeque::from(b"first".to_vec());
        assert!(matches!(
            writer.write_once(
                &mut application,
                GraphicsAdmission::Open,
                |bytes| {
                    assert_eq!(bytes, b"first");
                    Ok(bytes.len())
                },
                |bytes| assert_eq!(bytes, b"first"),
            ),
            TerminalAttempt::Application(Ok(()))
        ));
        assert!(!writer.needs_write(&application, GraphicsAdmission::RemovalOnly));
        assert!(writer.needs_write(&application, GraphicsAdmission::Open));
        assert!(!writer.graphics.is_started());
    }

    #[test]
    fn bounded_queue_preserves_binary_bytes_under_backpressure() {
        let (mut source, sink) = UnixStream::pair().unwrap();
        source.set_nonblocking(true).unwrap();
        sink.set_nonblocking(true).unwrap();
        let expected: Vec<_> = (0..CAPACITY * 2).map(|i| (i % 256) as u8).collect();
        let mut sent = 0;
        let mut queue = VecDeque::new();
        let mut received = Vec::new();
        let mut observed = Vec::new();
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
            read_queue(sink.as_raw_fd(), &mut queue, |bytes| {
                observed.extend_from_slice(bytes);
            })
            .unwrap();
            assert!(queue.len() <= CAPACITY);
            if queue.len() == CAPACITY || sent == expected.len() {
                received.extend(queue.drain(..));
            }
        }
        assert_eq!(received, expected);
        assert_eq!(observed, expected);
    }

    #[test]
    fn queue_observers_ignore_failed_interrupted_and_empty_io() {
        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::Interrupted,
            io::ErrorKind::BrokenPipe,
        ] {
            let mut queue = VecDeque::from(b"pending".to_vec());
            let before = queue.clone();
            let read = read_queue_with(
                &mut queue,
                |_| Err(kind.into()),
                |_| panic!("a failed read has no received bytes"),
            );
            let write = write_queue_with(
                &mut queue,
                |_| Err(kind.into()),
                |_| panic!("a failed write has no committed bytes"),
            );
            if kind == io::ErrorKind::BrokenPipe {
                assert_eq!(read.unwrap_err().kind(), kind);
                assert_eq!(write.unwrap_err().kind(), kind);
            } else {
                assert_eq!(read.unwrap(), None);
                write.unwrap();
            }
            assert_eq!(queue, before);
        }
        let mut queue = VecDeque::new();
        assert_eq!(
            read_queue_with(&mut queue, |_| Ok(0), |_| panic!("EOF has no bytes")).unwrap(),
            Some(0)
        );
        write_queue_with(
            &mut queue,
            |_| panic!("empty write"),
            |_| panic!("empty observer"),
        )
        .unwrap();
        queue.extend(b"pending");
        for (count, expected) in [
            (0, io::ErrorKind::WriteZero),
            (queue.len() + 1, io::ErrorKind::InvalidData),
            (usize::MAX, io::ErrorKind::InvalidData),
        ] {
            let write = write_queue_with(&mut queue, |_| Ok(count), |_| panic!("invalid write"));
            assert_eq!(write.unwrap_err().kind(), expected);
            assert_eq!(queue, b"pending");
        }
        queue.resize(CAPACITY - 1, b'x');
        let read = read_queue_with(
            &mut queue,
            |buf| Ok(buf.len() + 1),
            |_| panic!("invalid read"),
        );
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(queue.len(), CAPACITY - 1);
        queue.push_back(b'x');
        assert_eq!(
            read_queue_with(
                &mut queue,
                |_| panic!("full queue read"),
                |_| panic!("full queue observer")
            )
            .unwrap(),
            None
        );
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn predictions_advance_only_for_received_and_successfully_written_bytes() {
        let input = "A中B\x1b[2;3HC".as_bytes();
        let mut observation = OutputObservation::default();
        let mut queue = VecDeque::from(input.to_vec());
        observation
            .received
            .advance_with_clock(input, || Duration::ZERO);
        assert_eq!(
            observation.received.status().observed_bytes,
            input.len() as u64
        );
        assert_eq!(observation.committed.status().observed_bytes, 0);
        assert_eq!(
            observation
                .committed
                .view()
                .unwrap()
                .cell(0, 0)
                .unwrap()
                .text,
            " "
        );

        for written in 0..input.len() {
            let before = observation.committed.status();
            write_queue_with(
                &mut queue,
                |_| Err(io::ErrorKind::WouldBlock.into()),
                |bytes| {
                    observation
                        .committed
                        .advance_with_clock(bytes, || Duration::ZERO)
                },
            )
            .unwrap();
            assert_eq!(observation.committed.status(), before);
            assert_eq!(queue.iter().copied().collect::<Vec<_>>(), input[written..]);
            write_queue_with(
                &mut queue,
                |_| Ok(1),
                |bytes| {
                    observation
                        .committed
                        .advance_with_clock(bytes, || Duration::ZERO)
                },
            )
            .unwrap();
            let mut reference = crate::observation::TerminalObservation::default();
            reference.advance_with_clock(&input[..=written], || Duration::ZERO);
            let expected = reference.view().unwrap();
            let actual = observation.committed.view().unwrap();
            assert_eq!(actual.cursor(), expected.cursor());
            assert_eq!(
                observation.committed.status().observed_bytes,
                (written + 1) as u64
            );
            for row in 0..actual.rows() {
                for column in 0..actual.columns() {
                    assert_eq!(actual.cell(row, column), expected.cell(row, column));
                }
            }
        }
        assert!(queue.is_empty());
        assert_eq!(
            observation.received.status(),
            observation.committed.status()
        );
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn resize_invalidates_both_predictions_before_child_geometry_forwarding() {
        let pty = rustix_openpty::openpty(None, None).unwrap();
        let terminal = File::from(pty.user);
        let size = rustix::termios::Winsize {
            ws_row: 24,
            ws_col: 70,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&terminal, size).unwrap();
        let invalid_child = File::open("/dev/null").unwrap();
        let mut observation = OutputObservation::default();
        assert!(
            resize_child(
                &invalid_child,
                tcgetwinsize(&terminal).unwrap(),
                &mut observation
            )
            .is_err()
        );
        for model in [&observation.received, &observation.committed] {
            assert_eq!(model.status().epoch, 1);
            assert!(
                model
                    .status()
                    .uncertainty
                    .contains(crate::observation::Uncertainty::RESIZED)
            );
            assert_eq!(
                (
                    model.view().unwrap().rows(),
                    model.view().unwrap().columns()
                ),
                (24, 70)
            );
        }
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn output_observation_follows_actual_io_at_every_sequence_split() {
        for input in [
            "A中🙂e\u{301}Z".as_bytes(),
            b"A\x1b[2;3H\x1b[31mB".as_slice(),
            b"A\x1b]2;title\x1b\\B",
            b"A\x1b_Ga=t;QUJD\x1b\\B",
            b"A\x1bP1;2qABC\x1b\\B",
            b"\x1b[?2026hA\x1b[?2026l",
        ] {
            for split in 0..=input.len() {
                let (mut application, source) = UnixStream::pair().unwrap();
                source.set_nonblocking(true).unwrap();
                let (destination, mut terminal) = UnixStream::pair().unwrap();
                let mut queue = VecDeque::new();
                let mut observation = OutputObservation::default();
                let mut received = Vec::new();
                let mut committed = Vec::new();
                let mut reference = crate::framing::StreamBoundary::new();
                for chunk in [&input[..split], &input[split..]] {
                    application.write_all(chunk).unwrap();
                    let read = read_queue(source.as_raw_fd(), &mut queue, |bytes| {
                        observation.received(bytes);
                        received.extend_from_slice(bytes);
                    })
                    .unwrap();
                    assert_eq!(
                        read,
                        if chunk.is_empty() {
                            None
                        } else {
                            Some(chunk.len())
                        }
                    );
                    reference.advance(chunk);
                    assert_eq!(observation.received.is_ground(), reference.is_ground());
                    write_queue(destination.as_raw_fd(), &mut queue, |bytes| {
                        observation.committed(bytes);
                        committed.extend_from_slice(bytes);
                    })
                    .unwrap();
                    assert!(queue.is_empty());
                    assert_eq!(observation.committed.is_ground(), reference.is_ground());
                    assert_eq!(
                        observation.committed.synchronized_update(),
                        reference.synchronized_update()
                    );
                    assert_eq!(
                        observation.received.synchronized_update(),
                        reference.synchronized_update()
                    );
                }
                drop(destination);
                let mut actual = Vec::new();
                terminal.read_to_end(&mut actual).unwrap();
                assert_eq!(received, input);
                assert_eq!(committed, actual);
                assert_eq!(actual, input);
            }
        }
    }

    #[test]
    fn partial_writes_retain_unsent_bytes_in_order() {
        let (writer, mut reader) = backpressured_socket();
        let (mut application, source) = UnixStream::pair().unwrap();
        application.set_nonblocking(true).unwrap();
        source.set_nonblocking(true).unwrap();
        let mut expected = b"\x1b]2;".to_vec();
        expected.resize(CAPACITY / 2, b'x');
        expected.extend_from_slice(b"\x1b\\");
        let mut queue = VecDeque::new();
        let mut observation = OutputObservation::default();
        let mut observed_received = Vec::new();
        let mut observed_committed = Vec::new();
        let mut sent = 0;
        let deadline = Instant::now() + Duration::from_secs(5);
        // Read the application's whole bounded fixture while the outer terminal
        // is not draining. The real socket must force output backpressure.
        while observed_received.len() < expected.len() {
            assert!(Instant::now() < deadline);
            if sent < expected.len() {
                match application.write(&expected[sent..]) {
                    Ok(n) => sent += n,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("{error}"),
                }
            }
            read_queue(source.as_raw_fd(), &mut queue, |bytes| {
                observation.received(bytes);
                observed_received.extend_from_slice(bytes);
            })
            .unwrap();
            write_queue(writer.as_raw_fd(), &mut queue, |bytes| {
                observation.committed(bytes);
                observed_committed.extend_from_slice(bytes);
            })
            .unwrap();
        }
        assert!(
            !queue.is_empty(),
            "fixture must exercise actual backpressure"
        );
        assert!(!observed_committed.is_empty());
        assert_eq!(observed_received, expected);
        assert_eq!(observed_committed, expected[..observed_committed.len()]);
        #[cfg(feature = "graphics-lab")]
        {
            assert!(observation.received.is_ground());
            assert!(!observation.committed.is_ground());
        }
        let mut received = Vec::new();
        let mut bytes = [0; 8192];
        while received.len() < expected.len() {
            assert!(Instant::now() < deadline);
            write_queue(writer.as_raw_fd(), &mut queue, |bytes| {
                observation.committed(bytes);
                observed_committed.extend_from_slice(bytes);
            })
            .unwrap();
            match reader.read(&mut bytes) {
                Ok(n) => received.extend_from_slice(&bytes[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("{e}"),
            }
            assert_eq!(observed_committed, expected[..observed_committed.len()]);
            assert_eq!(queue.len() + observed_committed.len(), expected.len());
        }
        assert!(queue.is_empty());
        assert_eq!(received, expected);
        assert_eq!(observed_committed, received);
        #[cfg(feature = "graphics-lab")]
        assert!(observation.committed.is_ground());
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
        let status = SessionExit::new(child.wait().unwrap());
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
        let status = SessionExit::new(child.wait().unwrap());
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
                .stdin(Stdio::null())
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
            let output = spawn_test_child(&mut command)
                .unwrap()
                .wait_with_output()
                .unwrap();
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
