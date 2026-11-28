//! Read-only observations of the pane's tmux route. The worker never talks to
//! the wrapped application's terminal or changes the server configuration.

mod blank;

use paneskin_runtime::{
    TMUX_HIDDEN_SNAPSHOT, TMUX_PENDING_SNAPSHOT, TmuxBlankProbe, TmuxBlankResult,
};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const OBSERVATION_TIMEOUT: Duration = Duration::from_millis(180);
const ROUTE_TRANSITION_INTERVAL: Duration = Duration::from_millis(250);
const ROUTE_STABLE_INTERVAL: Duration = Duration::from_millis(750);
const ROUTE_UNAVAILABLE_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_OUTPUT: usize = 32 * 1024;
const ROUTE_FORMAT: &str = "#{pid} #{pane_id} #{pane_tty} #{window_id} #{pane_in_mode} #{allow-passthrough} #{alternate_on} #{pane_height} #{origin_flag} #{insert_flag} #{wrap_flag} #{scroll_region_upper} #{scroll_region_lower} #{alternate-screen} #{synchronized_output_flag}";
const CLIENT_FORMAT: &str = "#{client_pid} #{client_created} #{client_control_mode} #{window_id} #{client_termname} #{client_termfeatures} #{client_cell_width} #{client_cell_height} #{client_flags} #{W:#{window_id}~,#{window_id}~}";

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Client {
    pid: u32,
    created: u64,
    viewing: bool,
    width: u16,
    height: u16,
}

#[derive(Debug, PartialEq, Eq)]
struct Route {
    window: u32,
    sends_to_hidden: bool,
    clients: Vec<Client>,
}

impl Route {
    fn publish(&self, generation: u32) -> u64 {
        let Some(client) = self
            .clients
            .iter()
            .filter(|client| client.viewing)
            .min_by_key(|client| u32::from(client.width) * u32::from(client.height))
        else {
            return TMUX_HIDDEN_SNAPSHOT;
        };
        u64::from(client.width) | (u64::from(client.height) << 16) | (u64::from(generation) << 32)
    }

    fn is_visible(&self) -> bool {
        self.clients.iter().any(|client| client.viewing)
    }

    fn same_cohort(&self, other: &Self) -> bool {
        fn identity(client: &Client) -> (u32, u64, u16, u16) {
            (client.pid, client.created, client.width, client.height)
        }

        self.window == other.window
            && self.sends_to_hidden == other.sends_to_hidden
            && self
                .clients
                .iter()
                .map(identity)
                .eq(other.clients.iter().map(identity))
    }
}

struct Target {
    socket: PathBuf,
    server: u32,
    pane: String,
    tty: OsString,
}

impl Target {
    fn current() -> Option<Self> {
        let tmux = std::env::var_os("TMUX")?;
        let pane = std::env::var("TMUX_PANE").ok()?;
        id(&pane, '%')?;
        // TMUX stores a path followed by server PID and session ID. A path may
        // contain a comma, so split from the right.
        let mut fields = tmux.as_bytes().rsplitn(3, |byte| *byte == b',');
        std::str::from_utf8(fields.next()?)
            .ok()?
            .parse::<u32>()
            .ok()?;
        let server = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
        let socket = Path::new(OsStr::from_bytes(fields.next()?)).to_path_buf();
        if !socket.is_absolute() {
            return None;
        }
        let mut tty = [0u8; 1024];
        // SAFETY: ttyname_r writes at most the provided buffer length.
        let status =
            unsafe { libc::ttyname_r(libc::STDOUT_FILENO, tty.as_mut_ptr().cast(), tty.len()) };
        if status != 0 {
            return None;
        }
        let tty = OsStr::from_bytes(&tty[..tty.iter().position(|&byte| byte == 0)?]).to_owned();
        Some(Self {
            socket,
            server,
            pane,
            tty,
        })
    }

    fn observe(&self, initial: bool) -> Option<Route> {
        let mut command = Command::new("tmux");
        command.arg("-S").arg(&self.socket).args([
            "display-message",
            "-p",
            "-t",
            &self.pane,
            ROUTE_FORMAT,
            ";",
            "list-clients",
            "-F",
            CLIENT_FORMAT,
        ]);
        let output = bounded_output(command).ok()?;
        self.parse(&output, initial)
    }

