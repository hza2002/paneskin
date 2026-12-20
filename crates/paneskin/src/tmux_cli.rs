//! Read-only observations of the pane's tmux route. The worker never talks to
//! the wrapped application's terminal or changes the server configuration.

mod blank;
mod observer;
mod window_events;

pub(crate) use observer::Observer;

use crate::wait::poll_until;
use paneskin_runtime::{TMUX_HIDDEN_SNAPSHOT, TMUX_LOCAL_FILE_CLIENT, TmuxLayout};
use rustix::event::{PollFd, PollFlags};
use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

const OBSERVATION_TIMEOUT: Duration = Duration::from_millis(180);
const ROUTE_TRANSITION_INTERVAL: Duration = Duration::from_millis(250);
const ROUTE_STABLE_INTERVAL: Duration = Duration::from_millis(750);
const ROUTE_UNAVAILABLE_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_OUTPUT: usize = 32 * 1024;

// Ask the pane's server, whose codepoint-widths can override Unicode defaults.
// Probe the base separately so a zero-width base cannot mask a spacing mark.
static ROUTE_FORMAT: LazyLock<String> = LazyLock::new(|| {
    use paneskin_runtime::graphics::placeholder::{GLYPH, MARKS};

    let mut format = String::from("#{pid} #{pane_id} #{pane_tty} #{w;l:");
    format.push(GLYPH);
    format.push_str("}:#{w;l:");
    format.extend(MARKS);
    format.push_str(concat!(
        "} #{window_panes} #{window_id} #{pane_in_mode} #{allow-passthrough} #{alternate_on} #{pane_height}",
        " #{origin_flag} #{insert_flag} #{wrap_flag} #{scroll_region_upper} #{scroll_region_lower}",
        " #{alternate-screen} #{window_zoomed_flag} #{pane_active} #{synchronized_output_flag}",
        "#{?pane_grid_transaction,:#{pane_grid_transaction},} #{codepoint-widths}",
    ));
    format
});
const CLIENT_FORMAT: &str = "#{client_pid} #{client_created} #{client_control_mode} #{session_id} #{window_id} #{client_termname} #{client_termfeatures} #{client_cell_width} #{client_cell_height} #{client_flags} #{?client_tty,#{client_tty},-} #{W:#{window_id}~,#{window_id}~} #{client_written}";
// Hidden and pending reserve the same upper word. Strip the locality
// flag before choosing the highest generation that cannot alias either.
const RESERVED_GENERATION: u32 =
    ((TMUX_HIDDEN_SNAPSHOT & !TMUX_LOCAL_FILE_CLIENT) >> u32::BITS) as u32;
const LAST_GENERATION: u32 = RESERVED_GENERATION - 1;

// Only used to schedule a best-effort deletion in a split window.
// An advancing output counter never confirms delivery of a graphics packet.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Redraw {
    Unknown,
    Waiting(u64),
    Progress,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Client {
    pid: u32,
    created: u64,
    session: u32,
    viewing: bool,
    width: u16,
    height: u16,
    redraw: Redraw,
}

#[derive(Debug, PartialEq, Eq)]
struct Route {
    window: u32,
    sends_to_hidden: bool,
    split_risk: bool,
    local_files: bool,
    clients: Vec<Client>,
}

impl Route {
    fn window_filter(&self) -> String {
        use std::fmt::Write as _;

        let sessions: std::collections::BTreeSet<_> =
            self.clients.iter().map(|client| client.session).collect();
        let mut session_list = String::from("|");
        for session in sessions {
            write!(&mut session_list, "${session}|").expect("write to string");
        }
        let window = self.window;
        format!(
            "#{{&&:#{{m:*|#{{session}}|*,{session_list}}},#{{||:#{{==:#{{old_window}},@{window}}},#{{==:#{{new_window}},@{window}}}}}}}"
        )
    }

    fn publish(&self, generation: u32) -> u64 {
        let Some(client) = self
            .clients
            .iter()
            .filter(|client| client.viewing)
            .min_by_key(|client| u32::from(client.width) * u32::from(client.height))
        else {
            return TMUX_HIDDEN_SNAPSHOT;
        };
        let locality = if self.local_files {
            TMUX_LOCAL_FILE_CLIENT
        } else {
            0
        };
        u64::from(client.width)
            | (u64::from(client.height) << u16::BITS)
            | (u64::from(generation) << u32::BITS)
            | locality
    }

    fn is_visible(&self) -> bool {
        self.clients.iter().any(|client| client.viewing)
    }

