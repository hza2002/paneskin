//! Reconcile the authoritative client route on a window event, a session hint,
//! or the audit timer. All tmux commands run on the same background worker.

use super::window_events::WindowEvents;
use super::{
    LAST_GENERATION, ROUTE_STABLE_INTERVAL, ROUTE_TRANSITION_INTERVAL, ROUTE_UNAVAILABLE_INTERVAL,
    Route, Target,
};
use paneskin_runtime::{
    TMUX_PENDING_SNAPSHOT, TmuxBlankProbe, TmuxBlankResult, TmuxObservationRequest,
};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

pub(crate) struct Observer {
    probe: Option<TmuxBlankProbe>,
    state: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    wake: Arc<UnixDatagram>,
    worker: Option<JoinHandle<()>>,
}

impl Observer {
    pub(crate) fn start() -> Option<Self> {
        let target = Target::current()?;
        let state = Arc::new(AtomicU64::new(TMUX_PENDING_SNAPSHOT));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = UnixDatagram::pair().ok()?;
        sender.set_nonblocking(true).ok()?;
        receiver.set_nonblocking(true).ok()?;
        let wake = Arc::new(sender);
        let request_wake = Arc::clone(&wake);
        let (probe, requests, results) =
            TmuxBlankProbe::pair_with_wake(move || signal(&request_wake));
        let notify = probe.completion_notifier();
        let worker = Worker {
            target,
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
            receiver,
            requests,
            results,
        };
        let worker = thread::Builder::new()
            .name("paneskin-tmux".into())
            .spawn(move || worker.run(notify))
            .ok()?;
        Some(Self {
            probe: Some(probe),
            state,
            stop,
            wake,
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
        self.stop.store(true, Ordering::Release);
        signal(&self.wake);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn signal(socket: &UnixDatagram) {
    // A full socket is already readable. The request itself stays in the queue.
    loop {
        match socket.send(&[1]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            _ => return,
        }
    }
}

struct Worker {
    target: Target,
    state: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    receiver: UnixDatagram,
    requests: Receiver<TmuxObservationRequest>,
    results: SyncSender<TmuxBlankResult>,
}

impl Worker {
    fn run(self, notify: impl Fn()) {
        let mut generation = 1;
        let mut current = self.target.observe(true);
        let snapshot = current
            .as_ref()
            .map_or(0, |route| route.publish(generation));
        // Initial inheritance must have been observed before the child wrote.
        let accepted = self.state.compare_exchange(
            TMUX_PENDING_SNAPSHOT,
            snapshot,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        if accepted.is_err() {
            return;
        }
        // Wake a held first write on either success or failure. In particular,
        // an unavailable route has no later observer event to release it.
        notify();
        let Some(route) = current.as_ref() else {
            return;
        };
        let mut watch = WindowWatch {
            native: true,
            filter: route.window_filter(),
            waiter: None,
        };
        let mut last = Instant::now();
        let mut next = last;
        let mut reentry = None;
        while !self.stop.load(Ordering::Acquire) {
            let Ok((request_ready, event_ready)) =
                ready(&self.receiver, watch.waiter.as_ref(), next)
            else {
                self.state.store(0, Ordering::Release);
                notify();
                return;
            };
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            if request_ready && self.service_request(&notify, &mut reentry) {
                next = next.min(last + ROUTE_TRANSITION_INTERVAL);
            }
            if self.stop.load(Ordering::Acquire) || (!event_ready && Instant::now() < next) {
                continue;
            }

            let audit_replay = current
                .as_ref()
                .is_some_and(|route| !route.sends_to_hidden && route.is_visible());
            let (observed, switched) = watch.reconcile(&self.target, event_ready, audit_replay);
            let missed = switched
                && current
                    .as_ref()
                    .zip(observed.as_ref())
                    .is_some_and(|(before, after)| before.switch_may_have_dropped_graphics(after));
            let interval = if missed || observed != current {
                if missed
                    || !current
                        .as_ref()
                        .zip(observed.as_ref())
                        .is_some_and(|(before, after)| before.preserves_graphics_on(after))
                {
                    generation = generation % LAST_GENERATION + 1;
                }
                self.state.store(
                    observed
                        .as_ref()
                        .map_or(0, |route| route.publish(generation)),
                    Ordering::Release,
                );
                notify();
                ROUTE_TRANSITION_INTERVAL
            } else if observed.is_some() {
                ROUTE_STABLE_INTERVAL
            } else {
                ROUTE_UNAVAILABLE_INTERVAL
            };
            // Under 'on', tmux can discard image commands during a client
            // redraw, even after the pane has processed the entire update.
            // Only an audit started after this entry can release its hold.
            if let Some(check) = &reentry {
                let verified = observed
                    .as_ref()
                    .filter(|route| route.sends_to_hidden)
                    .map_or(0, |route| route.publish(generation));
                if check.swap(verified, Ordering::Release) != verified {
                    notify();
                }
            }
            last = Instant::now();
            next = last + interval;
            if observed != current
                && watch.native
                && let Some(route) = &observed
            {
                let filter = route.window_filter();
                if filter != watch.filter {
                    watch.filter = filter;
                    next = last;
                }
            }
            current = observed;
        }
    }

    /// Return true when the reactor requested an early (rate-limited) route audit.
    fn service_request(&self, notify: &impl Fn(), reentry: &mut Option<Arc<AtomicU64>>) -> bool {
        let _ = self.receiver.recv(&mut [0]);
        match self.requests.try_recv() {
            Ok(TmuxObservationRequest::Route) => true,
            Ok(TmuxObservationRequest::Reentry(check)) => {
                *reentry = Some(check);
                true
            }
            Ok(TmuxObservationRequest::Blank(request)) => {
                let (default_blank, overlay) = self.target.blank(&request).unwrap_or_default();
                if self
                    .results
                    .try_send(TmuxBlankResult {
                        request,
                        default_blank,
                        overlay,
                    })
                    .is_ok()
                {
                    notify();
                }
                false
            }
            Err(_) => false,
        }
    }
}

struct WindowWatch {
    native: bool,
    filter: String,
    waiter: Option<WindowEvents>,
}

impl WindowWatch {
    fn reconcile(
        &mut self,
        target: &Target,
        event_ready: bool,
        audit_replay: bool,
    ) -> (Option<Route>, bool) {
        let previous = self.waiter.take();
        let mut completed = event_ready;
        let mut snapshot = None;
        if self.native {
            // Only a visible 'on' route can need a replay solely because of
            // an event. At a timer handoff ask tmux
            // whether the previous waiter fired before this snapshot. A later
            // event belongs to the successor, even if both pipes become ready.
            let previous_id = previous
                .as_ref()
                .filter(|_| audit_replay && !event_ready)
                .map(WindowEvents::id);
            match WindowEvents::start(target.snapshot_command(), &self.filter, previous_id) {
                Ok((waiter, output, fired_before_snapshot)) => {
                    self.waiter = Some(waiter);
                    snapshot = Some(output);
                    completed |= fired_before_snapshot;
                }
                Err(error) => {
                    if error.kind() == io::ErrorKind::UnexpectedEof {
                        // A tmux without wait-for -E rejects the command
                        // before it can emit a complete snapshot.
                        self.native = false;
                    }
                }
            }
        }

        let switched = match previous.filter(|_| completed).map(WindowEvents::finish) {
            Some(Ok(true)) => true,
            Some(Ok(false)) => {
                self.native = false;
                self.waiter = None;
                false
            }
            _ => false,
        };
        let observed = match snapshot {
            Some(output) => target.parse(&output, false, crate::local_ghostty::owns_tmux_client),
            None => target.observe(false),
        };
        (observed, switched)
    }
}

/// The local request socket and the one-shot tmux client share a single wait.
/// stdout becoming readable is only a hint to re-query the complete route.
fn ready(
    receiver: &UnixDatagram,
    waiter: Option<&WindowEvents>,
    deadline: Instant,
) -> io::Result<(bool, bool)> {
    let mut fds =
        [receiver.as_raw_fd(), waiter.map_or(-1, AsRawFd::as_raw_fd)].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = remaining.as_nanos().div_ceil(1_000_000) as i32;
        // SAFETY: both descriptor owners stay alive while poll uses this array.
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
        if result >= 0 {
            return Ok((fds[0].revents != 0, fds[1].revents != 0));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
