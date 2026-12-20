//! Reconcile the authoritative client route on a window event, a session hint,
//! or the audit timer. All tmux commands run on the same background worker.

use super::window_events::WindowEvents;
use super::{
    LAST_GENERATION, ROUTE_STABLE_INTERVAL, ROUTE_TRANSITION_INTERVAL, ROUTE_UNAVAILABLE_INTERVAL,
    Redraw, Route, Target,
};
use crate::wait::poll_until;
use paneskin_runtime::{
    TMUX_PENDING_SNAPSHOT, TmuxBlankProbe, TmuxBlankResult, TmuxLayout, TmuxObservationRequest,
};
use rustix::event::{PollFd, PollFlags};
use std::io;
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
        let state = Arc::new(AtomicU64::new(TMUX_PENDING_SNAPSHOT));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = UnixDatagram::pair().ok()?;
        sender.set_nonblocking(true).ok()?;
        receiver.set_nonblocking(true).ok()?;
        let wake = Arc::new(sender);
        let request_wake = Arc::clone(&wake);
        let (mut probe, requests, results) =
            TmuxBlankProbe::pair_with_wake(move || signal(&request_wake));
        let notify = probe.completion_notifier();
        let layout = probe.track_layout();
        let worker = Worker {
            target: Target::current(Arc::clone(&layout))?,
            state: Arc::clone(&state),
            coverage: Coverage {
                cleanup: probe.track_cleanup_route(),
                layout,
            },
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

#[derive(Default)]
pub(super) struct Coverage {
    pub(super) cleanup: Arc<AtomicU64>,
    pub(super) layout: Arc<TmuxLayout>,
}

impl Coverage {
    fn publish(&self, route: Option<&Route>, snapshot: u64) {
        let all = route.is_some_and(|r| r.sends_to_hidden);
        let visible = route.is_some_and(|r| {
            r.clients
                .iter()
                .all(|c| c.viewing && (!r.split_risk || c.redraw == Redraw::Progress))
        });
        // A limited split needs new progress from every viewer. Withdraw
        // the old coverage before the session can see the downgrade.
        self.cleanup
            .store(if all || visible { snapshot } else { 0 }, Ordering::Release);
        self.layout
            .publish(snapshot, route.is_some_and(|r| r.split_risk), all);
    }
}

pub(super) fn publish_audit(
    state: &AtomicU64,
    coverage: &Coverage,
    observed: Option<&Route>,
    generation: u32,
    reentry: Option<&AtomicU64>,
    changed: bool,
    notify: impl FnOnce(),
) {
    let snapshot = observed.map_or(0, |route| route.publish(generation));
    // A hidden pane cannot draw. Preserve the last verdict until the
    // client returns. Publish the fresh verdict before its visible route
    // so a waking Session cannot mistake a switch back for a denial.
    let verdict_changed = reentry.is_some_and(|check| {
        if snapshot == super::TMUX_HIDDEN_SNAPSHOT {
            return false;
        }
        // Only 'all' keeps forwarding while the client redraws.
        let verified = if observed.is_some_and(|route| route.sends_to_hidden) {
            snapshot
        } else {
            0
        };
        check.swap(verified, Ordering::Release) != verified
    });
    if changed {
        coverage.publish(observed, snapshot);
        state.store(snapshot, Ordering::Release);
    }
    if changed || verdict_changed {
        notify();
    }
}

struct Worker {
    target: Target,
    state: Arc<AtomicU64>,
    coverage: Coverage,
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
        self.coverage.publish(current.as_ref(), snapshot);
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
                self.coverage.publish(None, 0);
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
            let pending = self.coverage.layout.begin_audit();
            let grid = self.coverage.layout.grid_epoch();
            let (mut observed, switched) = watch.reconcile(&self.target, event_ready, audit_replay);
            if pending == 0
                && let Some((before, after)) = current.as_ref().zip(observed.as_mut())
            {
                after.check_redraw(before);
            }
            let missed = switched
                && current
                    .as_ref()
                    .zip(observed.as_ref())
                    .is_some_and(|(before, after)| before.switch_may_have_dropped_graphics(after));
            let changed = missed || observed != current;
            let interval = if changed {
                if missed
                    || !current
                        .as_ref()
                        .zip(observed.as_ref())
                        .is_some_and(|(before, after)| before.preserves_graphics_on(after))
                {
                    generation = generation % LAST_GENERATION + 1;
                }
                ROUTE_TRANSITION_INTERVAL
            } else if observed.is_some() {
                ROUTE_STABLE_INTERVAL
            } else {
                ROUTE_UNAVAILABLE_INTERVAL
            };
            let mut wake = false;
            publish_audit(
                &self.state,
                &self.coverage,
                observed.as_ref(),
                generation,
                reentry.as_deref(),
                changed,
                || wake = true,
            );
            // Changing pane geometry alone does not replace a client or
            // its image leases. It still invalidates pending grid work.
            if self.coverage.layout.finish_audit(pending)
                || wake
                || grid != self.coverage.layout.grid_epoch()
            {
                notify();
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
    let request = PollFd::new(receiver, PollFlags::IN);
    let Some(waiter) = waiter else {
        return Ok((poll_until(&mut [request], deadline)?, false));
    };
    let mut fds = [request, PollFd::new(waiter, PollFlags::IN)];
    poll_until(&mut fds, deadline)?;
    Ok((!fds[0].revents().is_empty(), !fds[1].revents().is_empty()))
}