    fn check_redraw(&mut self, previous: &Self) {
        if !self.split_risk || self.sends_to_hidden || !previous.preserves_graphics_on(self) {
            return;
        }
        // A blocked client defers redraw until its queue drains. Detect
        // progress independently for each viewer, then stop comparing byte
        // counts so normal traffic cannot trigger repeated route changes.
        for (client, old) in self.clients.iter_mut().zip(&previous.clients) {
            if let Redraw::Waiting(now) = client.redraw
                && client.session == old.session
                && match old.redraw {
                    Redraw::Progress => true,
                    Redraw::Waiting(then) => now > then,
                    Redraw::Unknown => false,
                }
            {
                client.redraw = Redraw::Progress;
            }
        }
    }

    fn switch_may_have_dropped_graphics(&self, after: &Self) -> bool {
        if self.sends_to_hidden || !self.preserves_graphics_on(after) {
            return false;
        }
        let Some(remaining) = after.clients.iter().find(|client| client.viewing) else {
            return false;
        };
        // Under 'on', a window event can hide an away/back round trip when the
        // route looks unchanged. A second viewing session can still leave in
        // the same interval and make that round trip look like only a departure.
        self == after
            || self
                .clients
                .iter()
                .any(|client| client.viewing && client.session != remaining.session)
    }

    /// A newly visible client under 'on' can have missed frame edits while
    /// showing another window. Under 'all' the same terminal keeps receiving
    /// image commands, so restoring its grid does not require a fresh upload.
    fn preserves_graphics_on(&self, other: &Self) -> bool {
        fn identity(client: &Client) -> (u32, u64, u16, u16) {
            (client.pid, client.created, client.width, client.height)
        }

        self.window == other.window
            && self.sends_to_hidden == other.sends_to_hidden
            && self.local_files == other.local_files
            && self
                .clients
                .iter()
                .map(identity)
                .eq(other.clients.iter().map(identity))
            && (other.sends_to_hidden
                || self
                    .clients
                    .iter()
                    .zip(&other.clients)
                    .all(|(before, after)| before.viewing || !after.viewing))
    }
}

struct Target {
    limited_split: Cell<bool>,
    layout: Arc<TmuxLayout>,
    socket: PathBuf,
    server: u32,
    pane: String,
    tty: OsString,
}

impl Target {
    fn current(layout: Arc<TmuxLayout>) -> Option<Self> {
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
        let name = rustix::termios::ttyname(io::stdout(), Vec::new()).ok()?;
        let tty = OsString::from_vec(name.into_bytes());
        Some(Self {
            limited_split: Cell::default(),
            layout,
            socket,
            server,
            pane,
            tty,
        })
    }

    fn snapshot_command(&self) -> Command {
        let mut command = Command::new("tmux");
        command.args(["-N", "-S"]).arg(&self.socket).args([
            "display-message",
            "-p",
            "-t",
            &self.pane,
            &ROUTE_FORMAT,
            ";",
            "list-clients",
            "-F",
            CLIENT_FORMAT,
        ]);
        command
    }

    fn observe(&self, initial: bool) -> Option<Route> {
        let output = bounded_output(self.snapshot_command()).ok()?;
        self.parse(&output, initial, crate::local_ghostty::owns_tmux_client)
    }