    fn parse(&self, output: &str, initial: bool) -> Option<Route> {
        let mut lines = output.lines();
        let mut header = lines.next()?.split_whitespace();
        if number::<u32>(&mut header)? != self.server
            || header.next()? != self.pane
            || OsStr::new(header.next()?) != self.tty
        {
            return None;
        }
        let window = id(header.next()?, '@')?;
        let in_mode = header.next()? != "0";
        let passthrough = header.next()?;
        if in_mode || !matches!(passthrough, "on" | "all") {
            return None;
        }
        let alternate = header.next()?;
        let height = number::<u16>(&mut header)?;
        let origin = header.next()?;
        let insert = header.next()?;
        let wrap = header.next()?;
        let upper = number::<u16>(&mut header)?;
        let lower = number::<u16>(&mut header)?;
        let alternate_enabled = header.next()? == "1";
        let synchronized = header.next()?;
        if !alternate_enabled {
            return None;
        }
        if initial
            && (alternate != "0"
                || synchronized != "0"
                || origin != "0"
                || insert != "0"
                || wrap != "1"
                || upper != 0
                || Some(lower) != height.checked_sub(1))
        {
            return None;
        }

        let sends_to_hidden = passthrough == "all";
        let mut clients = Vec::new();
        for line in lines {
            let mut fields = line.split_whitespace();
            let pid = number(&mut fields)?;
            let created = number(&mut fields)?;
            let control = fields.next()?;
            if control == "1" {
                continue;
            }
            if control != "0" {
                return None;
            }
            let current = id(fields.next()?, '@')?;
            let terminal = fields.next()?;
            let features = fields.next()?;
            let width = number(&mut fields)?;
            let height = number(&mut fields)?;
            let flags = fields.next()?;
            let viewing = current == window;
            let linked = fields
                .next()
                .unwrap_or("")
                .split_terminator('~')
                .any(|value| id(value, '@') == Some(window));
            if !viewing && !linked {
                continue;
            }
            // Keep track of a viewer which switched away from this window.
            // With "all", an inactive client can receive passthrough output.
            let supported = terminal == "xterm-ghostty"
                && features.split(',').any(|feature| feature == "RGB")
                && flags.split(',').any(|flag| flag == "UTF-8");
            if !supported {
                if viewing || sends_to_hidden {
                    return None;
                }
                continue;
            }
            if viewing && (width == 0 || height == 0) {
                return None;
            }
            clients.push(Client {
                pid,
                created,
                viewing,
                width,
                height,
            });
        }
        clients.sort_unstable();
        if clients.is_empty() {
            return None;
        }
        let route = Route {
            window,
            sends_to_hidden,
            clients,
        };
        (!initial || route.is_visible()).then_some(route)
    }
}

