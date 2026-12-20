//! Initial pane blank-cell proof requested after a recognized application redraw.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, OnceLock, Weak};

use polling::Poller;

use crate::presentation::CellRegion;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct TmuxBlankRequest {
    pub version: u64,
    pub rows: u16,
    pub columns: u16,
    pub cursor_row: u16,
    pub cursor_column: u16,
    pub region: Option<CellRegion>,
    pub witness_row: u16,
    pub witness_column: u16,
    pub witness: char,
    pub overlay: Option<CellRegion>,
}

impl TmuxBlankRequest {
    pub(super) fn current_header(
        self,
        version: u64,
        target: Option<CellRegion>,
    ) -> Option<CellRegion> {
        // The blank witness can outlive unrelated writes. Historical styles
        // cannot: an app could redraw the same glyph with a different pen.
        (self.version == version && self.overlay == target)
            .then_some(self.overlay)
            .flatten()
    }
}

/// A bounded style observation from the pane's own tmux grid. The SGR
/// parameters are interpreted against a default pen and checked again by
/// the renderer's strict rendition parser.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TmuxCapturedCell {
    pub glyph: char,
    pub sgr: Vec<u16>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TmuxBlankResult {
    pub request: TmuxBlankRequest,
    pub default_blank: bool,
    pub overlay: Option<Vec<TmuxCapturedCell>>,
}

impl TmuxCapturedCell {
    /// Bound both sides of the observer channel. Each captured cell retains
    /// its original glyph and SGR history until the header is validated.
    pub const MAX_CELLS: usize = 128;
    pub const MAX_SGR_PARAMS: usize = 64;

    /// Reject empty, overflowing and over-budget captures before allocating.
    pub fn count_for(area: CellRegion) -> Option<usize> {
        area.column.checked_add(area.width)?;
        area.row.checked_add(area.height)?;
        let count = usize::from(area.width) * usize::from(area.height);
        (1..=Self::MAX_CELLS).contains(&count).then_some(count)
    }
}

pub enum TmuxObservationRequest {
    Blank(TmuxBlankRequest),
    Route,
    /// For this alternate-screen entry only, publish the freshly observed
    /// client snapshot if passthrough survives redraw, or zero otherwise.
    /// Keep it current until the next entry. Never reuse a previous check.
    Reentry(Arc<AtomicU64>),
}

pub struct TmuxBlankProbe {
    wake: Arc<OnceLock<Weak<Poller>>>,
    pub(super) cleanup_route: Option<Arc<AtomicU64>>,
    pub(super) redraw_route: Option<Arc<AtomicU64>>,
    wake_observer: Box<dyn Fn() + Send>,
    request: SyncSender<TmuxObservationRequest>,
    pub(super) result: Receiver<TmuxBlankResult>,
}

impl TmuxBlankProbe {
    /// Publish the matching client snapshot when passthrough reaches every
    /// tracked client, or zero when a client could miss an image deletion.
    /// This may change even when the visible pane dimensions do not.
    pub fn track_cleanup_route(&mut self) -> Arc<AtomicU64> {
        Arc::clone(self.cleanup_route.get_or_insert_with(Arc::default))
    }

    /// Publish the matching route only if all recipients also receive
    /// passthrough while tmux is redrawing after a geometry change.
    pub fn track_redraw_route(&mut self) -> Arc<AtomicU64> {
        Arc::clone(self.redraw_route.get_or_insert_with(Arc::default))
    }

    pub(in crate::session) fn bind(&self, poller: &Arc<Poller>) {
        let _ = self.wake.set(Arc::downgrade(poller));
    }