    fn parse(
        &self,
        output: &str,
        initial: bool,
        is_local_recipient: impl Fn(u32, u64, &str) -> bool,
    ) -> Option<Route> {
        let mut lines = output.lines();
        let mut header = lines.next()?.split_whitespace();
        if number::<u32>(&mut header)? != self.server
            || header.next()? != self.pane
            || OsStr::new(header.next()?) != self.tty
        {
            return None;
        }
        let placeholder_widths = header.next()?;
        let panes = number::<NonZeroU32>(&mut header)?;
        let window = id(header.next()?, '@')?;
        let in_mode = header.next()? != "0";
        let passthrough = header.next()?;
        let alternate = header.next()?;
        let height = number::<u16>(&mut header)?;
        let origin = header.next()?;
        let insert = header.next()?;
        let wrap = header.next()?;
        let upper = number::<u16>(&mut header)?;
        let lower = number::<u16>(&mut header)?;
        let alternate_enabled = flag(&mut header)?;
        let zoomed = flag(&mut header)?;
        let active = flag(&mut header)?;
        let synchronized = header.next()?;
        // An unusable route can still prove that a limited split existed.
        // Record it before rejecting copy mode, incompatible widths or an
        // unsupported viewer. A sibling can close before the next audit.
        if panes.get() > 1 && passthrough == "on" {
            // Keep this worker-local until the full route is published.
            self.limited_split.set(true);
        }
        // Bind the optional field to the preceding flag. Older servers
        // expand the conditional to nothing, leaving width entries intact.
        let (synchronized, grid) = match synchronized.split_once(':') {
            Some((flag, advertised)) => {
                let epoch = advertised.strip_prefix("1.")?;
                if epoch.starts_with('0') || !epoch.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                (flag, Some(epoch.parse::<NonZeroU32>().ok()?))
            }
            None => (synchronized, None),
        };
        if !self
            .layout
            .publish_grid(id(&self.pane, '%')?, grid, initial)
        {
            return None;
        }
        let compatible = placeholder_widths == "1:0" && header.all(compatible_width);
        self.layout.publish_widths(compatible);
        if !compatible || !alternate_enabled || in_mode || !matches!(passthrough, "on" | "all") {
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

        // A zoomed pane still has siblings. Joining panes can queue a
        // second redraw before the client has even received the first.
        let split_risk = panes.get() > 1 || self.limited_split.get();
        let sends_to_hidden = passthrough == "all";
        let mut clients = Vec::new();
        let mut local_files = true;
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
            let session = id(fields.next()?, '$')?;
            let current = id(fields.next()?, '@')?;
            let terminal = fields.next()?;
            let features = fields.next()?;
            let width = number(&mut fields)?;
            let height = number(&mut fields)?;
            let flags = fields.next()?;
            let tty = fields.next()?;
            // Zoom hides every other pane in the same window. Keep those
            // clients in the route so 'on' can retry cleanup after unzoom.
            let viewing = current == window && (!zoomed || active);
            let linked = fields
                .next()
                .unwrap_or("")
                .split_terminator('~')
                .any(|value| id(value, '@') == Some(window));
            if current != window && !linked {
                continue;
            }
            if flags.split(',').any(|flag| flag == "suspended") {
                // A suspended client cannot receive graphics now. Use inline
                // transfers so it can safely resume between observations.
                local_files = false;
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
                local_files = false;
                continue;
            }
            if viewing && (width == 0 || height == 0) {
                return None;
            }
            local_files = local_files && is_local_recipient(pid, created, tty);
            let redraw = if viewing && split_risk && !sends_to_hidden {
                number(&mut fields).map_or(Redraw::Unknown, Redraw::Waiting)
            } else {
                Redraw::Unknown
            };
            clients.push(Client {
                pid,
                created,
                session,
                viewing,
                width,
                height,
                redraw,
            });
        }
        clients.sort_unstable();
        if clients.is_empty() {
            return None;
        }
        let route = Route {
            window,
            sends_to_hidden,
            split_risk,
            local_files,
            clients,
        };
        (!initial || route.is_visible()).then_some(route)
    }
}