fn id(value: &str, prefix: char) -> Option<u32> {
    let suffix = value.strip_prefix(prefix)?;
    if !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

fn number<T: std::str::FromStr>(fields: &mut std::str::SplitWhitespace<'_>) -> Option<T> {
    fields.next()?.parse().ok()
}

pub(crate) struct Observer {
    probe: Option<TmuxBlankProbe>,
    state: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Observer {
    pub(crate) fn start() -> Option<Self> {
        let target = Target::current()?;
        let state = Arc::new(AtomicU64::new(TMUX_PENDING_SNAPSHOT));
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let shared = Arc::clone(&state);
        let (probe, requests, results) = TmuxBlankProbe::pair();
        let notify = probe.completion_notifier();
        let worker = thread::Builder::new()
            .name("paneskin-tmux".into())
            .spawn(move || {
                let mut generation = 1u32;
                let mut current = target.observe(true);
                let snapshot = current
                    .as_ref()
                    .map_or(0, |route| route.publish(generation));
                // If the relay's window expired, this observation cannot prove
                // the state preceding the application's first terminal output.
                let accepted = shared.compare_exchange(
                    TMUX_PENDING_SNAPSHOT,
                    snapshot,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                if accepted.is_err() || current.is_none() {
                    return;
                }
                let mut interval = ROUTE_TRANSITION_INTERVAL;
                let mut next = Instant::now() + interval;
                loop {
                    if Instant::now() < next {
                        match requests.recv_timeout(next.saturating_duration_since(Instant::now()))
                        {
                            Ok(request) => {
                                let (default_blank, overlay) =
                                    target.blank(&request).unwrap_or_default();
                                if results
                                    .try_send(TmuxBlankResult {
                                        request,
                                        default_blank,
                                        overlay,
                                    })
                                    .is_ok()
                                {
                                    notify();
                                }
                                continue;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                // A successful placement retires only the one-shot
                                // blank probe. Keep watching attach/detach and size.
                                thread::park_timeout(
                                    next.saturating_duration_since(Instant::now()),
                                );
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let observed = target.observe(false);
                    if observed != current {
                        let same_cohort = current
                            .as_ref()
                            .zip(observed.as_ref())
                            .is_some_and(|(before, after)| before.same_cohort(after));
                        if !same_cohort {
                            generation = generation.wrapping_add(1).max(1);
                        }
                        shared.store(
                            observed
                                .as_ref()
                                .map_or(0, |route| route.publish(generation)),
                            Ordering::Release,
                        );
                        current = observed;
                        interval = ROUTE_TRANSITION_INTERVAL;
                    } else if current.as_ref().is_some_and(Route::is_visible) {
                        interval = ROUTE_STABLE_INTERVAL;
                    } else {
                        interval = ROUTE_UNAVAILABLE_INTERVAL;
                    }
                    next = Instant::now() + interval;
                }
            })
            .ok()?;
        Some(Self {
            probe: Some(probe),
            state,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn take_probe(&mut self) -> Option<TmuxBlankProbe> {
        self.probe.take()
    }

    pub(crate) fn state(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.state)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.probe.take();
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn bounded_output(mut command: Command) -> io::Result<String> {
    let deadline = Instant::now() + OBSERVATION_TIMEOUT;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let result = (|| {
        let mut output = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut event = libc::pollfd {
                fd: stdout.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: the descriptor and pollfd stay live throughout the call.
            let ready = unsafe { libc::poll(&mut event, 1, remaining.as_millis() as i32 + 1) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if ready == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let count = stdout.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            if output.len() + count > MAX_OUTPUT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            output.extend_from_slice(&chunk[..count]);
        }
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    String::from_utf8(output).map_err(io::Error::other)
                } else {
                    Err(io::Error::other("tmux observation failed"))
                };
            }
            thread::sleep(Duration::from_millis(1));
        }
        Err(io::ErrorKind::TimedOut.into())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "142 %7 /dev/tty @25 0 all 0 35 0 0 1 0 34 1 0";
    const GHOSTTY: &str = "321 1703000100 0 @25 xterm-ghostty 256,RGB 12 24 attached,UTF-8 @25~";
    const SMALLER: &str = "322 1703000200 0 @25 xterm-ghostty RGB 10 20 attached,UTF-8 @25~";
    const OTHER_WINDOW: &str = "323 1703000300 0 @31 vt100 256 8 16 attached,UTF-8 @32~@31~";
    const LINKED_WINDOW: &str = "323 1703000300 0 @31 vt100 256 8 16 attached,UTF-8 @25~@31~";

    fn parse(header: &str, clients: &[&str], initial: bool) -> Option<Route> {
        let target = Target {
            server: 142,
            pane: "%7".into(),
            socket: "/tmp/paneskin-test-unused".into(),
            tty: "/dev/tty".into(),
        };
        target.parse(&format!("{header}\n{}", clients.join("\n")), initial)
    }

    #[test]
    fn window_membership_and_density_determine_the_route() {
        let selected = parse(HEADER, &[GHOSTTY, SMALLER, OTHER_WINDOW], true).unwrap();
        assert_eq!(selected.clients.len(), 2);
        assert_eq!(selected.publish(9), (9 << 32) | (20 << 16) | 10);
        let reversed = parse(HEADER, &[SMALLER, GHOSTTY, OTHER_WINDOW], true).unwrap();
        assert_eq!(selected, reversed);
        assert_ne!(selected, parse(HEADER, &[GHOSTTY], false).unwrap());
        assert!(parse(HEADER, &[GHOSTTY, LINKED_WINDOW], true).is_none());
        assert!(
            parse(
                &HEADER.replace("all", "on"),
                &[GHOSTTY, LINKED_WINDOW],
                true
            )
            .is_some()
        );
    }

    #[test]
    fn hidden_route_preserves_the_client_cohort() {
        let second_window = GHOSTTY.replace("0 @25", "0 @29");
        let visible = parse(HEADER, &[GHOSTTY], true).unwrap();
        let hidden = parse(HEADER, &[&second_window], false).unwrap();
        assert!(visible.same_cohort(&hidden));
        assert_eq!(hidden.publish(9), TMUX_HIDDEN_SNAPSHOT);
        assert!(parse(HEADER, &[&second_window], true).is_none());
        assert!(parse(HEADER, &[OTHER_WINDOW], false).is_none());
    }

    #[test]
    fn require_known_eligible_client_and_normal_pane_startup() {
        let disabled = HEADER.replace("all", "off");
        assert!(parse(&disabled, &[GHOSTTY], true).is_none());
        let copy_mode = HEADER.replace("@25 0", "@25 1");
        assert!(parse(&copy_mode, &[GHOSTTY], false).is_none());
        let alternate = HEADER.replace("all 0", "all 1");
        assert!(parse(&alternate, &[GHOSTTY], true).is_none());
        assert!(parse(&alternate, &[GHOSTTY], false).is_some());
        let unknown = GHOSTTY.replace("12 24", "0 0");
        assert!(parse(HEADER, &[&unknown], false).is_none());
        let synchronized = format!("{}1", HEADER.strip_suffix('0').unwrap());
        assert!(parse(&synchronized, &[GHOSTTY], true).is_none());
        assert!(parse(&synchronized, &[GHOSTTY], false).is_some());
        assert!(parse(HEADER.strip_suffix(" 0").unwrap(), &[GHOSTTY], true).is_none());
        let stale_tty = HEADER.replace("/dev/tty", "/dev/other");
        assert!(parse(&stale_tty, &[GHOSTTY], true).is_none());
    }

    #[test]
    fn bounds_stalled_and_oversized_observer_output() {
        let mut stalled = Command::new("/bin/sleep");
        stalled.arg("2");
        assert_eq!(
            bounded_output(stalled).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );

        let mut oversized = Command::new("/bin/dd");
        oversized.args(["if=/dev/zero", "bs=65536", "count=1"]);
        assert_eq!(
            bounded_output(oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