    /// Signal the session once a result is queued, even when the app is idle.
    pub fn completion_notifier(&self) -> impl Fn() + Send + 'static + use<> {
        let wake = Arc::clone(&self.wake);
        move || {
            if let Some(poller) = wake.get().and_then(Weak::upgrade) {
                // The route timer also checks for completions if notification fails.
                let _ = poller.notify();
            }
        }
    }

    /// One outstanding request and result per session. The observer uses its
    /// existing worker to return a blank-row verdict and validated header cells.
    pub fn pair() -> (
        Self,
        Receiver<TmuxObservationRequest>,
        SyncSender<TmuxBlankResult>,
    ) {
        Self::pair_with_wake(|| {})
    }

    /// The wake runs on the session reactor after enqueueing a request and
    /// must not block. It lets the observer share its wait with external events.
    pub fn pair_with_wake(
        wake_observer: impl Fn() + Send + 'static,
    ) -> (
        Self,
        Receiver<TmuxObservationRequest>,
        SyncSender<TmuxBlankResult>,
    ) {
        let (request, request_rx) = sync_channel(1);
        let (result_tx, result) = sync_channel(1);
        let probe = Self {
            wake: Arc::default(),
            cleanup_route: None,
            redraw_route: None,
            wake_observer: Box::new(wake_observer),
            request,
            result,
        };
        (probe, request_rx, result_tx)
    }

    pub(super) fn try_request(&self, request: TmuxObservationRequest) -> bool {
        if self.request.try_send(request).is_err() {
            return false;
        }
        (self.wake_observer)();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn capture_budget_applies_to_the_whole_rectangle() {
        let width = u16::try_from(TmuxCapturedCell::MAX_CELLS).unwrap();
        let area = CellRegion {
            row: 0,
            column: 0,
            width,
            height: 1,
        };
        assert_eq!(TmuxCapturedCell::count_for(area), Some(usize::from(width)));
        for invalid in [
            CellRegion { width: 0, ..area },
            CellRegion { height: 0, ..area },
            CellRegion { height: 2, ..area },
            CellRegion {
                width: width + 1,
                ..area
            },
            CellRegion {
                row: u16::MAX,
                ..area
            },
            CellRegion {
                column: u16::MAX,
                ..area
            },
        ] {
            assert!(TmuxCapturedCell::count_for(invalid).is_none());
        }
    }

    #[test]
    fn observer_wakes_only_for_enqueued_requests() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let (probe, rx, _) = TmuxBlankProbe::pair_with_wake(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let blank = TmuxBlankRequest {
            version: 1,
            rows: 30,
            columns: 80,
            cursor_row: 5,
            cursor_column: 0,
            region: None,
            witness_row: 0,
            witness_column: 1,
            witness: 'A',
            overlay: None,
        };
        assert!(probe.try_request(TmuxObservationRequest::Route));
        assert!(!probe.try_request(TmuxObservationRequest::Blank(blank)));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert!(matches!(rx.try_recv(), Ok(TmuxObservationRequest::Route)));
        assert!(probe.try_request(TmuxObservationRequest::Blank(blank)));
        assert!(
            matches!(rx.try_recv(), Ok(TmuxObservationRequest::Blank(request)) if request == blank)
        );
        drop(rx);
        assert!(!probe.try_request(TmuxObservationRequest::Route));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn historical_styles_require_current_bytes_and_target() {
        let area = CellRegion {
            row: 0,
            column: 3,
            width: 8,
            height: 2,
        };
        let request = TmuxBlankRequest {
            version: 73,
            rows: 55,
            columns: 89,
            cursor_row: 51,
            cursor_column: 2,
            region: Some(CellRegion {
                row: 4,
                column: 1,
                width: 87,
                height: 43,
            }),
            witness_row: 0,
            witness_column: 12,
            witness: 'C',
            overlay: Some(area),
        };
        assert_eq!(request.current_header(73, Some(area)), Some(area));
        assert_eq!(request.current_header(74, Some(area)), None);
        assert_eq!(
            request.current_header(73, Some(CellRegion { column: 4, ..area })),
            None
        );
        assert_eq!(request.current_header(73, None), None);
    }
}