// tmux accepts a literal, U+hex or U+hex-U+hex. Width conflicts
// undermine the application cursor proof even before the theme draws.
fn compatible_width(entry: &str) -> bool {
    fn codepoint(value: &str) -> Option<char> {
        char::from_u32(u32::from_str_radix(value.strip_prefix("U+")?, 16).ok()?)
    }
    let Some((key, width)) = entry.split_once('=') else {
        return false;
    };
    let Ok(width @ 0..=2) = width.parse::<u8>() else {
        return false;
    };
    let mut literal = key.chars();
    let (first, last) = if let (Some(ch), None) = (literal.next(), literal.next()) {
        (ch, ch)
    } else {
        let (start, end) = key.split_once('-').unwrap_or((key, key));
        let (Some(first), Some(last)) = (codepoint(start), codepoint(end)) else {
            return false;
        };
        (first, last)
    };
    first <= last && paneskin_runtime::TmuxLayout::accepts_width(first..=last, width)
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

fn flag(fields: &mut std::str::SplitWhitespace<'_>) -> Option<bool> {
    match fields.next()? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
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
        while read_chunk(&mut stdout, &mut output, deadline)? {}
        if wait_success(&mut child, deadline)? {
            String::from_utf8(output).map_err(io::Error::other)
        } else {
            Err(io::Error::other("tmux observation failed"))
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// Append one bounded read. A false result denotes EOF.
fn read_chunk(
    stdout: &mut std::process::ChildStdout,
    output: &mut Vec<u8>,
    deadline: Instant,
) -> io::Result<bool> {
    if Instant::now() >= deadline
        || !poll_until(&mut [PollFd::new(stdout, PollFlags::IN)], deadline)?
    {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let mut chunk = [0; 4096];
    let count = stdout.read(&mut chunk)?;
    if output.len() + count > MAX_OUTPUT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    output.extend_from_slice(&chunk[..count]);
    Ok(count != 0)
}

fn wait_success(child: &mut std::process::Child, deadline: Instant) -> io::Result<bool> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "142 %7 /dev/tty 1:0 1 @25 0 all 0 35 0 0 1 0 34 1 0 1 0";
    const GHOSTTY: &str =
        "321 1703000100 0 $2 @25 xterm-ghostty 256,RGB 12 24 attached,UTF-8 /dev/ttys001 @25~";
    const SMALLER: &str =
        "322 1703000200 0 $10 @25 xterm-ghostty RGB 10 20 attached,UTF-8 /dev/ttys002 @25~";
    const OTHER_WINDOW: &str =
        "323 1703000300 0 $1 @31 vt100 256 8 16 attached,UTF-8 /dev/ttys003 @32~@31~";
    const LINKED_WINDOW: &str =
        "323 1703000300 0 $1 @31 vt100 256 8 16 attached,UTF-8 /dev/ttys003 @25~@31~";

    fn test_target() -> Target {
        Target {
            limited_split: Cell::default(),
            layout: Arc::default(),
            server: 142,
            pane: "%7".into(),
            socket: "/tmp/paneskin-test-unused".into(),
            tty: "/dev/tty".into(),
        }
    }

    fn parse(header: &str, clients: &[&str], initial: bool) -> Option<Route> {
        parse_with_locality(header, clients, initial, |_, _, _| false)
    }

    fn parse_with_locality(
        header: &str,
        clients: &[&str],
        initial: bool,
        is_local_recipient: impl Fn(u32, u64, &str) -> bool,
    ) -> Option<Route> {
        test_target().parse(
            &format!("{header}\n{}", clients.join("\n")),
            initial,
            is_local_recipient,
        )
    }

    #[test]
    fn grid_protocol_is_bound_to_the_initial_server_pane_and_monotonic_epoch() {
        let target = test_target();
        let observe = |header: &str, initial| {
            target.parse(&format!("{header}\n{GHOSTTY}"), initial, |_, _, _| false)
        };
        let route = observe(&format!("{HEADER}:1.23"), true).unwrap();
        assert_eq!(target.layout.grid_epoch(), NonZeroU32::new(23));
        for rejected in [
            HEADER.to_string(),
            format!("{HEADER}:1.22"),
            format!("{HEADER}:2.24"),
            format!("{HEADER}:1.24").replace("%7", "%8"),
            format!("{HEADER}:1.24").replace("/dev/tty", "/dev/other"),
            format!("{HEADER}:1.24").replace("142 ", "143 "),
        ] {
            assert!(observe(&rejected, false).is_none(), "{rejected}");
            assert_eq!(target.layout.grid_epoch(), NonZeroU32::new(23));
        }
        let next = observe(&format!("{HEADER}:1.24 U+2603=1"), false).unwrap();
        assert_eq!(target.layout.grid_epoch(), NonZeroU32::new(24));
        assert_eq!(next, route, "an epoch does not replace the image lease");
        assert!(parse(&format!("{HEADER}:1.1"), &[GHOSTTY], false).is_none());
    }

    #[test]
    fn malformed_grid_advertisements_never_enable_unprotected_edits() {
        for value in [
            "",
            "1.",
            "1.0",
            "1.01",
            "1.+2",
            "1.4294967296",
            "1.2.3",
            "2.1",
            "0",
        ] {
            assert!(
                parse(&format!("{HEADER}:{value}"), &[GHOSTTY], true).is_none(),
                "{value}"
            );
        }
        for value in ["", ":1.1", ":1.4294967295"] {
            assert!(parse(&format!("{HEADER}{value}"), &[GHOSTTY], true).is_some());
            assert!(parse(&format!("{HEADER}{value} U+2588=2"), &[GHOSTTY], true).is_none());
        }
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
    fn window_subscription_uses_unique_attached_session_ids() {
        let matching_client = GHOSTTY.replace("321 ", "329 ");
        let hidden = SMALLER.replace(" @25 ", " @29 ");
        let route = parse(
            HEADER,
            &[&hidden, OTHER_WINDOW, GHOSTTY, &matching_client],
            true,
        )
        .unwrap();
        assert_eq!(
            route.window_filter(),
            "#{&&:#{m:*|#{session}|*,|$2|$10|},#{||:#{==:#{old_window},@25},#{==:#{new_window},@25}}}"
        );
    }

    #[test]
    fn hidden_route_preserves_the_client_cohort() {
        let second_window = GHOSTTY.replace(" @25 ", " @29 ");
        let visible = parse(HEADER, &[GHOSTTY], true).unwrap();
        let hidden = parse(HEADER, &[&second_window], false).unwrap();
        assert!(visible.preserves_graphics_on(&hidden));
        assert!(hidden.preserves_graphics_on(&visible));
        assert_eq!(hidden.publish(9), TMUX_HIDDEN_SNAPSHOT);
        assert!(parse(HEADER, &[&second_window], true).is_none());
        assert!(parse(HEADER, &[OTHER_WINDOW], false).is_none());
    }

    #[test]
    fn zoom_hides_only_other_panes_and_preserves_cleanup_coverage_under_all() {
        use std::sync::atomic::{AtomicU64, Ordering};

        for mode in ["on", "all"] {
            let header = HEADER.replace("all", mode);
            // Vary the final zoom, pane-active and synchronized-output fields.
            let prefix = header.strip_suffix(" 0 1 0").unwrap();
            let visible = parse(&header, &[GHOSTTY], true).unwrap();
            let current_only = GHOSTTY.strip_suffix(" @25~").unwrap();
            for zoomed in [false, true] {
                for active in [false, true] {
                    let header = format!("{prefix} {} {} 0", u8::from(zoomed), u8::from(active));
                    let viewing = !zoomed || active;
                    let route = parse(&header, &[GHOSTTY], false).unwrap();
                    assert_eq!(
                        parse(&header, &[current_only], false).as_ref(),
                        Some(&route)
                    );
                    assert_eq!(route.is_visible(), viewing, "{header}");
                    assert_eq!(parse(&header, &[GHOSTTY], true).is_some(), viewing);
                    assert!(visible.preserves_graphics_on(&route));
                    let reachable = viewing || mode == "all";
                    assert_eq!(route.preserves_graphics_on(&visible), reachable);
                    let state = AtomicU64::new(0);
                    let coverage = observer::Coverage::default();
                    observer::publish_audit(&state, &coverage, Some(&route), 1, None, true, || {});
                    let current = state.load(Ordering::Acquire);
                    assert_eq!(current == TMUX_HIDDEN_SNAPSHOT, !viewing);
                    assert_eq!(
                        coverage.cleanup.load(Ordering::Acquire),
                        if reachable { current } else { 0 }
                    );
                }
            }
            for flags in ["", "0", "1 ?", "? 1", "2 0", "1 2"] {
                assert!(parse(&format!("{prefix} {flags} 0"), &[GHOSTTY], false).is_none());
            }
        }
    }

    #[test]
    fn audit_wakes_once_with_the_matching_route_and_reentry_result() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let route = parse(HEADER, &[GHOSTTY], false).unwrap();
        let away = GHOSTTY.replace(" @25 ", " @29 ");
        let hidden = parse(HEADER, &[&away], false).unwrap();
        let restricted = parse(&HEADER.replace("all", "on"), &[GHOSTTY], false).unwrap();
        let snapshot = AtomicU64::new(TMUX_HIDDEN_SNAPSHOT);
        let coverage = observer::Coverage::default();
        let check = AtomicU64::new(TMUX_HIDDEN_SNAPSHOT);
        for (observed, generation, changed, wake) in [
            (Some(&route), 1, true, true),
            (Some(&route), 1, false, false),
            (Some(&hidden), 1, true, true),
            (Some(&route), 1, true, true),
            (Some(&restricted), 2, true, true),
            (None, 3, true, true),
            (Some(&route), 4, true, true),
        ] {
            let wakes = Cell::new(0);
            let expected = observed.map_or(0, |r| r.publish(generation));
            observer::publish_audit(
                &snapshot,
                &coverage,
                observed,
                generation,
                Some(&check),
                changed,
                || {
                    wakes.set(wakes.get() + 1);
                    assert_eq!(snapshot.load(Ordering::Acquire), expected);
                    assert_eq!(coverage.cleanup.load(Ordering::Acquire), expected);
                    assert_eq!(
                        coverage.layout.forwards_during_redraw(expected),
                        observed.is_some_and(|r| r.sends_to_hidden)
                    );
                    assert_eq!(
                        check.load(Ordering::Acquire),
                        if observed.is_some_and(|r| r.sends_to_hidden) {
                            route.publish(generation)
                        } else {
                            0
                        }
                    );
                },
            );
            assert_eq!(wakes.get(), usize::from(wake));
        }
    }

    #[test]
    fn shared_window_visibility_alone_cannot_retire_an_image() {
        use std::sync::atomic::{AtomicU64, Ordering};

        for count in ["0", "", "?", "1", "2", "9"] {
            for mode in ["on", "all"] {
                let header = HEADER
                    .replace("all", mode)
                    .replace("1:0 1 @", &format!("1:0 {count} @"));
                let route = parse(&header, &[GHOSTTY], true);
                if matches!(count, "0" | "" | "?") {
                    assert!(route.is_none(), "{header}");
                    continue;
                }
                let route = route.unwrap();
                let view = AtomicU64::new(0);
                let coverage = observer::Coverage::default();
                observer::publish_audit(&view, &coverage, Some(&route), 1, None, true, || {});
                let snapshot = view.load(Ordering::Acquire);
                assert_ne!(snapshot, 0);
                assert_eq!(
                    coverage.cleanup.load(Ordering::Acquire) != 0,
                    count == "1" || mode == "all"
                );
                assert_eq!(
                    coverage.layout.shared_unverified(snapshot),
                    count != "1" && mode == "on"
                );
                assert_eq!(
                    coverage.layout.forwards_during_redraw(snapshot),
                    mode == "all"
                );
            }
        }
    }

    #[test]
    fn partial_split_observation_cannot_reuse_prior_cleanup_coverage() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let target = test_target();
        let coverage = observer::Coverage {
            layout: Arc::clone(&target.layout),
            ..Default::default()
        };
        let state = AtomicU64::new(0);
        let split = HEADER.replace("1:0 1 @", "1:0 2 @");
        let all = parse(&split, &[GHOSTTY], false).unwrap();
        observer::publish_audit(&state, &coverage, Some(&all), 1, None, true, || {});
        let snapshot = state.load(Ordering::Acquire);
        assert_eq!(coverage.cleanup.load(Ordering::Acquire), snapshot);
        let next = format!("{}\n{GHOSTTY} 10", split.replace("all", "on"));
        let limited = target
            .parse(&next, false, |_, _, _| {
                // Parsing the header alone must not turn the previous all
                // coverage into evidence of progress under on.
                assert!(
                    !coverage.layout.shared_unverified(snapshot)
                        || coverage.cleanup.load(Ordering::Acquire) != snapshot
                );
                false
            })
            .unwrap();
        observer::publish_audit(&state, &coverage, Some(&limited), 2, None, true, || {});
        assert_eq!(coverage.cleanup.load(Ordering::Acquire), 0);
        assert!(
            coverage
                .layout
                .shared_unverified(state.load(Ordering::Acquire))
        );
    }

    #[test]
    fn rejected_route_still_remembers_an_observed_limited_split() {
        let single = HEADER.replace("all", "on");
        let split = single.replace("1:0 1 @", "1:0 2 @");
        for (header, client) in [
            (split.replace("@25 0", "@25 1"), GHOSTTY),
            (format!("{split} U+2588=2"), GHOSTTY),
            (split, OTHER_WINDOW),
        ] {
            let target = test_target();
            let read = |header, client| {
                target.parse(&format!("{header}\n{client}"), false, |_, _, _| false)
            };
            assert!(read(&header, client).is_none());
            let back = read(&single, GHOSTTY).unwrap();
            assert!(back.split_risk);
            target
                .layout
                .publish(back.publish(1), back.split_risk, back.sends_to_hidden);
            assert!(target.layout.shared_unverified(back.publish(1)));
        }
    }

    #[test]
    fn joining_panes_does_not_prove_a_blocked_client_finished_redrawing() {
        let target = test_target();
        let single = HEADER.replace("all", "on");
        let split = single.replace("1:0 1 @", "1:0 2 @");
        let read = |header: &str, written| {
            target
                .parse(
                    &format!("{header}\n{GHOSTTY} {written}"),
                    false,
                    |_, _, _| false,
                )
                .unwrap()
        };
        assert_eq!(read(&single, 10).clients[0].redraw, Redraw::Unknown);
        let split = read(&split, 10);
        target.layout.publish(split.publish(1), true, false);
        let mut joined = read(&single, 10);
        joined.check_redraw(&split);
        assert_eq!(joined.clients[0].redraw, Redraw::Waiting(10));
        let mut drained = read(&single, 11);
        drained.check_redraw(&joined);
        assert_eq!(drained.clients[0].redraw, Redraw::Progress);
        assert_eq!(read(HEADER, 12).clients[0].redraw, Redraw::Unknown);
    }

    #[test]
    fn retry_waits_for_each_viewer_to_make_progress_without_changing_graphics_permission() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let header = HEADER.replace("all", "on").replace("1:0 1 @", "1:0 2 @");
        let read = |first, second| {
            parse(
                &header,
                &[
                    &format!("{SMALLER} {second}"),
                    &format!("{GHOSTTY} {first}"),
                ],
                false,
            )
            .unwrap()
        };
        let state = AtomicU64::new(0);
        let coverage = observer::Coverage::default();
        let mut prior = read(10, 20);
        let snapshot = prior.publish(1);
        observer::publish_audit(&state, &coverage, Some(&prior), 1, None, true, || {});
        assert_eq!(coverage.cleanup.load(Ordering::Acquire), 0);
        for (first, second, ready) in [(11, 20, false), (11, 21, true), (30, 60, true)] {
            let mut next = read(first, second);
            next.check_redraw(&prior);
            assert!(prior.preserves_graphics_on(&next));
            if first == 30 {
                assert_eq!(next, prior, "normal traffic must stop waking the session");
            }
            observer::publish_audit(
                &state,
                &coverage,
                Some(&next),
                1,
                None,
                next != prior,
                || {},
            );
            assert_eq!(state.load(Ordering::Acquire), snapshot);
            assert_eq!(coverage.cleanup.load(Ordering::Acquire) == snapshot, ready);
            assert!(coverage.layout.shared_unverified(snapshot));
            prior = next;
        }
        // A different client incarnation cannot inherit this evidence.
        let replacement = GHOSTTY.replace("1703000100", "1703000101");
        let mut next = parse(
            &header,
            &[&format!("{SMALLER} 80"), &format!("{replacement} 70")],
            false,
        )
        .unwrap();
        next.check_redraw(&prior);
        observer::publish_audit(&state, &coverage, Some(&next), 2, None, true, || {});
        assert_eq!(coverage.cleanup.load(Ordering::Acquire), 0);
    }

    #[test]
    fn partial_visibility_can_preserve_a_route_but_block_image_cleanup() {
        use std::sync::atomic::{AtomicU64, Ordering};

        let away = GHOSTTY.replace(" @25 ", " @29 ");
        let snapshot = AtomicU64::new(0);
        let coverage = observer::Coverage::default();
        for mode in ["on", "all"] {
            for viewers in [vec![GHOSTTY, SMALLER], vec![&away, SMALLER], vec![&away]] {
                let route = parse(&HEADER.replace("all", mode), &viewers, false).unwrap();
                observer::publish_audit(&snapshot, &coverage, Some(&route), 1, None, true, || {});
                let current = snapshot.load(Ordering::Acquire);
                assert_ne!(current, 0);
                let reachable = mode == "all" || viewers.contains(&GHOSTTY);
                assert_eq!(
                    coverage.cleanup.load(Ordering::Acquire),
                    if reachable { current } else { 0 }
                );
            }
        }
    }

    #[test]
    fn a_returning_viewer_requires_replay_when_passthrough_is_on() {
        let header = HEADER.replace("all", "on");
        let other_window = SMALLER.replace(" @25 ", " @29 ");
        let both_viewing = parse(&header, &[GHOSTTY, SMALLER], true).unwrap();
        let one_viewing = parse(&header, &[GHOSTTY, &other_window], false).unwrap();
        assert!(both_viewing.preserves_graphics_on(&one_viewing));
        assert!(!one_viewing.preserves_graphics_on(&both_viewing));

        let suspended = SMALLER.replace("UTF-8", "UTF-8,suspended");
        let suspended = parse(HEADER, &[GHOSTTY, &suspended], false).unwrap();
        let resumed = parse(HEADER, &[GHOSTTY, SMALLER], false).unwrap();
        assert!(!suspended.preserves_graphics_on(&resumed));
        assert!(!resumed.preserves_graphics_on(&suspended));
    }

    #[test]
    fn coalesced_switch_can_hide_a_return_behind_another_viewer_leaving() {
        let header = HEADER.replace("all", "on");
        let smaller_hidden = SMALLER.replace("@25 xterm", "@29 xterm");
        let viewer_hidden = GHOSTTY.replace("@25 xterm", "@29 xterm");
        let before = parse(&header, &[GHOSTTY, SMALLER], true).unwrap();
        let after = parse(&header, &[GHOSTTY, &smaller_hidden], false).unwrap();
        assert!(before.preserves_graphics_on(&after));
        assert!(before.switch_may_have_dropped_graphics(&after));

        let alone = parse(&header, &[GHOSTTY], true).unwrap();
        let hidden = parse(&header, &[&viewer_hidden], false).unwrap();
        assert!(alone.switch_may_have_dropped_graphics(&alone));
        assert!(!alone.switch_may_have_dropped_graphics(&hidden));
        let before = parse(HEADER, &[GHOSTTY, SMALLER], true).unwrap();
        let after = parse(HEADER, &[GHOSTTY, &smaller_hidden], false).unwrap();
        assert!(!before.switch_may_have_dropped_graphics(&after));
    }

    #[test]
    fn file_transport_requires_every_linked_recipient_and_changes_the_incarnation() {
        let hidden = SMALLER.replace(" @25 ", " @29 ");
        let local = |pid, _, tty: &str| (pid, tty) == (321, "/dev/ttys001");
        let only_local =
            parse_with_locality(HEADER, &[GHOSTTY, OTHER_WINDOW], true, local).unwrap();
        assert_eq!(
            only_local.publish(9),
            TMUX_LOCAL_FILE_CLIENT | (9 << 32) | (24 << 16) | 12
        );
        let includes_remote =
            parse_with_locality(HEADER, &[GHOSTTY, &hidden], true, local).unwrap();
        assert_eq!(includes_remote.publish(9), (9 << 32) | (24 << 16) | 12);
        let now_local =
            parse_with_locality(HEADER, &[GHOSTTY, &hidden], true, |_, _, _| true).unwrap();
        assert!(!includes_remote.preserves_graphics_on(&now_local));
        let returning_suspended = hidden.replace("UTF-8", "UTF-8,suspended");
        let suspended =
            parse_with_locality(HEADER, &[GHOSTTY, &returning_suspended], true, local).unwrap();
        assert_eq!(suspended.publish(9), (9 << 32) | (24 << 16) | 12);

        let max_dimensions = GHOSTTY.replace("12 24", "65535 65535");
        let max_snapshot = parse_with_locality(HEADER, &[&max_dimensions], true, local)
            .unwrap()
            .publish(LAST_GENERATION);
        assert_ne!(max_snapshot, TMUX_HIDDEN_SNAPSHOT);
        assert_ne!(max_snapshot, paneskin_runtime::TMUX_PENDING_SNAPSHOT);
    }

    #[test]
    fn pane_width_overrides_must_preserve_the_application_grid_and_native_writes() {
        for initial in [true, false] {
            for widths in [
                "U+00B7=2",
                "·=0",
                "U+2500=2",
                "U+2588=2",
                "U+2580-U+259F=0",
                "U+27ff-U+2800=2",
                "U+28ff=2",
                "U+4e00=1",
                "界=0",
                "，=1",
                "U+9fff-U+a001=0",
                "U+4e00-U+28ff=1",
                "invalid",
                "U+2588=3",
                "U+00b7=2 U+2500=0",
            ] {
                assert!(
                    parse(&format!("{HEADER} {widths}"), &[GHOSTTY], initial).is_none(),
                    "{widths}"
                );
            }
            for widths in [
                "U+00B7=1",
                "U+4e00-U+9FFF=2",
                "U+2580-U+259F=1",
                "U+e000-U+f8ff=2",
                "U+1f600=1 界=2 ·=1",
            ] {
                assert!(
                    parse(&format!("{HEADER} {widths}"), &[GHOSTTY], initial).is_some(),
                    "{widths}"
                );
            }
        }
    }

    #[test]
    fn placeholder_and_combining_widths_must_match_on_every_observation() {
        for initial in [true, false] {
            assert!(parse(HEADER, &[GHOSTTY], initial).is_some());
            for widths in ["2:0", "0:0", "1:1", "1:2", "1:", ":0", "", "unknown"] {
                let header = HEADER.replace("1:0", widths);
                assert!(parse(&header, &[GHOSTTY], initial).is_none(), "{widths:?}");
            }
        }
    }

    #[test]
    fn only_explicitly_inactive_sync_permits_the_initial_route() {
        for mode in ["on", "all"] {
            for rows in [1, 35, 256] {
                let pane = format!(
                    "142 %7 /dev/tty 1:0 1 @25 0 {mode} 0 {rows} 0 0 1 0 {} 1 0 1",
                    rows - 1
                );
                for sync in ["0", "1", "", "unknown"] {
                    let header = format!("{pane} {sync}");
                    assert_eq!(
                        parse(&header, &[GHOSTTY], true).is_some(),
                        sync == "0",
                        "initial route for {header:?}"
                    );
                }
            }
        }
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
