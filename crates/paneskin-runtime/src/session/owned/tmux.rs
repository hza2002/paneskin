//! Reply-free presentation in a tmux pane using the session's bounded assets,
//! timeline and serialized output writer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::tmux_output::TmuxOutput;
use super::*;
use crate::TMUX_HIDDEN_SNAPSHOT;
use crate::graphics::{FilePng, Slot, id_lease::ImageIdLease};
use crate::session::PaneClients;

mod overlay;
mod probe;
use overlay::PaneOverlay;
pub use probe::{
    TmuxBlankProbe, TmuxBlankRequest, TmuxBlankResult, TmuxCapturedCell, TmuxLayout,
    TmuxObservationRequest,
};

// Audit interval for missed client notifications, also the minimum wait
// before retrying a rejected observation of the same application output.
const CLIENT_POLL: Duration = Duration::from_millis(100);
// Each capture starts a tmux command. Permit a short startup burst, then
// cap the worker at one capture per second even under continuous redraw.
const INITIAL_CAPTURE_BURST: u8 = 6;
const CAPTURE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum Operation {
    Seed {
        area: CellRegion,
        snapshot: u64,
    },
    Initial {
        area: CellRegion,
        band: CellRegion,
    },
    Relayout {
        area: CellRegion,
        band: CellRegion,
        snapshot: u64,
        replace_copy: bool,
        replace_frame: bool,
    },
    CancelledRelayout,
    PrepareFrame(FrameRef),
    SelectFrame(Slot),
    Replay(u64),
    Copy,
    OverlayPresent(OverlayId, u64),
    OverlayReplay(OverlayId, u64),
    OverlayRemove(OverlayId),
    Remove,
    RetryDeletes(DeleteRoute),
}

impl Operation {
    fn is_removal(self) -> bool {
        matches!(
            self,
            Self::Remove | Self::OverlayRemove(_) | Self::RetryDeletes(_)
        )
    }
}

struct ReentryCheck {
    entry: u64,
    result: Arc<AtomicU64>,
    submitted: bool,
    held_for: Option<u64>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DeleteRoute {
    Covered,
    AfterSplit,
}

// At most two leases carry images. A missed removal must
// never retain pixels or keep the child waiting for a viewer to return.
#[derive(Default)]
struct DeferredDeletes {
    // An ordinary visibility check can race a layout redraw. Retain this
    // stricter requirement until every affected ID is retired or replaced.
    redraw: bool,
    retried_split: bool,
    hero: bool,
    badge: bool,
}

impl DeferredDeletes {
    fn pending(&self) -> bool {
        self.hero || self.badge
    }
}

#[derive(Debug, PartialEq, Eq)]
enum GridChange {
    Unobserved,
    RecheckRepaint,
}

#[derive(Clone, Copy)]
struct PendingCapture {
    request: TmuxBlankRequest,
    route: u64,
    epoch: u64,
    grid: Option<output::GridStamp>,
}

pub(super) struct Surface {
    overlays: [Option<PaneOverlay>; 2],
    lease: ImageIdLease,
    encoder: TmuxOutput,
    clients: Arc<AtomicU64>,
    snapshot: u64,
    reentry: Option<ReentryCheck>,
    deferred: DeferredDeletes,
    hidden: bool,
    uploaded_to: u64,
    client_wake: Option<Instant>,
    blank_probe: Option<TmuxBlankProbe>,
    focus_prefix: u8,
    blank_pending: Option<PendingCapture>,
    grid: Option<output::GridStamp>,
    // None while the number of pre-startup size changes is unknown.
    grid_resizes: Option<u32>,
    blank_last_version: Option<u64>,
    blank_retry_version: Option<u64>,
    blank_attempts: u8,
    blank_retry_after: Option<Instant>,
    staged: Option<Operation>,
    sequence: u64,
    pub(super) presented: Option<CellRegion>,
    pub(super) last_presented_band: Option<CellRegion>,
    seeded: Option<CellRegion>,
    selected: Slot,
    second_exists: bool,
    current_frame: Option<BudgetedFrame>,
    prepared_frame_time: Duration,
    pub(super) withdraw: bool,
    withdraw_overlays: bool,
    pub(super) geometry_lost: bool,
    geometry_retry: Option<Instant>,
    unknown_cells_since: Option<u64>,
    pub(super) reselect_after_withdrawal: bool,
    relayout: bool,
}

impl Surface {
    pub(super) fn hint_input(&mut self, input: &[u8]) {
        if self.hidden {
            // An application without focus reporting may receive input as
            // soon as the user returns, before the next scheduled poll.
            self.focus_prefix = 0;
            self.request_route();
        } else if has_focus_report(&mut self.focus_prefix, input) {
            self.request_route();
        }
    }

    fn layout(&self) -> Option<&TmuxLayout> {
        self.blank_probe.as_ref()?.layout.as_deref()
    }

    pub(super) fn grid_reserve(&self, raw: usize) -> usize {
        self.grid.map_or(raw, |_| output::GridStamp::reserve(raw))
    }

    pub(super) fn note_resize(&mut self) {
        if self.grid.is_some() {
            self.grid_resizes = self.grid_resizes.and_then(|count| count.checked_add(1));
        }
    }

    fn grid_pending(&self) -> bool {
        self.grid.is_some()
            && self
                .layout()
                .is_some_and(|layout| layout.pending() || layout.grid_stamp() != self.grid)
    }

    /// A signal already invalidated cells before the child's resize repaint.
    /// Keep that repaint only when every server transition is accounted for.
    /// In particular, returning to the same size can hide a resize pair.
    fn reconcile_grid(&mut self) -> Option<GridChange> {
        let old = self.grid?;
        let layout = self.layout().filter(|layout| !layout.pending())?;
        // Read the route before the stamp. The worker publishes them in
        // the opposite order when a previously failed audit recovers.
        let confirmed = self.grid_resizes != Some(0) && self.clients.load(Ordering::Acquire) != 0;
        let new = layout.grid_stamp()?;
        if new == old {
            // An unavailable route may just mean the audit timed out.
            // Only a successful read can confirm that the server had
            // already published this resize before SIGWINCH arrived.
            if confirmed {
                self.grid_resizes = Some(0);
            }
            return None;
        }
        let resizes = self.grid_resizes.replace(0);
        self.grid = Some(new);
        self.blank_last_version = None;
        self.blank_retry_version = None;
        if resizes.is_some_and(|count| old.epoch.get().checked_add(count) == Some(new.epoch.get()))
        {
            return None;
        }
        Some(if resizes == Some(0) {
            GridChange::Unobserved
        } else {
            GridChange::RecheckRepaint
        })
    }

    fn expect_capture(&mut self, request: TmuxBlankRequest, epoch: u64) {
        self.blank_pending = Some(PendingCapture {
            request,
            route: self.snapshot,
            epoch,
            grid: self.grid,
        });
    }

    fn hint_resize(&self) {
        if let Some(probe) = &self.blank_probe
            && (self.hidden || probe.layout.is_some())
        {
            probe.hint_resize();
        }
    }

    fn layout_holds_graphics(&self) -> bool {
        self.layout()
            .is_some_and(|layout| layout.pending() || layout.shared_unverified(self.snapshot))
    }

    fn request_route(&self) {
        if let Some(probe) = &self.blank_probe {
            probe.try_request(TmuxObservationRequest::Route);
        }
    }

    fn reentry_route(&mut self, entry: u64) -> u64 {
        let Some(probe) = &self.blank_probe else {
            return 0;
        };
        // A late completion must never authorize a different entry, even
        // with the same client snapshot. Retry a full queue with the same
        // slot until the worker accepts this entry.
        if self
            .reentry
            .as_ref()
            .is_some_and(|check| check.entry != entry)
        {
            self.reentry = None;
        }
        let check = self.reentry.get_or_insert_with(|| ReentryCheck {
            entry,
            result: Arc::new(AtomicU64::new(crate::TMUX_PENDING_SNAPSHOT)),
            submitted: false,
            held_for: None,
        });
        if !check.submitted {
            check.submitted =
                probe.try_request(TmuxObservationRequest::Reentry(Arc::clone(&check.result)));
        }
        let verified = check.result.load(Ordering::Acquire);
        check.held_for = (verified != self.snapshot).then_some(self.snapshot);
        verified
    }

    pub(super) fn reentry_unverified(&self) -> bool {
        // Exit can win the race with the observer's wake. Only report a
        // hold that actually happened and still lacks its matching result.
        self.reentry.as_ref().is_some_and(|check| {
            check
                .held_for
                .is_some_and(|snapshot| check.result.load(Ordering::Acquire) != snapshot)
        })
    }

    pub(super) fn route_lost(&self) -> bool {
        // Only report a withdrawal the session observed and that the
        // observer still confirms. A hidden pane retains its last route.
        self.snapshot == 0 && self.clients.load(Ordering::Acquire) == 0
    }

    fn observed_route(&self) -> u64 {
        if self.hidden {
            TMUX_HIDDEN_SNAPSHOT
        } else {
            self.snapshot
        }
    }

    fn delete_route(&self) -> Option<DeleteRoute> {
        let route = self.observed_route();
        if matches!(route, 0 | crate::TMUX_PENDING_SNAPSHOT) {
            return None;
        }
        // A resize and a passthrough downgrade can arrive in either order.
        // Wait for a fresh layout before retiring any ID.
        let deletion = match self.layout() {
            Some(layout) if layout.pending() => return None,
            Some(layout) if layout.forwards_during_redraw(route) => DeleteRoute::Covered,
            Some(layout) if layout.saw_limited_split() => {
                // Viewer progress permits a single retry, never retirement.
                (!self.hidden && !self.deferred.retried_split).then_some(DeleteRoute::AfterSplit)?
            }
            Some(_) if self.geometry_lost || self.deferred.redraw => return None,
            _ => DeleteRoute::Covered,
        };
        // The observer revokes stale coverage before publishing a limited
        // layout. Check coverage after reading that layout.
        let covered = self
            .blank_probe
            .as_ref()
            .and_then(|probe| probe.cleanup_route.as_ref())
            .map_or(!self.hidden, |coverage| {
                coverage.load(Ordering::Acquire) == route
            });
        (covered && self.clients.load(Ordering::Acquire) == route).then_some(deletion)
    }

    fn retry_allowed(&self, route: DeleteRoute) -> bool {
        // Application output may have claimed the IDs while the queued
        // retry was waiting for its first writable byte.
        self.deferred.pending() && self.delete_route() == Some(route)
    }

    pub(super) fn abandon_deletes(&mut self) -> bool {
        std::mem::take(&mut self.deferred).pending()
    }

    // A retry cannot restore the old grid or change the current cursor.
    fn deferred_deletions(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if self.deferred.hero {
            bytes = self.encoder.delete().expect("bounded hero deletion");
        }
        if self.deferred.badge {
            let badge = self.overlays[OverlayId::Badge.index()].as_ref().unwrap();
            bytes.extend(
                badge
                    .removal(OverlayId::Badge, None)
                    .expect("bounded badge deletion"),
            );
        }
        bytes
    }

    fn local_file_route(snapshot: u64) -> bool {
        !matches!(
            snapshot,
            TMUX_HIDDEN_SNAPSHOT | crate::TMUX_PENDING_SNAPSHOT
        ) && snapshot & crate::TMUX_LOCAL_FILE_CLIENT != 0
    }

    pub(super) fn can_send_file(&self) -> bool {
        Self::local_file_route(self.snapshot)
    }

    fn frame_file<'a>(&self, frame: &'a BudgetedFrame) -> Option<FilePng<'a>> {
        if !self.can_send_file() {
            return None;
        }
        let (path, offset, length) = frame.file_slice()?;
        FilePng::new(path, offset, u64::from(length)).ok()
    }

    fn upload(
        &self,
        area: CellRegion,
        frame: &BudgetedFrame,
    ) -> Result<Transaction, crate::graphics::Error> {
        if let Some(file) = self.frame_file(frame) {
            self.encoder.upload_file(area, file)
        } else {
            let png = HeaderCheckedPng::new(frame.bytes())?;
            self.encoder.upload(area, png)
        }
    }

    pub(super) fn fail_hero(&mut self) {
        self.withdraw = self.presented.is_some() || self.seeded.is_some();
    }

    pub(super) fn has_visible_layer(&self) -> bool {
        self.presented.is_some()
            || self
                .overlays
                .iter()
                .flatten()
                .any(|overlay| overlay.drawn.is_some())
    }

    pub(super) fn has_cleanup(&self) -> bool {
        self.has_visible_layer()
            || self.seeded.is_some()
            || self.staged.is_some()
            || self.overlays[OverlayId::Badge.index()]
                .as_ref()
                .is_some_and(|badge| badge.uploaded_to != 0)
    }

    pub(super) fn hold_application(&self) -> bool {
        (self.withdraw && self.has_cleanup()) || self.overlays_hold_application()
    }

    fn overlays_hold_application(&self) -> bool {
        self.overlays
            .iter()
            .flatten()
            .any(|overlay| overlay.waiting_app != 0)
    }

    fn cancel_staged(&mut self) {
        self.staged = None;
        for overlay in self.overlays.iter_mut().flatten() {
            overlay.cancel_staged();
        }
    }

    fn cancel_unstarted_placement(&mut self, writer: &mut TerminalWriter) {
        // The transfer may be partway through a DCS, or exactly at the
        // first grid byte. Keep the image ID for deletion in both cases.
        match self.staged {
            Some(Operation::OverlayPresent(id @ OverlayId::Badge, snapshot))
                if writer.graphics.discard_unstarted_grid() =>
            {
                self.overlays[id.index()].as_mut().unwrap().cancel_staged();
                self.staged = Some(Operation::OverlayReplay(id, snapshot));
            }
            Some(Operation::Relayout { .. }) if writer.graphics.discard_unstarted_grid() => {
                self.staged = Some(Operation::CancelledRelayout);
            }
            _ => {}
        }
    }

    pub(super) fn cleanup_unproven(&self) -> bool {
        self.unknown_cells_since.is_some() || self.deferred.pending()
    }

    pub(super) fn recheck_cleanup(&mut self, replacement: u64) {
        if self
            .unknown_cells_since
            .is_some_and(|start| replacement != start)
        {
            self.unknown_cells_since = None;
        }
    }

    pub(super) fn frame_staged(&self) -> bool {
        matches!(
            self.staged,
            Some(Operation::PrepareFrame(_) | Operation::SelectFrame(_))
        )
    }

    pub(super) fn admission(&self) -> GraphicsAdmission {
        if self.layout().is_some_and(TmuxLayout::widths_changed) {
            return GraphicsAdmission::Closed;
        }
        match self.staged {
            Some(Operation::RetryDeletes(route)) if !self.retry_allowed(route) => {
                GraphicsAdmission::Closed
            }
            Some(operation) if operation.is_removal() => GraphicsAdmission::RemovalOnly,
            Some(_) if self.grid_pending() => GraphicsAdmission::Closed,
            Some(Operation::OverlayPresent(OverlayId::Title, _)) if !self.withdraw => {
                GraphicsAdmission::Open
            }
            Some(_) if !self.withdraw && !self.layout_holds_graphics() => GraphicsAdmission::Open,
            _ => GraphicsAdmission::Closed,
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.client_wake
    }
}

fn startup_overlay(
    badge: Option<CellRegion>,
    title: Option<CellRegion>,
    decoration: Option<CellRegion>,
    columns: u16,
) -> Option<CellRegion> {
    let badge = badge.and_then(|area| {
        let column = area.column.saturating_sub(1);
        let right = area
            .column
            .checked_add(area.width)?
            .saturating_add(1)
            .min(columns);
        Some(CellRegion {
            column,
            width: right.checked_sub(column)?,
            ..area
        })
    });
    let area = match (badge, title) {
        (Some(a), Some(b)) => {
            let row = a.row.min(b.row);
            let column = a.column.min(b.column);
            let bottom = a
                .row
                .checked_add(a.height)?
                .max(b.row.checked_add(b.height)?);
            let right = a
                .column
                .checked_add(a.width)?
                .max(b.column.checked_add(b.width)?);
            CellRegion {
                row,
                column,
                height: bottom.checked_sub(row)?,
                width: right.checked_sub(column)?,
            }
        }
        (Some(area), None) | (None, Some(area)) => area,
        _ => return None,
    };
    let bottom = area.row.checked_add(area.height)?;
    TmuxCapturedCell::count_for(area)?;
    decoration
        .is_none_or(|region| bottom <= region.row)
        .then_some(area)
}

fn dimensions(snapshot: u64) -> (u16, u16) {
    (snapshot as u16, (snapshot >> u16::BITS) as u16)
}

#[cfg(test)]
fn test_clients(width: u16, height: u16) -> PaneClients {
    let baseline = u64::from(width) | (u64::from(height) << u16::BITS) | (1 << u32::BITS);
    PaneClients {
        current: Arc::new(AtomicU64::new(baseline)),
        baseline,
    }
}

impl Owned {
    pub(in crate::session) fn new_tmux(
        theme: impl Into<OwnedThemeChoice>,
        size: Winsize,
        clients: PaneClients,
        lease: ImageIdLease,
        badge_lease: Option<ImageIdLease>,
        blank_probe: Option<TmuxBlankProbe>,
        poller: super::super::Arc<super::super::Poller>,
    ) -> Self {
        let theme = theme.into();
        let overlays = [
            badge_lease.map(PaneOverlay::new),
            theme
                .any(|candidate| candidate.title.is_some())
                .then(PaneOverlay::default),
        ];
        let PaneClients {
            current: clients,
            baseline: snapshot,
        } = clients;
        debug_assert!(!matches!(
            snapshot,
            0 | TMUX_HIDDEN_SNAPSHOT | crate::TMUX_PENDING_SNAPSHOT
        ));
        let cell = dimensions(snapshot);
        let encoder = TmuxOutput::new(lease.id(), output::MAX_TRANSACTION_BYTES);
        let mut owned = Self::with_worker(theme, size, Some(cell), 1, poller, true);
        owned.trust = OwnedTrust::new_tmux(size.ws_row, size.ws_col);
        if overlays.iter().any(Option::is_some) {
            owned.trust.enable_tmux_badge_backup();
        }
        let layout = blank_probe
            .as_ref()
            .and_then(|probe| probe.layout.as_deref());
        // A split can precede the first child byte. A failed audit clears
        // pending but leaves the old stamp. Read both verdicts before it.
        let grid_resizes = (!layout.is_some_and(TmuxLayout::pending)
            && clients.load(Ordering::Acquire) != 0)
            .then_some(0);
        owned.tmux = Some(Surface {
            overlays,
            lease,
            encoder,
            clients,
            snapshot,
            reentry: None,
            deferred: DeferredDeletes::default(),
            hidden: false,
            uploaded_to: 0,
            client_wake: Some(Instant::now() + CLIENT_POLL),
            grid: layout.and_then(TmuxLayout::grid_stamp),
            grid_resizes,
            blank_probe,
            focus_prefix: 0,
            blank_pending: None,
            blank_last_version: None,
            blank_retry_version: None,
            blank_attempts: 0,
            blank_retry_after: None,
            staged: None,
            sequence: 0,
            presented: None,
            last_presented_band: None,
            seeded: None,
            selected: Slot::First,
            second_exists: false,
            current_frame: None,
            prepared_frame_time: Duration::ZERO,
            withdraw: false,
            withdraw_overlays: false,
            geometry_lost: false,
            geometry_retry: None,
            unknown_cells_since: None,
            reselect_after_withdrawal: false,
            relayout: false,
        });
        owned
    }

    // Only the chosen candidate's layers can generate a warning.
    pub(super) fn check_tmux_badge_lease(&mut self) {
        let index = OverlayId::Badge.index();
        if self
            .tmux
            .as_ref()
            .is_some_and(|surface| surface.overlays[index].is_none())
            && self.overlays[index].take().is_some()
        {
            self.fail_overlay(OverlayId::Badge, OverlayFailure::ImageLease);
        }
    }

    fn tmux_cancel_draw(&mut self, writer: &mut TerminalWriter) {
        let surface = self.tmux.as_mut().unwrap();
        if !surface.staged.is_some_and(Operation::is_removal)
            && matches!(
                writer.graphics.revoke(TMUX_GENERATION),
                output::Revocation::Cancelled { .. }
            )
        {
            surface.cancel_staged();
            self.copy_staged = None;
            self.sampled_copy = None;
        }
    }

    fn tmux_upload_authorized(&self, committed: &TerminalObservation, frame: FrameRef) -> bool {
        let surface = self.tmux.as_ref().unwrap();
        let Ok(Authority {
            placement: Some(placement),
            anchor: Some(anchor),
            ..
        }) = self.authority(committed)
        else {
            return false;
        };
        !self.disabled
            && !surface.relayout
            && surface.uploaded_to == surface.snapshot
            && surface.presented == Some(placement.footprint)
            && self
                .trust
                .tmux_cursor()
                .is_some_and(|(cursor, _)| cursor == anchor)
            && self
                .animation
                .as_ref()
                .is_some_and(|a| a.requested == Some(frame) && !a.playback.is_paused())
    }

    pub(super) fn tmux_app_bytes(
        &mut self,
        bytes: &[u8],
        received: &TerminalObservation,
        writer: &mut TerminalWriter,
    ) {
        // A quiet upload to the non-current slot contains no cursor or
        // grid edits. Keep its one encoder allocation across a safe batch.
        // An unsafe batch revokes it below, before any application output.
        let surface = self.tmux.as_ref().unwrap();
        if writer.graphics.is_started()
            || surface.presented.is_none()
            || !matches!(surface.staged, Some(Operation::PrepareFrame(_)))
        {
            self.tmux_cancel_draw(writer);
        }
        let surface = self.tmux.as_ref().unwrap();
        let staged = match surface.staged {
            Some(
                Operation::Seed { area, .. }
                | Operation::Initial { area, .. }
                | Operation::Relayout { area, .. },
            ) if writer.graphics.is_started() => Some(area),
            _ => None,
        };
        let has_overlay = surface
            .overlays
            .iter()
            .flatten()
            .any(|overlay| overlay.drawn.is_some() || overlay.staged.is_some());
        // Even before the grid is written, the upload owns an ID that
        // application output could redefine. Only a live target can keep it.
        let art = surface.presented.or(staged).or(surface.seeded);
        if art.is_none() && !has_overlay {
            return;
        }
        let targets = received.view().and_then(|view| (self.locate)(&view).ok());
        let overlay_areas = targets
            .map(|targets| self.overlay_targets(targets, |_| true))
            .unwrap_or_default();
        let surface = self.tmux.as_mut().unwrap();
        for (overlay, target) in surface.overlays.iter_mut().zip(overlay_areas) {
            if let Some(overlay) = overlay
                && !overlay.preserved_by(target, bytes, &self.trust)
            {
                overlay.waiting_app = bytes.len();
            }
        }

        let hold = surface.hold_application();
        if art.is_some_and(|hero| !self.preserves_artwork(targets, hero, staged, bytes)) {
            self.tmux_withdraw_art(writer);
            return;
        }
        if hold {
            self.tmux_cancel_draw(writer);
            return;
        }
        self.batch.admit(bytes.len());
        self.summary.preserved_output_batches += 1;
    }

    /// Bound the wait for an unsent pane cleanup while the child is
    /// stopped. An open envelope must drain before the shell can take over.
    pub(in crate::session) fn tmux_suspend_deadline(
        &mut self,
        since: Instant,
        writer: &mut TerminalWriter,
    ) -> Option<Instant> {
        if writer.graphics.is_started() || !self.has_cleanup() {
            return None;
        }
        let surface = self.tmux.as_mut()?;
        let deadline = since + REPLY_TIME;
        if Instant::now() < deadline {
            return Some(deadline);
        }
        // No more draws after suspension. Keep the leases until session
        // exit, but never replay a stale delete after the shell resumes.
        writer.graphics.revoke(TMUX_GENERATION);
        surface.cancel_staged();
        surface.presented = None;
        surface.seeded = None;
        surface.current_frame = None;
        for id in OverlayId::ALL {
            if let Some(overlay) = &mut surface.overlays[id.index()] {
                overlay.finish_removal(id, true);
            }
        }
        self.copy_staged = None;
        self.copy_drawn = None;
        self.sampled_copy = None;
        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        None
    }

    pub(super) fn tmux_revoke(&mut self, writer: &mut TerminalWriter, reason: RevokeReason) {
        self.tmux.as_mut().unwrap().withdraw_overlays = true;
        self.tmux_revoke_layers(writer, reason);
    }

    pub(super) fn tmux_withdraw_art(&mut self, writer: &mut TerminalWriter) {
        self.tmux_revoke_layers(writer, RevokeReason::ApplicationOutput);
    }

    /// Use the existing client poll to confirm geometry, without staging a
    /// new transaction just to get another writable notification.
    pub(in crate::session) fn retry_geometry(&mut self, terminal: &super::super::File) {
        if !self.disabled
            && let Some(surface) = &mut self.tmux
            && surface
                .geometry_retry
                .is_some_and(|at| Instant::now() >= at)
        {
            surface.geometry_retry = (!Self::geometry_matches(terminal, self.initial_size))
                .then(|| Instant::now() + CLIENT_POLL);
        }
    }

    fn tmux_revoke_layers(&mut self, writer: &mut TerminalWriter, reason: RevokeReason) {
        let surface = self.tmux.as_mut().unwrap();
        match reason {
            RevokeReason::GeometryChanged => {
                surface.geometry_retry = Some(Instant::now() + CLIENT_POLL)
            }
            RevokeReason::ResizeSignal => surface.geometry_retry = None,
            _ => {}
        }
        if !self.disabled
            && matches!(
                reason,
                RevokeReason::ResizeSignal | RevokeReason::GeometryChanged
            )
        {
            surface.hint_resize();
        }
        let lost_geometry = !surface.geometry_lost
            && matches!(
                reason,
                RevokeReason::ResizeSignal
                    | RevokeReason::GeometryChanged
                    | RevokeReason::CellWidthsChanged
                    | RevokeReason::GridChanged
                    | RevokeReason::Suspend
                    | RevokeReason::Resume
            );
        if lost_geometry {
            surface.geometry_lost = true;
            surface.deferred.redraw |= surface.deferred.pending();
            for overlay in surface.overlays.iter_mut().flatten() {
                overlay.reset_contention();
            }
        }
        if lost_geometry || !surface.staged.is_some_and(Operation::is_removal) {
            match writer.graphics.revoke(TMUX_GENERATION) {
                output::Revocation::Cancelled { .. } => {
                    surface.cancel_staged();
                    self.copy_staged = None;
                    self.sampled_copy = None;
                }
                output::Revocation::Finishing if lost_geometry => {
                    surface.cancel_unstarted_placement(writer);
                    writer.graphics.discard_revoked_grid();
                    if matches!(
                        surface.staged,
                        Some(Operation::Remove | Operation::OverlayRemove(_))
                    ) {
                        surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                    }
                }
                _ => {}
            }
        }
        if !matches!(
            reason,
            RevokeReason::ApplicationOutput
                | RevokeReason::ResizeSignal
                | RevokeReason::GeometryChanged
                | RevokeReason::CellWidthsChanged
                | RevokeReason::GridChanged
        ) {
            self.disabled = true;
        }
        if surface.has_cleanup() {
            self.summary.revoke_reason.get_or_insert(reason.label());
            surface.withdraw = true;
            self.pause_animation(PauseReason::TargetAbsent);
        } else {
            // Stale coordinates belong only to pre-resize placements. A resize
            // in an external TUI can occur with nothing left to withdraw.
            surface.geometry_lost = false;
        }
    }

    fn tmux_submit(
        &mut self,
        writer: &mut TerminalWriter,
        operation: Operation,
        mut transaction: Transaction,
    ) {
        let surface = self.tmux.as_mut().unwrap();
        // Never scan or expand standalone PNG transfers or animation frames.
        if let Some(grid) = surface.grid
            && matches!(
                operation,
                Operation::Initial { .. }
                    | Operation::Copy
                    | Operation::OverlayPresent(..)
                    | Operation::Relayout { .. }
            )
            && grid
                .protect(
                    transaction.bytes_mut(),
                    self.initial_size,
                    self.trust.tmux_cursor().map(|(point, _)| point),
                    output::GridEdit::Draw,
                )
                .is_err()
        {
            match operation {
                Operation::OverlayPresent(id, _) => {
                    surface.overlays[id.index()]
                        .as_mut()
                        .unwrap()
                        .cancel_staged();
                    self.fail_overlay(id, OverlayFailure::Preparation);
                }
                Operation::Relayout { .. } => {
                    // Retry with separate transfer and placement budgets.
                    surface.reselect_after_withdrawal = true;
                    self.copy_staged = None;
                    self.sampled_copy = None;
                    self.tmux_withdraw_art(writer);
                }
                Operation::Copy => {
                    self.copy_staged = None;
                    self.copy_failed = true;
                }
                Operation::Initial { .. } => self.hero_frame_failed(),
                _ => unreachable!(),
            }
            return;
        }
        let Some(sequence) = surface.sequence.checked_add(1) else {
            self.unavailable();
            return;
        };
        let image = match operation {
            Operation::OverlayPresent(OverlayId::Badge, _)
            | Operation::OverlayReplay(OverlayId::Badge, _)
            | Operation::OverlayRemove(OverlayId::Badge) => surface.overlays
                [OverlayId::Badge.index()]
            .as_ref()
            .and_then(|badge| badge.lease.as_ref())
            .expect("image operation has a badge lease")
            .id(),
            _ => surface.lease.id(),
        };
        let request = EncodedRequest::quiet(transaction, image, operation.is_removal());
        if writer
            .graphics
            .submit(
                request,
                RequestToken {
                    generation: TMUX_GENERATION,
                    sequence,
                },
            )
            .is_ok()
        {
            surface.staged = Some(operation);
            surface.sequence = sequence;
        } else {
            self.unavailable();
        }
    }

    pub(super) fn tmux_written(&mut self, completed: output::Operation) {
        let surface = self.tmux.as_mut().unwrap();
        debug_assert_eq!(
            completed.token,
            RequestToken {
                generation: TMUX_GENERATION,
                sequence: surface.sequence
            }
        );
        let operation = surface.staged.take().expect("complete pane transaction");
        if completed.stale && surface.geometry_lost {
            // Keep ownership for ID-only cleanup, without publishing a grid
            // placement or advancing the playback clock for discarded cells.
            match operation {
                Operation::Initial { .. } | Operation::Relayout { .. } | Operation::Copy => {
                    // A private draw ends at its commit byte. Revoking a
                    // still-open draw leaves only earlier placements to clean.
                    if surface.grid.is_none() {
                        surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                    }
                    self.copy_staged = None;
                    self.sampled_copy = None;
                    return;
                }
                Operation::OverlayPresent(id, snapshot) => {
                    let overlay = surface.overlays[id.index()].as_mut().unwrap();
                    if surface.grid.is_some() {
                        overlay.cancel_staged();
                        if id == OverlayId::Badge {
                            overlay.uploaded_to = snapshot;
                        } else {
                            overlay.waiting_app = 0;
                        }
                    } else {
                        overlay.finish_draw(snapshot);
                    }
                    return;
                }
                _ => {}
            }
        }
        let mut presented = false;
        match operation {
            Operation::CancelledRelayout => {
                // The previous placement still needs withdrawal. No new
                // cells were written and playback must not advance.
                self.copy_staged = None;
                surface.withdraw = true;
                surface.reselect_after_withdrawal = true;
                self.pause_animation(PauseReason::TargetAbsent);
                return;
            }
            Operation::Seed { area, snapshot } => {
                surface.deferred.hero = false;
                surface.seeded = Some(area);
                surface.selected = Slot::First;
                surface.second_exists = false;
                surface.uploaded_to = snapshot;
                if let Some(animation) = &mut self.animation {
                    animation.ready = None;
                }
            }
            Operation::Initial { area, band } => {
                debug_assert_eq!(surface.seeded, Some(area));
                surface.seeded = None;
                surface.presented = Some(area);
                surface.last_presented_band = Some(band);
                self.cached_authority.set(None);
                self.ever_placed = true;
                self.summary.tmux_placements_submitted += 1;
                self.summary.last_hero_cells = Some((area.width, area.height));
                self.summary.last_hero_pixels = self.art_dimensions;
                presented = true;
            }
            Operation::Relayout {
                area,
                band,
                snapshot,
                replace_copy,
                replace_frame,
            } => {
                if replace_copy {
                    self.copy_drawn = self.copy_staged.take();
                }
                surface.presented = Some(area);
                surface.last_presented_band = Some(band);
                self.cached_authority.set(None);
                if replace_frame {
                    surface.selected = Slot::First;
                    surface.second_exists = false;
                    surface.uploaded_to = snapshot;
                    self.summary.last_hero_pixels = self.art_dimensions;
                    if let Some(animation) = &mut self.animation {
                        animation.ready = None;
                    }
                }
                self.summary.tmux_placements_submitted += 1;
                self.summary.last_hero_cells = Some((area.width, area.height));
                presented = replace_frame;
            }
            Operation::PrepareFrame(frame) => {
                surface.second_exists = true;
                if let Some(animation) = &mut self.animation {
                    animation.ready = Some(frame);
                }
            }
            Operation::SelectFrame(slot) => {
                surface.selected = slot;
                if let Some(animation) = &mut self.animation {
                    animation.ready = None;
                }
                self.summary.tmux_frames_submitted += 1;
                presented = true;
            }
            Operation::Replay(snapshot) => {
                surface.selected = Slot::First;
                surface.second_exists = false;
                surface.uploaded_to = snapshot;
                self.summary.tmux_replays_submitted += 1;
                if let Some(animation) = &mut self.animation {
                    animation.ready = None;
                }
            }
            Operation::Copy => {
                self.copy_drawn = self.copy_staged.take();
                self.summary.tmux_copy_updates_submitted += 1;
            }
            Operation::OverlayPresent(id, snapshot) => {
                self.ever_placed = true;
                if id == OverlayId::Badge {
                    surface.deferred.badge = false;
                }
                surface.overlays[id.index()]
                    .as_mut()
                    .unwrap()
                    .finish_draw(snapshot);
                match id {
                    OverlayId::Badge => self.summary.tmux_badge_placements_submitted += 1,
                    OverlayId::Title => self.summary.tmux_title_placements_submitted += 1,
                }
            }
            Operation::OverlayReplay(id, snapshot) => {
                surface.overlays[id.index()].as_mut().unwrap().uploaded_to = snapshot;
            }
            Operation::OverlayRemove(id) => {
                if id == OverlayId::Badge {
                    surface.deferred.redraw |= surface.geometry_lost;
                    surface.deferred.badge = surface.delete_route() != Some(DeleteRoute::Covered);
                }
                let passing = surface.overlays[id.index()]
                    .as_mut()
                    .unwrap()
                    .finish_removal(id, surface.geometry_lost);
                if !surface.withdraw && !surface.overlays_hold_application() {
                    self.batch.admit(passing);
                }
            }
            Operation::Remove => {
                surface.deferred.redraw |= surface.geometry_lost;
                surface.deferred.hero = surface.delete_route() != Some(DeleteRoute::Covered);
                self.copy_drawn = None;
                self.copy_staged = None;
                self.sampled_copy = None;
                self.summary.tmux_removals_submitted += 1;
                surface.presented = None;
                surface.seeded = None;
                surface.withdraw = false;
                surface.geometry_lost = false;
                surface.current_frame = None;
                surface.relayout = false;
                if let Some(animation) = &mut self.animation {
                    animation.ready = None;
                } else {
                    // A static clip has no sampler to reload the frame that
                    // was consumed on placement, even in the same band.
                    self.last_tier_region = None;
                }
            }
            Operation::RetryDeletes(DeleteRoute::AfterSplit) => {
                surface.deferred.retried_split = true;
            }
            Operation::RetryDeletes(DeleteRoute::Covered) => {
                if surface.delete_route() == Some(DeleteRoute::Covered) {
                    surface.deferred = DeferredDeletes::default();
                }
            }
        }
        if !surface.deferred.pending() {
            surface.deferred = DeferredDeletes::default();
        }
        if matches!(
            operation,
            Operation::Initial { .. } | Operation::Relayout { .. }
        ) {
            // A started grid may finish on another client. A file-backed
            // frame can exceed that client's inline replay budget.
            surface.relayout =
                Surface::local_file_route(surface.uploaded_to) != surface.can_send_file();
        }
        if presented {
            surface.current_frame = self.frame.take();
            let now = Instant::now();
            if let Some(animation) = &mut self.animation {
                animation.current = animation.requested.take();
                animation.selected_at = Some(now);
                if animation.playback.presented(now - self.began).is_err() {
                    self.unavailable();
                }
            }
            if matches!(
                operation,
                Operation::Initial { .. } | Operation::Relayout { .. }
            ) {
                self.transition("tmux_placement_submitted", None);
            }
        }
        if self.resolution_limited_by_transport
            && matches!(
                operation,
                Operation::Initial { .. } | Operation::Relayout { .. }
            )
        {
            self.record(SessionDiagnostic::HeroResolutionLimitedByTransport);
        }
        if matches!(operation, Operation::Remove) {
            self.transition("tmux_removal_submitted", None);
        }
        if let Operation::OverlayPresent(id, _) = operation {
            let label = match id {
                OverlayId::Badge => "tmux_badge_submitted",
                OverlayId::Title => "tmux_title_submitted",
            };
            self.transition(label, None);
        }
    }

    fn tmux_missing_header(
        &self,
        view: &PredictionView<'_>,
        targets: OwnedTargets,
    ) -> Option<CellRegion> {
        let surface = self.tmux.as_ref()?;
        let available = |id: OverlayId, region: Option<CellRegion>| {
            let overlay = surface.overlays[id.index()].as_ref()?;
            let area = region?;
            if overlay.drawn.is_some() {
                return None;
            }
            let missing = if id == OverlayId::Badge {
                self.trust
                    .tmux_badge_backup(view, area)
                    .is_none_or(|backup| !backup.has_proven_backgrounds())
            } else {
                self.trust.tmux_backup(view, area).is_none()
            };
            missing.then_some(area)
        };
        startup_overlay(
            available(OverlayId::Badge, targets.badge),
            available(OverlayId::Title, targets.title),
            targets.decoration,
            view.columns(),
        )
    }

    fn tmux_probe_pane(&mut self, committed: &TerminalObservation) {
        let surface = self.tmux.as_mut().unwrap();
        let Some(probe) = &surface.blank_probe else {
            return;
        };
        let result = probe.result.try_recv().ok().zip(surface.blank_pending);
        if let Some((
            result,
            PendingCapture {
                request,
                route,
                epoch,
                grid,
            },
        )) = result
        {
            surface.blank_pending = None;
            let rejection = if result.request != request
                || surface.snapshot != route
                || surface.grid != grid
            {
                Some("route_or_request_changed")
            } else if let Some(view) = committed.view() {
                let size_matches = view.status().observed_bytes == request.version
                    && view.status().epoch == epoch
                    && (request.rows, request.columns) == (view.rows(), view.columns());
                let targets = self.committed_targets(&view).ok();
                let header = request.current_header(
                    view.status().observed_bytes,
                    targets.and_then(|t| self.tmux_missing_header(&view, t)),
                );
                if self.trust.needs_tmux_recovery() && size_matches {
                    let region = request.region.filter(|_| {
                        result.default_blank
                            && targets.is_some_and(|t| t.decoration == request.region)
                    });
                    let witness = (request.witness_row, request.witness_column, request.witness);
                    if (region.is_some() || (header.is_some() && result.overlay.is_some()))
                        && self.trust.recover_tmux_region(&view, region, witness)
                    {
                        self.cached_authority.set(None);
                        self.transition("tmux_region_recovered", None);
                    }
                }
                if size_matches
                    && let Some(area) = header
                    && let Some(cells) = &result.overlay
                    && self.trust.adopt_tmux_overlay_capture(&view, area, cells)
                {
                    self.cached_authority.set(None);
                    self.transition("tmux_header_style_observed", None);
                }
                if self.trust.needs_tmux_recovery() && request.region.is_some() {
                    if size_matches
                        && result.default_blank
                        && targets.is_some_and(|t| t.decoration == request.region)
                    {
                        Some("fresh_paint_unconfirmed")
                    } else {
                        if size_matches && targets.is_some_and(|t| t.decoration == request.region) {
                            let surface = self.tmux.as_mut().unwrap();
                            if surface.blank_retry_version != Some(request.version) {
                                surface.blank_retry_version = Some(request.version);
                                surface.blank_last_version = None;
                                // A rejected recovery may retry the same version
                                // once, but keep the steady-state probe limit.
                                surface.blank_retry_after = surface
                                    .blank_retry_after
                                    .max(Some(Instant::now() + CLIENT_POLL));
                            }
                            Some("recovery_capture_rejected")
                        } else {
                            Some("recovery_candidate_changed")
                        }
                    }
                } else if request.region.is_none() || !self.trust.needs_tmux_blank_probe() {
                    None
                } else if !result.default_blank {
                    Some("pane_capture_rejected")
                } else if !size_matches
                    || !targets.is_some_and(|targets| targets.decoration == request.region)
                {
                    Some("candidate_changed")
                } else if !request
                    .region
                    .is_some_and(|region| self.trust.adopt_tmux_blank(&view, region))
                {
                    Some("blank_provenance_changed")
                } else {
                    self.cached_authority.set(None);
                    self.transition("tmux_initial_blank_observed", None);
                    None
                }
            } else {
                Some("prediction_unavailable")
            };
            if let Some(rejection) = rejection {
                self.transition("tmux_initial_blank_rejected", Some(rejection));
            }
        }
        let surface = self.tmux.as_ref().unwrap();
        if surface.blank_pending.is_some() {
            return;
        }
        let opening_erase_unproven = self.trust.needs_tmux_blank_probe();
        if !self.trust.needs_tmux_recovery()
            && !opening_erase_unproven
            && surface
                .overlays
                .iter()
                .flatten()
                .all(|overlay| overlay.drawn.is_some())
        {
            return;
        }
        // Header observation is opportunistic and bounded independently from
        // the ongoing graphics route observer.
        if surface
            .blank_retry_after
            .is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        let Some(view) = committed.view() else { return };
        let version = view.status().observed_bytes;
        if surface.blank_last_version == Some(version) {
            return;
        }
        let Ok(targets) = self.committed_targets(&view) else {
            return;
        };
        let Some(anchor) = self.trust.tmux_probe_cursor(&view) else {
            return;
        };
        let overlay = self.tmux_missing_header(&view, targets);
        let region = targets.decoration.filter(|&region| {
            self.trust.needs_tmux_recovery()
                || opening_erase_unproven
                    && self.trust.address(&view, region).is_some()
                    && self.trust.authorize(&view, region).is_none()
        });
        let witness_end = match (region, overlay) {
            (Some(region), _) => region.row,
            (None, Some(area)) => area.row + area.height,
            (None, None) => {
                self.tmux.as_mut().unwrap().blank_last_version = Some(version);
                return;
            }
        };
        let witness = self.trust.recovery_witness().or_else(|| {
            (0..witness_end).find_map(|row| {
                (0..view.columns()).find_map(|column| {
                    let cell = view.cell(row, column)?;
                    let mut chars = cell.text.chars();
                    let value = chars.next()?;
                    let covered = surface
                        .overlays
                        .iter()
                        .flatten()
                        .filter_map(|overlay| overlay.drawn.as_ref())
                        .any(|backup| {
                            let area = backup.area;
                            row >= area.row
                                && row < area.row + area.height
                                && column >= area.column
                                && column < area.column + area.width
                        });
                    (cell.width == 1
                        && value.is_ascii_alphabetic()
                        && chars.next().is_none()
                        && !covered)
                        .then_some((row, column, value))
                })
            })
        });
        let Some((witness_row, witness_column, witness)) = witness else {
            return;
        };
        let request = TmuxBlankRequest {
            version,
            rows: view.rows(),
            columns: view.columns(),
            cursor_row: anchor.row,
            cursor_column: anchor.column,
            region,
            witness_row,
            witness_column,
            witness,
            overlay,
        };
        let surface = self.tmux.as_mut().unwrap();
        if surface
            .blank_probe
            .as_ref()
            .unwrap()
            .try_request(TmuxObservationRequest::Blank(request))
        {
            surface.expect_capture(request, view.status().epoch);
            surface.blank_last_version = Some(version);
            surface.blank_attempts = surface.blank_attempts.saturating_add(1);
            if surface.blank_attempts >= INITIAL_CAPTURE_BURST {
                surface.blank_retry_after = Some(Instant::now() + CAPTURE_INTERVAL);
            }
        }
    }

    fn tmux_relayout(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        old: CellRegion,
        area: CellRegion,
        anchor: Anchor,
        rendition: super::super::owned_trust::Rendition,
    ) {
        if !matches!(self.load, Load::Done) {
            return;
        }
        let Ok(authority) = self.authority(committed) else {
            return;
        };
        // Recompute the raster when a new usable band changes the layout.
        // Asset preparation leaves the visible frame and animation clock intact.
        let surface = self.tmux.as_ref().unwrap();
        let replace_frame = surface.relayout
            || (old.width, old.height) != (area.width, area.height)
            || surface.uploaded_to != surface.snapshot;
        if replace_frame && (self.last_tier_region != Some(authority.region) || !surface.relayout) {
            self.last_tier_region = Some(authority.region);
            self.selected_tier = None;
            if let Some(spec) = self.select_tier(authority.region) {
                self.tmux.as_mut().unwrap().relayout = true;
                self.frame = None;
                self.request_frame(spec);
                self.load();
            } else {
                // No tier fits the combined transfer. Release the old grid
                // before retrying with separate upload and placement budgets.
                self.tmux.as_mut().unwrap().reselect_after_withdrawal = true;
                self.tmux_withdraw_art(writer);
            }
            return;
        }
        if replace_frame && self.frame.is_none() {
            return;
        }
        // A stable route already has the displayed raster. A placement update
        // resizes its existing virtual placement without deleting the image or
        // either animation slot. Only a raster/route change needs a transfer.
        let replace_frame = replace_frame
            && (surface.uploaded_to != surface.snapshot
                || surface.current_frame.as_ref().map(|f| f.dimensions())
                    != self.frame.as_ref().map(|f| f.dimensions()));
        let sampled_copy = self.sampled_copy;
        let copy = self.tmux_copy_update(committed, anchor, rendition, Instant::now());
        let surface = self.tmux.as_ref().unwrap();
        let keep_copy = self.copy_drawn.as_ref().is_some_and(|draw| {
            authority
                .copy_area
                .is_some_and(|region| region_contains(region, draw.footprint))
        });
        let replace_copy = copy.is_some() || !keep_copy;
        let clear_copy = if copy.is_none() && !keep_copy {
            self.copy_drawn.as_ref().and_then(|draw| {
                surface
                    .encoder
                    .erase(draw.footprint, anchor, rendition)
                    .ok()
            })
        } else {
            None
        };
        let copy_bytes = copy
            .as_ref()
            .map(|(_, bytes)| bytes.as_slice())
            .or(clear_copy.as_deref());
        let frame = replace_frame.then(|| self.frame.as_ref().expect("prepared relayout frame"));
        let result = if let Some(file) = frame.and_then(|frame| surface.frame_file(frame)) {
            surface
                .encoder
                .relayout_file(old, area, file, anchor, rendition, copy_bytes)
        } else {
            frame
                .map(|frame| HeaderCheckedPng::new(frame.bytes()))
                .transpose()
                .and_then(|png| {
                    surface
                        .encoder
                        .relayout(old, area, png, anchor, rendition, copy_bytes)
                })
        };
        match result {
            Ok(bytes) => {
                let snapshot = surface.snapshot;
                self.copy_staged = copy.map(|(draw, _)| draw);
                self.tmux_submit(
                    writer,
                    Operation::Relayout {
                        area,
                        band: authority.region,
                        snapshot,
                        replace_copy,
                        replace_frame,
                    },
                    Transaction::raw(bytes),
                );
            }
            Err(_) => {
                self.sampled_copy = sampled_copy;
                self.tmux_withdraw_art(writer);
            }
        }
    }

    fn tmux_update_route(&mut self, writer: &mut TerminalWriter, now: Instant) -> bool {
        let surface = self.tmux.as_mut().unwrap();
        let observed = surface.clients.load(Ordering::Acquire);
        let previous = surface.observed_route();
        if surface
            .client_wake
            .is_some_and(|wake| now >= wake || observed != previous)
        {
            surface.client_wake = (!self.disabled).then_some(now + CLIENT_POLL);
            let was_hidden =
                std::mem::replace(&mut surface.hidden, observed == TMUX_HIDDEN_SNAPSHOT);
            if surface.hidden != was_hidden
                && let Some(animation) = &mut self.animation
            {
                let elapsed = now - self.began;
                if surface.hidden {
                    let _ = animation.playback.pause(PauseReason::Hidden, elapsed);
                } else {
                    let _ = animation.playback.resume(PauseReason::Hidden, elapsed);
                    if surface.presented.is_some() && !surface.withdraw {
                        let _ = animation.playback.presented(elapsed);
                    }
                }
            }
            // The observer advances the generation when a returning client
            // could have missed image commands. A visibility change alone
            // does not invalidate terminal image resources.
            let snapshot = if surface.hidden {
                surface.snapshot
            } else {
                observed
            };
            if dimensions(snapshot) != dimensions(surface.snapshot) {
                if snapshot != 0 {
                    (self.width_px_per_cell, self.height_px_per_cell) = dimensions(snapshot);
                    self.cached_authority.set(None);
                    surface.reselect_after_withdrawal = true;
                }
                surface.withdraw_overlays |= snapshot == 0;
                if !surface.withdraw && surface.has_cleanup() {
                    surface.withdraw = true;
                    if let Some(animation) = &mut self.animation {
                        let _ = animation
                            .playback
                            .pause(PauseReason::TargetAbsent, now - self.began);
                    }
                    self.sampled_copy = None;
                }
            }
            if Surface::local_file_route(snapshot) != surface.can_send_file() {
                surface.relayout |= surface.presented.is_some();
                self.last_tier_region = None;
            }
            if snapshot != surface.snapshot || surface.hidden != was_hidden {
                surface.blank_last_version = None;
                surface.blank_retry_version = None;
                surface.snapshot = snapshot;
                // Even a client with the same cell dimensions and file
                // access may have missed the upload for a pending select.
                self.tmux_cancel_draw(writer);
                return true;
            }
        }
        false
    }

    fn tmux_hold_graphics(&mut self, writer: &mut TerminalWriter, entry: u64) -> bool {
        let surface = self.tmux.as_mut().unwrap();
        if entry == 0 || self.disabled || surface.hidden || surface.snapshot == 0 {
            return false;
        }
        let verified = if entry > 1 {
            surface.reentry_route(entry)
        } else {
            surface.snapshot
        };
        if verified == surface.snapshot && !surface.layout_holds_graphics() {
            return false;
        }
        let split = surface
            .layout()
            .is_some_and(|layout| layout.shared_unverified(surface.snapshot));
        if !surface.withdraw && (surface.presented.is_some() || surface.seeded.is_some()) {
            self.tmux_withdraw_art(writer);
        } else if let Some(operation) = surface.staged
            && !matches!(operation, Operation::OverlayPresent(OverlayId::Title, _))
        {
            // A denial can arrive after the route read, before an initial
            // upload or badge has written a single byte. Keep native text,
            // removals and the mandatory tail of any open envelope.
            self.tmux_cancel_draw(writer);
        }
        if split {
            self.record(SessionDiagnostic::TmuxSplitUnverified);
        } else if verified == 0 {
            self.record(SessionDiagnostic::TmuxReentryUnverified);
        }
        true
    }

    pub(super) fn tmux_tick(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        empty: bool,
    ) {
        if let Some(operation) = writer.graphics.take_completed() {
            self.tmux_written(operation);
        }
        let grid_changed = self.tmux.as_mut().unwrap().reconcile_grid();
        // A width conflict can disappear between ticks. Neither the old
        // backup nor output observed under incompatible widths is reusable.
        if self
            .tmux
            .as_ref()
            .and_then(Surface::layout)
            .is_some_and(TmuxLayout::take_width_change)
        {
            self.tmux_revoke(writer, RevokeReason::CellWidthsChanged);
            self.cached_authority.set(None);
            self.trust.forget_tmux_cells();
            self.record(SessionDiagnostic::TmuxWidthsChanged);
        } else if let Some(change) = grid_changed {
            self.tmux_revoke(writer, RevokeReason::GridChanged);
            self.cached_authority.set(None);
            match change {
                GridChange::Unobserved => self.trust.forget_tmux_cells(),
                GridChange::RecheckRepaint => self.trust.recheck_tmux_repaint(),
            }
        }
        let now = Instant::now();
        let route_changed = self.tmux_update_route(writer, now);
        let hold_graphics = self.tmux_hold_graphics(writer, committed.alternate_entries());
        let surface = self.tmux.as_mut().unwrap();
        // A linked client can leave without changing the visible snapshot.
        // Keep the pending IDs until every recipient is reachable again.
        if let Some(Operation::RetryDeletes(route)) = surface.staged
            && !surface.retry_allowed(route)
            && !writer.graphics.is_started()
            && matches!(
                writer.graphics.revoke(TMUX_GENERATION),
                output::Revocation::Cancelled { .. }
            )
        {
            surface.cancel_staged();
        }
        if route_changed || hold_graphics || surface.snapshot == 0 || self.disabled {
            surface.cancel_unstarted_placement(writer);
            if let Some(operation) = writer.graphics.take_completed() {
                self.tmux_written(operation);
            }
        }
        let surface = self.tmux.as_ref().unwrap();
        if self.batch.active() {
            return;
        }
        // Recheck retained uploads against the committed application view.
        // Route and grid changes above already revoke the old transaction.
        if let Some(Operation::PrepareFrame(frame)) = surface.staged
            && !writer.graphics.is_started()
            && !self.tmux_upload_authorized(committed, frame)
        {
            self.tmux_cancel_draw(writer);
        } else if surface.staged.is_some() {
            return;
        }
        // A skipped restore queues no write to wake the relay. Keep
        // walking the remaining layers until one actually needs the tty.
        for id in OverlayId::ALL {
            let surface = self.tmux.as_mut().unwrap();
            let Some(overlay) = &mut surface.overlays[id.index()] else {
                continue;
            };
            let has_cells = overlay.drawn.is_some();
            let remove = if has_cells {
                surface.withdraw_overlays
                    || self.disabled
                    || overlay.waiting_app != 0
                    || (id == OverlayId::Badge
                        && (hold_graphics
                            || dimensions(overlay.uploaded_to) != dimensions(surface.snapshot)))
            } else {
                // An upload whose grid was cancelled only needs ID deletion.
                overlay.uploaded_to != 0
            };
            if !remove {
                continue;
            }
            if committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                let authority = (!surface.geometry_lost)
                    .then_some(overlay.drawn.as_ref())
                    .flatten()
                    .and_then(|backup| self.trust.tmux_restore_cursor(backup));
                if has_cells && authority.is_none() {
                    surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                }
                let mut cleanup = overlay
                    .removal(id, authority)
                    .expect("bounded overlay removal");
                if let Some(grid) = surface.grid
                    && let Some((anchor, _)) = authority
                    && grid
                        .protect(
                            &mut cleanup,
                            self.initial_size,
                            Some(anchor),
                            output::GridEdit::Restore,
                        )
                        .is_err()
                {
                    surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                    cleanup = overlay.removal(id, None).expect("bounded overlay deletion");
                }
                if !cleanup.is_empty() {
                    self.tmux_submit(
                        writer,
                        Operation::OverlayRemove(id),
                        Transaction::raw(cleanup),
                    );
                    return;
                }
            }
            if has_cells {
                surface.unknown_cells_since = Some(self.trust.tmux_replacement());
            }
            let passing = overlay.finish_removal(id, surface.geometry_lost);
            if !surface.withdraw && !surface.overlays_hold_application() {
                self.batch.admit(passing);
            }
            // A native title leaves only cells. A later app full erase or
            // screen switch can still prove their cleanup before session exit.
            // A badge also owns an image that could not be deleted here.
            if id == OverlayId::Badge {
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
            }
            if self.batch.active() {
                return;
            }
        }
        let surface = self.tmux.as_mut().unwrap();
        surface.withdraw_overlays = false;
        if surface.withdraw || self.disabled {
            if surface.presented.is_some() || surface.seeded.is_some() {
                if !committed.is_ground()
                    || committed.synchronized_update() != SynchronizedUpdate::Disabled
                {
                    // Cannot insert a reply-free DCS into incomplete application
                    // syntax. Relinquish the overlay and prioritize app output.
                    surface.presented = None;
                    surface.seeded = None;
                    surface.current_frame = None;
                    self.copy_drawn = None;
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    return;
                }
                let mut cleanup = surface
                    .encoder
                    .delete()
                    .expect("bounded exact image deletion");
                if let Some(area) = surface.presented {
                    if !surface.geometry_lost
                        && let Some((anchor, rendition)) = self.trust.tmux_cursor()
                        && let Ok(mut erase) = surface.encoder.erase(area, anchor, rendition)
                    {
                        if let Some(copy) = &self.copy_drawn
                            && let Ok(reset) =
                                surface.encoder.erase(copy.footprint, anchor, rendition)
                        {
                            erase.extend(reset);
                        }
                        if surface.grid.is_none_or(|grid| {
                            grid.protect(
                                &mut erase,
                                self.initial_size,
                                Some(anchor),
                                output::GridEdit::Restore,
                            )
                            .is_ok()
                        }) && erase.len() + cleanup.len() <= output::MAX_TRANSACTION_BYTES
                        {
                            erase.extend(cleanup);
                            cleanup = erase;
                        } else {
                            surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                        }
                    } else {
                        // A resize can move grid cells before SIGWINCH reaches us.
                        // Withdraw the image by ID and wait for a child full erase
                        // or screen switch before claiming the grid is restored.
                        surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                    }
                }
                self.tmux_submit(writer, Operation::Remove, Transaction::raw(cleanup));
                return;
            }
            surface.withdraw = false;
            surface.geometry_lost = false;
            if self.disabled {
                return;
            }
        }
        if surface.deferred.pending() {
            if !self.trust.is_valid() {
                surface.abandon_deletes();
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
            } else if let Some(route) = surface.delete_route()
                && committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                let bytes = surface.deferred_deletions();
                self.tmux_submit(
                    writer,
                    Operation::RetryDeletes(route),
                    Transaction::raw(bytes),
                );
                return;
            }
        }
        self.load();
        if self.disabled
            || !self.candidates.is_empty()
            || !empty
            || !committed.is_ground()
            || committed.synchronized_update() != SynchronizedUpdate::Disabled
        {
            return;
        }
        let surface = self.tmux.as_mut().unwrap();
        if surface.withdraw
            || surface.grid_pending()
            || surface.geometry_retry.is_some()
            || surface.snapshot == 0
            || surface.hidden
        {
            return;
        }
        if surface.relayout
            && let Some(frame) = &self.frame
            && self.art_dimensions != Some(frame.dimensions())
        {
            self.art_dimensions = Some(frame.dimensions());
            self.cached_authority.set(None);
        }

        if surface.reselect_after_withdrawal && matches!(self.load, Load::Done) {
            surface.reselect_after_withdrawal = false;
            self.art_dimensions = None;
            self.cached_authority.set(None);
            self.frame = None;
            self.selected_tier = None;
            self.last_tier_region = None;
        }
        self.tmux_probe_pane(committed);
        let surface = self.tmux.as_ref().unwrap();
        let mut overlays = [OverlayId::Title, OverlayId::Badge]
            .into_iter()
            .filter(|&id| !hold_graphics || id == OverlayId::Title);
        let needs_overlay = overlays.clone().any(|id| {
            surface.overlays[id.index()]
                .as_ref()
                .is_some_and(|overlay| {
                    overlay.drawn.is_none()
                        || (id == OverlayId::Badge && overlay.uploaded_to != surface.snapshot)
                })
        });
        if needs_overlay
            && let Some((anchor, rendition)) = self.trust.tmux_cursor()
            && let Some(view) = committed.view()
        {
            let areas = if let Ok(authority) = self.authority(committed) {
                authority.overlay_areas
            } else {
                self.committed_targets(&view)
                    .ok()
                    .map(|targets| {
                        self.overlay_targets(targets, |area| {
                            self.trust.address(&view, area).is_some()
                        })
                    })
                    .unwrap_or_default()
            };
            if overlays.any(|id| {
                let area = areas[id.index()];
                self.tmux_tick_overlay(id, writer, &view, area, anchor, rendition)
            }) {
                return;
            }
        }
        let surface = self.tmux.as_ref().unwrap();
        if self.hero_failed || hold_graphics {
            return;
        }
        if surface.presented.is_none()
            // A real resize invalidates cursor coordinates. Wait for the
            // child's redraw before choosing a raster for this geometry.
            && self.trust.tmux_cursor().is_some()
            && self.metadata.is_some()
            && let Ok(authority) = self.authority(committed)
            && self.last_tier_region != Some(authority.region)
        {
            // An overlay can own the worker while the previous route's
            // file-only frame is still here. Never seed before reselection.
            if !matches!(self.load, Load::Done) {
                return;
            }
            // A resize may produce several valid welcome bands before its
            // final redraw. An already loaded frame belongs to the old band
            // and cannot prevent reconsidering a better fitting tier.
            if surface.seeded.is_some() {
                self.tmux_withdraw_art(writer);
                self.sample_wake = Some(now);
                return;
            }
            self.last_tier_region = Some(authority.region);
            self.selected_tier = None;
            self.art_dimensions = None;
            self.frame = None;
            self.cached_authority.set(None);
            if let Some(spec) = self.select_tier(authority.region) {
                self.request_frame(spec);
                self.load();
                return;
            }
        }
        let Some((placement, anchor)) = self.observe_authority(committed) else {
            return;
        };
        let Some((cursor, rendition)) = self.trust.tmux_cursor() else {
            return;
        };
        if cursor != anchor {
            return;
        }
        let Ok(authority) = self.authority(committed) else {
            return;
        };
        let area = placement.footprint;
        if let Some(old) = self.tmux.as_ref().unwrap().presented
            && (old != area || self.tmux.as_ref().unwrap().relayout)
        {
            self.tmux_relayout(writer, committed, old, area, anchor, rendition);
            return;
        }
        if self.tmux.as_ref().unwrap().presented == Some(area)
            && let Some((draw, bytes)) = self.tmux_copy_update(committed, anchor, rendition, now)
        {
            self.copy_staged = Some(draw);
            self.tmux_submit(writer, Operation::Copy, Transaction::raw(bytes));
            return;
        }
        let surface = self.tmux.as_mut().unwrap();
        let (op, result) = if let Some(old) = surface.presented {
            debug_assert_eq!(old, area);
            if surface.uploaded_to != surface.snapshot {
                let Some(frame) = &surface.current_frame else {
                    return;
                };
                let result = surface.upload(area, frame);
                (Operation::Replay(surface.snapshot), result)
            } else {
                let Some(animation) = &mut self.animation else {
                    return;
                };
                let Some((wanted, phase, next)) = animation.sample(now - self.began) else {
                    return;
                };
                if animation.playback.is_paused() {
                    return;
                }
                let elapsed = animation.playback.elapsed();
                let due = select_due(animation.selected_at, animation.interval(phase), now);
                if !matches!(self.load, Load::Done) {
                    return;
                }
                let slot = match surface.selected {
                    Slot::First => Slot::Second,
                    Slot::Second => Slot::First,
                };
                if animation.ready.is_some() {
                    // A slow transfer may outlast its source sample. Present it once
                    // ready, then sample from current time so it cannot create a backlog.
                    let frame_due = now + surface.prepared_frame_time.saturating_sub(elapsed);
                    if let Some(at) = due.max(Some(frame_due)).filter(|at| now < *at) {
                        self.sample_wake = Some(at);
                        return;
                    }
                    (
                        Operation::SelectFrame(slot),
                        surface.encoder.select_frame(slot),
                    )
                } else if let Some(frame) = &self.frame
                    && let Some(requested) = animation.requested
                    && Some(requested) != animation.current
                {
                    let append = !surface.second_exists;
                    let result = if let Some(file) = surface.frame_file(frame) {
                        surface.encoder.prepare_file_frame(file, slot, append)
                    } else {
                        HeaderCheckedPng::new(frame.bytes())
                            .and_then(|png| surface.encoder.prepare_frame(png, slot, append))
                    };
                    (Operation::PrepareFrame(requested), result)
                } else {
                    let mut target = wanted;
                    let mut frame_time = elapsed;
                    let lead = due.map_or(Duration::ZERO, |at| at - now);
                    if let Some(delay) = next {
                        let after = if animation.current == Some(wanted) {
                            lead.max(delay)
                        } else {
                            lead
                        };
                        if !after.is_zero()
                            && let Some((phase, sample)) = animation.playback.upcoming(0, after)
                        {
                            let Some(upcoming) = animation.reference(phase, sample) else {
                                return;
                            };
                            target = upcoming;
                            // When prefetching a future frame, never select it early.
                            frame_time += after;
                        }
                    }
                    if animation.current == Some(target) {
                        self.sample_wake = next.map(|delay| now + delay);
                        return;
                    }
                    let Some(spec) = animation.frame(target) else {
                        return;
                    };
                    self.frame = None;
                    animation.requested = Some(target);
                    surface.prepared_frame_time = frame_time;
                    self.request_frame(spec);
                    self.load();
                    return;
                }
            }
        } else if surface.seeded == Some(area) && surface.uploaded_to == surface.snapshot {
            // Large transfer has fully drained. A separate cursor-bearing
            // write now uses the current committed view and geometry.
            if let Some(animation) = &mut self.animation {
                let _ = animation
                    .playback
                    .resume(PauseReason::TargetAbsent, now - self.began);
            }
            (
                Operation::Initial {
                    area,
                    band: authority.region,
                },
                surface
                    .encoder
                    .placement(area, anchor, rendition)
                    .map(Transaction::raw),
            )
        } else {
            if surface.seeded.is_some_and(|seeded| seeded != area) {
                self.tmux_withdraw_art(writer);
                self.sample_wake = Some(now);
                return;
            }
            if let Some(animation) = &mut self.animation
                && matches!(self.load, Load::Done)
                && let Some((wanted, _, _)) = animation.sample(now - self.began)
                && animation.requested != Some(wanted)
                && let Some(spec) = animation.frame(wanted)
            {
                animation.requested = Some(wanted);
                self.frame = None;
                self.request_frame(spec);
                self.load();
                return;
            }
            let Some(frame) = self.frame.as_ref() else {
                return;
            };
            (
                Operation::Seed {
                    area,
                    snapshot: surface.snapshot,
                },
                surface.upload(area, frame),
            )
        };
        match result {
            Ok(bytes) => self.tmux_submit(writer, op, bytes),
            Err(_) => self.unavailable(),
        }
    }
}

fn has_focus_report(prefix: &mut u8, input: &[u8]) -> bool {
    let mut refresh = false;
    // Input remains unchanged. A match only asks the observer to check the
    // actual route. Keep the prefix so reports can span multiple reads.
    for &byte in input {
        *prefix = match (*prefix, byte) {
            (2, b'I' | b'O') => {
                refresh = true;
                0
            }
            (_, 0x1b) => 1,
            (1, b'[') => 2,
            _ => 0,
        };
    }
    refresh
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::manifest::Manifest;
    use crate::assets::store::ArtifactId;
    use crate::session::owned_trust::Rendition;

    fn test_pane(probe: Option<TmuxBlankProbe>) -> Owned {
        test_pane_with_clients(probe, test_clients(10, 20))
    }

    pub(super) fn test_pane_with_clients(
        probe: Option<TmuxBlankProbe>,
        clients: PaneClients,
    ) -> Owned {
        let mut owned = Owned::new_tmux(
            OwnedThemeChoice::Random(Vec::new()),
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            clients,
            ImageIdLease::reserve().unwrap(),
            None,
            probe,
            Arc::new(super::super::super::Poller::new().unwrap()),
        );
        // Route tests inject a ready surface. An empty selection completing
        // between two ticks would disable it independently of those routes.
        owned.load = Load::Done;
        owned.worker = None;
        owned
    }

    #[test]
    fn submitted_copy_and_badge_counts_require_the_full_write_and_never_claim_acks() {
        let mut owned = test_pane(None);
        let surface = owned.tmux.as_mut().unwrap();
        let badge = Operation::OverlayPresent(OverlayId::Badge, surface.snapshot);
        surface.overlays[OverlayId::Badge.index()] =
            Some(PaneOverlay::new(ImageIdLease::reserve().unwrap()));
        let mut writer = TerminalWriter::default();
        for (operation, copies, badges) in [
            (Operation::Copy, 1, 0),
            (badge, 1, 1),
            (badge, 1, 2),
            (Operation::Copy, 2, 2),
        ] {
            // Only the operation tag and its completion matter to accounting.
            owned.tmux_submit(
                &mut writer,
                operation,
                Transaction::raw(b"\x1b[0m".to_vec()),
            );
            let before = owned.summary;
            assert!(matches!(
                writer.graphics.write_once(|_| Ok(1), |_| {}),
                output::Outcome::Pending
            ));
            assert_eq!(owned.summary, before);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!("expected a completed operation");
            };
            owned.tmux_written(sent);
            assert_eq!(owned.summary.tmux_copy_updates_submitted, copies);
            assert_eq!(owned.summary.tmux_badge_placements_submitted, badges);
            assert_eq!(owned.summary.copy_updates_acknowledged, 0);
            assert_eq!(owned.summary.badge_placements_acknowledged, 0);
        }
    }

    #[test]
    fn only_a_fresh_layout_check_can_release_new_graphics_after_resize() {
        let (mut probe, requests, _results) = TmuxBlankProbe::pair();
        let layout = probe.track_layout();
        let mut owned = test_pane(Some(probe));
        owned.disabled = false;
        owned.diagnostics.clear();
        let mut writer = TerminalWriter::default();
        let snapshot = owned.tmux.as_ref().unwrap().snapshot;
        layout.publish(snapshot, false, false);
        assert!(!owned.tmux_hold_graphics(&mut writer, 1));
        let before = layout.begin_audit();
        owned.revoke(&mut writer, RevokeReason::GeometryChanged);
        assert!(!layout.finish_audit(before));
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        let first = layout.begin_audit();
        // The hint queue is full. The in-progress result still cannot
        // authorize a subsequent resize with identical dimensions.
        owned.revoke(&mut writer, RevokeReason::ResizeSignal);
        assert!(matches!(
            requests.try_recv(),
            Ok(TmuxObservationRequest::Route)
        ));
        assert!(requests.try_recv().is_err());
        assert!(!layout.finish_audit(first));
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        assert!(!owned.hold_application());
        let fresh = layout.begin_audit();
        layout.publish(snapshot, false, false);
        assert!(layout.finish_audit(fresh));
        assert!(!owned.tmux_hold_graphics(&mut writer, 1));
        assert!(owned.diagnostics.is_empty());
    }

    #[test]
    fn a_split_stops_images_even_without_a_route_change_but_preserves_native_titles() {
        let (mut probe, requests, _results) = TmuxBlankProbe::pair();
        let layout = probe.track_layout();
        let mut owned = test_pane(Some(probe));
        owned.disabled = false;
        owned.diagnostics.clear();
        let mut writer = TerminalWriter::default();
        let snapshot = owned.tmux.as_ref().unwrap().snapshot;
        layout.publish(snapshot, true, true);
        assert!(!owned.tmux_hold_graphics(&mut writer, 1));
        owned.tmux_submit(
            &mut writer,
            Operation::Replay(snapshot),
            Transaction::raw(vec![1]),
        );
        layout.publish(snapshot, true, false);
        assert!(matches!(
            owned.tmux.as_ref().unwrap().admission(),
            GraphicsAdmission::Closed
        ));
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        assert!(!writer.graphics.has_pending());
        assert!(!owned.hold_application());
        owned.tmux_submit(
            &mut writer,
            Operation::OverlayPresent(OverlayId::Title, snapshot),
            Transaction::raw(vec![1]),
        );
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        assert!(matches!(
            owned.tmux.as_ref().unwrap().admission(),
            GraphicsAdmission::Open
        ));
        assert!(writer.graphics.has_pending());
        owned.tmux_cancel_draw(&mut writer);
        layout.publish(snapshot, false, false);
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        layout.publish(snapshot + (1 << u32::BITS), false, true);
        assert!(owned.tmux_hold_graphics(&mut writer, 1));
        layout.publish(snapshot, true, true);
        assert!(!owned.tmux_hold_graphics(&mut writer, 1));
        layout.publish(snapshot, true, false);
        assert!(owned.tmux_hold_graphics(&mut writer, 2));
        let Ok(TmuxObservationRequest::Reentry(verdict)) = requests.try_recv() else {
            panic!("missing fresh reentry check")
        };
        verdict.store(0, Ordering::Release);
        assert!(owned.tmux_hold_graphics(&mut writer, 2));
        assert_eq!(
            owned.finish_session(true).0,
            [SessionDiagnostic::TmuxSplitUnverified]
        );
    }

    #[test]
    fn reentry_needs_a_fresh_verdict_for_this_screen_and_client() {
        let (probe, requests, _results) = TmuxBlankProbe::pair();
        let mut owned = test_pane(Some(probe));
        owned.disabled = false;
        let mut writer = TerminalWriter::default();
        let snapshot = owned.tmux.as_ref().unwrap().snapshot;
        let next_check = || {
            let Ok(TmuxObservationRequest::Reentry(result)) = requests.try_recv() else {
                panic!("missing reentry check")
            };
            result
        };

        assert!(!owned.tmux_hold_graphics(&mut writer, 1));
        assert!(requests.try_recv().is_err());
        owned.tmux.as_ref().unwrap().request_route();
        assert!(owned.tmux_hold_graphics(&mut writer, 2));
        let pending = Arc::clone(
            &owned
                .tmux
                .as_ref()
                .unwrap()
                .reentry
                .as_ref()
                .expect("keep a single result slot while the observer queue is full")
                .result,
        );
        for _ in 0..32 {
            assert!(owned.tmux_hold_graphics(&mut writer, 2));
        }
        assert!(matches!(
            requests.try_recv(),
            Ok(TmuxObservationRequest::Route)
        ));
        assert!(owned.tmux_hold_graphics(&mut writer, 2));
        let old = next_check();
        assert!(Arc::ptr_eq(&pending, &old));
        assert!(owned.tmux_hold_graphics(&mut writer, 3));
        let current = next_check();
        old.store(snapshot, Ordering::Release);
        assert!(owned.tmux_hold_graphics(&mut writer, 3));
        current.store(snapshot, Ordering::Release);
        assert!(!owned.tmux_hold_graphics(&mut writer, 3));
        let next = snapshot + (1 << u32::BITS);
        owned.tmux.as_mut().unwrap().snapshot = next;
        assert!(owned.tmux_hold_graphics(&mut writer, 3));
        assert!(
            !owned
                .diagnostics
                .contains(&SessionDiagnostic::TmuxReentryUnverified)
        );
        current.store(0, Ordering::Release);
        for _ in 0..2 {
            assert!(owned.tmux_hold_graphics(&mut writer, 3));
        }
        current.store(next, Ordering::Release);
        assert!(!owned.tmux_hold_graphics(&mut writer, 3));
        assert_eq!(
            owned
                .diagnostics
                .iter()
                .filter(|&&d| d == SessionDiagnostic::TmuxReentryUnverified)
                .count(),
            1
        );
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn retry_id_cleanup_only_after_visibility_and_continuous_ownership() {
        for lost in [TMUX_HIDDEN_SNAPSHOT, 0] {
            for (output, retry) in [
                (b"\x1b[?1049l".as_slice(), true),
                (b"\x1b[?1049l\x1bPtmux;child\x1b\\", false),
            ] {
                let mut owned = test_pane(None);
                owned.disabled = false;
                owned.ever_placed = true;
                owned.diagnostics.clear();
                let mut writer = TerminalWriter::default();
                let mut view = TerminalObservation::new_tmux(24, 80);
                let startup = b"\x1b[?1049h\x1b[0m\x1b[2J\x1b[5;5H";
                view.advance_unlimited(startup);
                owned.committed(startup);
                let surface = owned.tmux.as_ref().unwrap();
                let visible = surface.snapshot;
                let clients = Arc::clone(&surface.clients);
                let delete = surface.encoder.delete().unwrap();
                clients.store(lost, Ordering::Release);
                owned.tmux_update_route(&mut writer, Instant::now());
                owned.tmux_submit(
                    &mut writer,
                    Operation::Remove,
                    Transaction::raw(delete.clone()),
                );
                let output::Outcome::Sent(sent) =
                    writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                else {
                    panic!("first removal")
                };
                owned.tmux_written(sent);
                assert!(!owned.has_cleanup() && !owned.hold_application());
                assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
                for byte in output.chunks(1) {
                    view.advance_unlimited(byte);
                    owned.committed(byte);
                }
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
                clients.store(visible, Ordering::Release);
                owned.tmux_tick(&mut writer, &view, true);
                assert_eq!(writer.graphics.is_removal(), retry);
                if retry {
                    let output::Outcome::Sent(sent) = writer.graphics.write_once(
                        |b| {
                            assert_eq!(b, delete);
                            Ok(b.len())
                        },
                        |_| {},
                    ) else {
                        panic!("missing ID-only retry")
                    };
                    owned.tmux_written(sent);
                    owned.tmux_tick(&mut writer, &view, true);
                    assert!(!writer.graphics.has_pending());
                }
                let (warnings, _) = owned.finish_session(true);
                assert_eq!(
                    warnings.contains(&SessionDiagnostic::GraphicsCleanupUncertain),
                    !retry
                );
            }
        }
    }

    #[test]
    fn staged_retry_cannot_delete_an_id_after_application_takeover() {
        let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
        let coverage = probe.track_cleanup_route();
        let mut owned = test_pane(Some(probe));
        owned.disabled = false;
        let surface = owned.tmux.as_mut().unwrap();
        let snapshot = surface.snapshot;
        surface.deferred.hero = true;
        let mut writer = TerminalWriter::default();
        let mut view = TerminalObservation::new_tmux(24, 80);
        coverage.store(snapshot, Ordering::Release);
        owned.tmux_tick(&mut writer, &view, false);
        assert!(writer.graphics.is_removal());

        // Losing coverage before the first byte lets application output
        // go first. A passthrough command can take over our image ID.
        coverage.store(0, Ordering::Release);
        let output = b"\x1bPtmux;child\x1b\\";
        let mut queue = output.iter().copied().collect();
        assert!(!owned.hold_application());
        writer
            .write_once(
                &mut queue,
                owned.admission(&view),
                |bytes| {
                    assert_eq!(bytes, output);
                    Ok(bytes.len())
                },
                |bytes| {
                    view.advance_unlimited(bytes);
                    owned.committed(bytes);
                },
            )
            .result()
            .unwrap();
        assert!(queue.is_empty());
        assert!(
            owned
                .diagnostics
                .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
        );
        coverage.store(snapshot, Ordering::Release);
        assert!(matches!(owned.admission(&view), GraphicsAdmission::Closed));
        owned.tmux_tick(&mut writer, &view, false);
        assert!(
            !writer.graphics.has_pending(),
            "application now owns the ID"
        );
    }

    #[test]
    fn split_retries_exact_deletions_once_without_claiming_delivery() {
        for resize in [false, true] {
            let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            let coverage = probe.track_cleanup_route();
            let mut owned = test_pane(Some(probe));
            owned.disabled = false;
            owned.diagnostics.clear();
            let mut writer = TerminalWriter::default();
            let view = TerminalObservation::new_tmux(24, 80);
            let surface = owned.tmux.as_mut().unwrap();
            let snapshot = surface.snapshot;
            surface.overlays[OverlayId::Badge.index()] =
                Some(PaneOverlay::new(ImageIdLease::reserve().unwrap()));
            surface.deferred.hero = true;
            surface.deferred.badge = true;
            let deletes = surface.deferred_deletions();
            if resize {
                owned.revoke(&mut writer, RevokeReason::ResizeSignal);
                layout.publish(snapshot, true, false);
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
                assert!(layout.finish_audit(layout.begin_audit()));
            } else {
                // A hidden split can be downgraded with no resize signal.
                let clients = Arc::clone(&surface.clients);
                layout.publish(TMUX_HIDDEN_SNAPSHOT, true, false);
                clients.store(TMUX_HIDDEN_SNAPSHOT, Ordering::Release);
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
                layout.publish(snapshot, true, false);
                clients.store(snapshot, Ordering::Release);
            }
            owned.tmux_tick(&mut writer, &view, false);
            assert!(!writer.graphics.has_pending(), "a viewer is still missing");
            coverage.store(snapshot, Ordering::Release);
            let write = |writer: &mut TerminalWriter| {
                let output::Outcome::Sent(done) = writer.graphics.write_once(
                    |b| {
                        assert_eq!(b, deletes);
                        Ok(b.len())
                    },
                    |_| {},
                ) else {
                    panic!("missing ID-only retry")
                };
                done
            };
            owned.tmux_tick(&mut writer, &view, false);
            assert!(writer.graphics.is_removal());
            coverage.store(0, Ordering::Release);
            // The observer can publish after the last tick but before
            // the first byte. This must not spend the only retry.
            assert!(matches!(owned.admission(&view), GraphicsAdmission::Closed));
            owned.tmux_tick(&mut writer, &view, false);
            assert!(
                !writer.graphics.has_pending(),
                "unstarted retry must be revocable"
            );
            coverage.store(snapshot, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            owned.tmux_written(write(&mut writer));
            assert!(!owned.hold_application());
            assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
            owned.tmux_tick(&mut writer, &view, false);
            assert!(
                !writer.graphics.has_pending(),
                "no retry loop on weak evidence"
            );
            layout.publish(snapshot, true, true);
            owned.tmux_tick(&mut writer, &view, false);
            owned.tmux_written(write(&mut writer));
            assert!(!owned.tmux.as_ref().unwrap().cleanup_unproven());
        }
    }

    #[test]
    fn resize_deletions_wait_for_a_route_that_forwards_during_redraw() {
        for reason in [RevokeReason::ResizeSignal, RevokeReason::GeometryChanged] {
            for all in [false, true] {
                let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
                let coverage = probe.track_cleanup_route();
                let layout = probe.track_layout();
                let mut owned = test_pane(Some(probe));
                owned.disabled = false;
                owned.diagnostics.clear();
                let mut writer = TerminalWriter::default();
                let view = TerminalObservation::new_tmux(24, 80);
                let surface = owned.tmux.as_mut().unwrap();
                let snapshot = surface.snapshot;
                coverage.store(snapshot, Ordering::Release);
                if all {
                    layout.publish(snapshot, false, true);
                }
                surface.seeded = Some(CellRegion {
                    column: 1,
                    row: 1,
                    width: 2,
                    height: 1,
                });
                let delete = surface.encoder.delete().unwrap();
                owned.revoke(&mut writer, reason);
                owned.tmux_tick(&mut writer, &view, false);
                let finish_delete = |writer: &mut TerminalWriter| {
                    let output::Outcome::Sent(done) = writer.graphics.write_once(
                        |b| {
                            assert_eq!(b, delete);
                            Ok(b.len())
                        },
                        |_| {},
                    ) else {
                        panic!("missing ID-only removal")
                    };
                    done
                };
                owned.tmux_written(finish_delete(&mut writer));
                assert!(!owned.hold_application());
                // Even a previous all route can have been downgraded in
                // the same redraw that delivered the resize signal.
                assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
                assert!(layout.finish_audit(layout.begin_audit()));
                if !all {
                    layout.publish(snapshot + (1 << u32::BITS), false, true);
                    owned.tmux_tick(&mut writer, &view, false);
                    assert!(!writer.graphics.has_pending());
                    layout.publish(snapshot, false, true);
                }
                owned.tmux_tick(&mut writer, &view, false);
                owned.tmux_written(finish_delete(&mut writer));
                assert!(!owned.tmux.as_ref().unwrap().cleanup_unproven());
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
            }
        }
    }

    #[test]
    fn deferred_deletes_survive_cancellation_but_never_cross_a_suspension() {
        for reason in [RevokeReason::ResizeSignal, RevokeReason::Suspend] {
            let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
            let coverage = probe.track_cleanup_route();
            let mut owned = test_pane(Some(probe));
            owned.disabled = false;
            owned.diagnostics.clear();
            let mut writer = TerminalWriter::default();
            let view = TerminalObservation::new_tmux(24, 80);
            let surface = owned.tmux.as_mut().unwrap();
            let snapshot = surface.snapshot;
            surface.overlays[OverlayId::Badge.index()] =
                Some(PaneOverlay::new(ImageIdLease::reserve().unwrap()));
            surface.deferred = DeferredDeletes {
                hero: true,
                badge: true,
                ..DeferredDeletes::default()
            };
            // The visible client can stay the same while another is away.
            for stale in [
                0,
                TMUX_HIDDEN_SNAPSHOT,
                snapshot ^ crate::TMUX_LOCAL_FILE_CLIENT,
            ] {
                coverage.store(stale, Ordering::Release);
                owned.tmux_tick(&mut writer, &view, false);
                assert!(!writer.graphics.has_pending());
            }
            coverage.store(snapshot, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            assert!(writer.graphics.is_removal());
            // Coverage can change without a visible route change. Do not
            // start a retry for a subset, but finish any open DCS.
            coverage.store(0, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            assert!(!writer.graphics.has_pending());
            coverage.store(snapshot, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            let expected = owned.tmux.as_ref().unwrap().deferred_deletions();
            assert!(matches!(
                writer.graphics.write_once(|_| Ok(1), |_| {}),
                output::Outcome::Pending
            ));
            coverage.store(0, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(
                |bytes| {
                    assert_eq!(bytes, &expected[1..]);
                    Ok(bytes.len())
                },
                |_| {},
            ) else {
                panic!("truncated delete")
            };
            owned.tmux_written(sent);
            assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
            coverage.store(snapshot, Ordering::Release);
            owned.tmux_tick(&mut writer, &view, false);
            assert!(writer.graphics.is_removal());
            owned.revoke(&mut writer, reason);
            assert!(!writer.graphics.has_pending());
            owned.tmux_tick(&mut writer, &view, false);
            if matches!(reason, RevokeReason::Suspend) {
                assert!(!writer.graphics.has_pending());
                let (warnings, _) = owned.finish_session(true);
                assert_eq!(warnings, [SessionDiagnostic::GraphicsCleanupUncertain]);
            } else {
                let output::Outcome::Sent(sent) = writer.graphics.write_once(
                    |b| {
                        assert_eq!(memchr::memmem::find_iter(b, b"a=d,d=I,").count(), 2);
                        Ok(b.len())
                    },
                    |_| {},
                ) else {
                    panic!("lost ID cleanup on resize")
                };
                owned.tmux_written(sent);
                assert!(!owned.tmux.as_ref().unwrap().cleanup_unproven());
            }
        }
    }

    #[test]
    fn only_an_unresolved_route_loss_after_placement_needs_a_warning() {
        let visible = test_clients(10, 20).baseline;
        for (seen, latest, warn) in [
            (0, 0, true),
            (0, visible, false),
            (0, TMUX_HIDDEN_SNAPSHOT, false),
            (TMUX_HIDDEN_SNAPSHOT, TMUX_HIDDEN_SNAPSHOT, false),
            (visible, 0, false), // Exit overtook the first withdrawal.
        ] {
            let mut owned = test_pane(None);
            owned.disabled = false;
            owned.diagnostics.clear();
            owned.ever_placed = true;
            let clients = Arc::clone(&owned.tmux.as_ref().unwrap().clients);
            let mut writer = TerminalWriter::default();
            clients.store(seen, Ordering::Release);
            owned.tmux_update_route(&mut writer, Instant::now());
            owned.revoke(&mut writer, RevokeReason::ChildExit);
            clients.store(latest, Ordering::Release);
            let (warnings, summary) = owned.finish_session(true);
            assert_eq!(
                warnings.contains(&SessionDiagnostic::GraphicsUnavailable),
                warn
            );
            assert_eq!(summary.tmux_route_lost, warn);
            assert_eq!(
                summary
                    .transitions()
                    .any(|(_, _, why)| why == Some("tmux_route_lost")),
                warn
            );
        }
    }

    #[test]
    fn unverified_reentry_is_reported_even_if_exit_overtakes_the_next_tick() {
        for (verified, tick) in [
            (None, false),
            (Some(false), false),
            (Some(false), true),
            (Some(true), false),
            (Some(true), true),
        ] {
            let (probe, requests, _results) = TmuxBlankProbe::pair();
            let mut owned = test_pane(Some(probe));
            owned.disabled = false;
            owned.diagnostics.clear();
            owned.summary.tmux_title_placements_submitted = 1;
            let mut writer = TerminalWriter::default();
            assert!(owned.tmux_hold_graphics(&mut writer, 2));
            let Ok(TmuxObservationRequest::Reentry(result)) = requests.try_recv() else {
                panic!("missing reentry check")
            };
            if let Some(allowed) = verified {
                let snapshot = owned.tmux.as_ref().unwrap().snapshot;
                result.store(if allowed { snapshot } else { 0 }, Ordering::Release);
                if tick {
                    assert_eq!(owned.tmux_hold_graphics(&mut writer, 2), !allowed);
                }
            }
            owned.revoke(&mut writer, RevokeReason::ChildExit);
            let (warnings, _) = owned.finish_session(true);
            if verified == Some(true) {
                assert!(warnings.is_empty());
            } else {
                assert_eq!(warnings, [SessionDiagnostic::TmuxReentryUnverified]);
            }
        }
    }

    #[test]
    fn reentry_denied_after_route_read_cancels_unsent_images_only() {
        for id in [None, Some(OverlayId::Badge), Some(OverlayId::Title)] {
            let (probe, requests, _results) = TmuxBlankProbe::pair();
            let mut owned = test_pane(Some(probe));
            owned.disabled = false;
            let mut writer = TerminalWriter::default();
            assert!(owned.tmux_hold_graphics(&mut writer, 2));
            let Ok(TmuxObservationRequest::Reentry(result)) = requests.try_recv() else {
                panic!("missing reentry check")
            };
            let snapshot = owned.tmux.as_ref().unwrap().snapshot;
            result.store(snapshot, Ordering::Release);
            assert!(!owned.tmux_hold_graphics(&mut writer, 2));
            let operation = if let Some(id) = id {
                owned.tmux.as_mut().unwrap().overlays[id.index()] =
                    Some(PaneOverlay::new(ImageIdLease::reserve().unwrap()));
                Operation::OverlayPresent(id, snapshot)
            } else {
                let area = CellRegion {
                    row: 4,
                    column: 5,
                    width: 4,
                    height: 3,
                };
                Operation::Seed { area, snapshot }
            };
            owned.tmux_submit(&mut writer, operation, Transaction::raw(b"staged".to_vec()));
            assert!(writer.graphics.has_pending());
            // The observer publishes after the first half of tmux_tick.
            owned.tmux_update_route(&mut writer, Instant::now());
            owned
                .tmux
                .as_ref()
                .unwrap()
                .clients
                .store(0, Ordering::Release);
            result.store(0, Ordering::Release);
            assert!(owned.tmux_hold_graphics(&mut writer, 2));
            let keep = id == Some(OverlayId::Title);
            assert_eq!(writer.graphics.has_pending(), keep);
            assert_eq!(owned.tmux.as_ref().unwrap().staged.is_some(), keep);
        }
    }

    #[test]
    fn client_hidden_during_startup_replay_never_supplies_cell_dimensions() {
        let clients = test_clients(10, 20);
        clients
            .current
            .store(TMUX_HIDDEN_SNAPSHOT, Ordering::Release);
        let mut owned = Owned::new_tmux(
            OwnedThemeChoice::Random(Vec::new()),
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            clients,
            ImageIdLease::reserve().unwrap(),
            None,
            None,
            Arc::new(polling::Poller::new().unwrap()),
        );
        let mut writer = TerminalWriter::default();
        let view = TerminalObservation::new_tmux(24, 80);
        owned.tmux_tick(&mut writer, &view, true);
        assert_eq!(
            (owned.width_px_per_cell, owned.height_px_per_cell),
            (10, 20)
        );
        assert!(owned.tmux.as_ref().unwrap().hidden);
        assert!(!writer.graphics.has_pending());
    }

    #[test]
    fn a_pane_selection_yields_to_the_next_batch_even_after_a_short_write() {
        let mut owned = test_pane(None);
        let mut writer = TerminalWriter::default();
        let selection = owned
            .tmux
            .as_ref()
            .unwrap()
            .encoder
            .select_frame(Slot::Second)
            .unwrap();
        owned.tmux_submit(&mut writer, Operation::SelectFrame(Slot::Second), selection);
        assert!(owned.defer_application_read(&writer, true, true));
        assert!(matches!(
            writer.graphics.write_once(|_| Ok(1), |_| {}),
            output::Outcome::Pending
        ));
        assert!(!owned.defer_application_read(&writer, true, true));
        assert!(!owned.defer_application_read(&writer, true, true));
        assert!(writer.graphics.is_started());
    }

    fn inline_animation() -> (Owned, TerminalObservation, TerminalObservation) {
        use crate::session::graphics_allocation::cached_frame;
        use sha2::{Digest, Sha256};
        use std::fs;

        // Pad a real PNG with a private ancillary chunk for a fixed wire workload.
        let png = |padding| {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 16, 16);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_chunk(png::chunk::ChunkType(*b"psNk"), &vec![0; padding])
                .unwrap();
            writer.write_image_data(&[128; 16 * 16 * 4]).unwrap();
            writer.finish().unwrap();
            bytes
        };
        let bytes = png(196_608 - png(0).len());
        assert_eq!(bytes.len(), 196_608);
        let (fixture, _worker, first) = cached_frame();
        let pack = [first.bytes(), &bytes].concat();
        let mut index: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        index.blobs[1].length = bytes.len() as u64;
        index.blobs[1].sha256 = format!("{:x}", Sha256::digest(&bytes));
        index.pack.bytes = pack.len() as u64;
        index.pack.sha256 = format!("{:x}", Sha256::digest(&pack));
        let manifest = serde_json::to_vec(&index).unwrap();
        let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(&manifest))).unwrap();
        let object = fixture.0.join("objects").join(id.as_str());
        fs::create_dir(&object).unwrap();
        fs::File::create(object.join("lease.lock")).unwrap();
        fs::write(object.join("manifest.json"), manifest).unwrap();
        fs::write(object.join("frames.bin"), pack).unwrap();

        let mut owned = test_pane(None);
        owned.disabled = false;
        owned.worker = Some(
            AssetWorker::spawn(
                fixture.0.clone(),
                id,
                Arc::new(polling::Poller::new().unwrap()),
            )
            .unwrap(),
        );
        owned.load = Load::Submit(AssetRequest::Open {
            tag: ASSET_TAG,
            source: 0,
        });
        let load = |owned: &mut Owned| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !matches!(owned.load, Load::Done) {
                assert!(Instant::now() < deadline);
                owned.load();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        load(&mut owned);
        let rate = FrameRate::new(60, 1).unwrap();
        owned.media = OwnedMedia::AnimationTrial {
            intro: "main".into(),
            idle: "main".into(),
            intro_rate: rate,
            idle_rate: rate,
        };
        let region = CellRegion {
            row: 4,
            column: 4,
            width: 20,
            height: 8,
        };
        owned.locate = Box::new(move |_| {
            Ok(OwnedTargets {
                decoration: Some(region),
                badge: None,
                title: None,
            })
        });
        let welcome = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[20;2H";
        let mut received = TerminalObservation::new_tmux(24, 80);
        let mut view = TerminalObservation::new_tmux(24, 80);
        received.advance_unlimited(welcome);
        view.advance_unlimited(welcome);
        owned.committed(welcome);
        owned.select_tier(region).unwrap();
        let animation = owned.animation.as_mut().unwrap();
        animation.playback.presented(owned.began.elapsed()).unwrap();
        animation.current = animation.requested;
        let target = FrameRef {
            source: 0,
            index: 1,
        };
        animation.requested = Some(target);
        let source = animation.frame(target).unwrap();
        owned.request_frame(source);
        load(&mut owned);
        let area = owned.observe_authority(&view).unwrap().0.footprint;
        let surface = owned.tmux.as_mut().unwrap();
        assert!(!surface.can_send_file());
        surface.presented = Some(area);
        surface.last_presented_band = Some(region);
        surface.current_frame = Some(first);
        surface.uploaded_to = surface.snapshot;
        owned.worker = None;
        (owned, view, received)
    }

    #[test]
    fn continuous_safe_batches_allow_one_inline_upload_and_selection() {
        use crate::session::TerminalAttempt;
        use std::collections::VecDeque;
        let (mut owned, mut view, mut received) = inline_animation();
        let surface = owned.tmux.as_ref().unwrap();
        let bytes = owned.frame.as_ref().unwrap().bytes();
        let target = owned.animation.as_ref().unwrap().requested.unwrap();
        let upload = surface
            .encoder
            .prepare_frame(HeaderCheckedPng::new(bytes).unwrap(), Slot::Second, true)
            .unwrap();
        // Normalize the leased image ID to the probe's ten decimal digits.
        assert_eq!(
            upload.bytes().len() + 10 - surface.lease.id().get().to_string().len(),
            263_144
        );
        let select = surface.encoder.select_frame(Slot::Second).unwrap();

        let batch = b"\x1b[20;2Hstatus\x1b[20;2H";
        let mut writer = TerminalWriter::default();
        let mut queue = VecDeque::new();
        let mut wire = Vec::new();
        let mut batches = 0;
        for _ in 0..32 {
            owned.tick(&mut writer, &view, queue.is_empty());
            let writable = writer.needs_write(&queue, owned.admission(&view));
            if owned.can_read_application(queue.is_empty())
                && !owned.defer_application_read(&writer, writable, queue.is_empty())
            {
                received.advance_unlimited(batch);
                owned.app_bytes(batch, &received, &mut writer);
                queue.extend(batch);
            }
            if !writable {
                continue;
            }
            owned.tick(&mut writer, &view, queue.is_empty());
            match writer.write_once(
                &mut queue,
                owned.admission(&view),
                |part| {
                    assert!(part.len() <= CHUNK);
                    wire.extend_from_slice(part);
                    Ok(part.len())
                },
                |part| {
                    assert_eq!(part, batch);
                    view.advance_unlimited(part);
                    owned.committed(part);
                    batches += 1;
                },
            ) {
                TerminalAttempt::Graphics(output::Outcome::Sent(op)) => owned.written(op),
                other => other.result().unwrap(),
            }
            if owned.summary.tmux_frames_submitted != 0 {
                break;
            }
        }
        let surface = owned.tmux.as_ref().unwrap();
        assert_eq!(
            owned.summary.tmux_frames_submitted,
            1,
            "batches={batches}, submissions={}, upload={}",
            surface.sequence,
            upload.bytes().len()
        );
        assert_eq!(surface.sequence, 2);
        assert_eq!(surface.selected, Slot::Second);
        assert_eq!(owned.animation.as_ref().unwrap().current, Some(target));
        assert_eq!(batches, 2);
        assert_eq!(
            wire,
            [batch.as_slice(), upload.bytes(), batch, select.bytes()].concat()
        );
    }

    #[test]
    fn an_unsent_upload_loses_authority_on_damage_or_changed_placement() {
        for damage in [false, true] {
            let (mut owned, mut view, mut received) = inline_animation();
            let mut writer = TerminalWriter::default();
            owned.tick(&mut writer, &view, true);
            let upload = writer.graphics.unstarted().unwrap();
            let area = owned.tmux.as_ref().unwrap().presented.unwrap();
            let batch = if damage {
                format!("\x1b[{};{}Hx\x1b[20;2H", area.row + 1, area.column + 1)
            } else {
                // The new band still contains the image, but centers it elsewhere.
                owned.locate = Box::new(|_| {
                    Ok(OwnedTargets {
                        decoration: Some(CellRegion {
                            row: 4,
                            column: 4,
                            width: 30,
                            height: 8,
                        }),
                        badge: None,
                        title: None,
                    })
                });
                "\x1b[20;2Hstatus\x1b[20;2H".into()
            };
            received.advance_unlimited(batch.as_bytes());
            owned.app_bytes(batch.as_bytes(), &received, &mut writer);
            assert_eq!(owned.hold_application(), damage);
            if !damage {
                assert!(matches!(owned.admission(&view), GraphicsAdmission::Closed));
                assert_eq!(writer.graphics.unstarted(), Some(upload));
                owned.committed(batch.as_bytes());
                view.advance_unlimited(batch.as_bytes());
                owned.tick(&mut writer, &view, true);
            }
            assert_ne!(writer.graphics.unstarted(), Some(upload));
            assert_eq!(owned.summary.tmux_frames_submitted, 0);
        }
    }

    fn exiting_during_upload() -> (Owned, TerminalWriter, Vec<u8>) {
        let mut owned = test_pane(None);
        owned.disabled = false;
        let mut writer = TerminalWriter::default();
        let mut png = PROBE_PNG.to_vec();
        png.resize(750 * 1024, 0);
        let upload = owned
            .tmux
            .as_ref()
            .unwrap()
            .encoder
            .prepare_frame(HeaderCheckedPng::new(&png).unwrap(), Slot::Second, true)
            .unwrap();
        let expected = upload.bytes().to_vec();
        let frame = FrameRef {
            source: 0,
            index: 1,
        };
        owned.tmux_submit(&mut writer, Operation::PrepareFrame(frame), upload);
        assert!(!owned.defer_application_read(&writer, true, true));

        // If there was no readable application output, a transfer could
        // already have started when the child exits and its tail arrives.
        assert!(matches!(
            writer.graphics.write_once(|_| Ok(1), |_| {}),
            output::Outcome::Pending
        ));
        owned.revoke(&mut writer, RevokeReason::ChildExit);
        (owned, writer, expected)
    }

    #[test]
    fn stalled_upload_at_the_drain_deadline_reports_uncertain_cleanup_and_preserves_status() {
        use crate::session::{OUTPUT_DRAIN_LIMIT, SessionExit, TerminalAttempt};
        use std::{collections::VecDeque, os::unix::process::ExitStatusExt, process::ExitStatus};

        let (owned, mut writer, _) = exiting_during_upload();
        let mut tail = VecDeque::from(*b"tail");
        let exit = ExitStatus::from_raw(42 << 8);
        let start = Instant::now();
        let deadline = start + OUTPUT_DRAIN_LIMIT;
        for ms in [0, 1999, 2001] {
            assert!(matches!(
                writer.write_once(
                    &mut tail,
                    GraphicsAdmission::Closed,
                    |_| Err(std::io::ErrorKind::WouldBlock.into()),
                    |_| panic!()
                ),
                TerminalAttempt::Graphics(output::Outcome::Pending)
            ));
            assert!(writer.graphics.is_started());
            assert_eq!(tail, *b"tail");
            let outcome =
                SessionExit::after_drain(exit, false, deadline, start + Duration::from_millis(ms));
            if ms < 2000 {
                assert!(outcome.is_none());
            } else {
                let outcome = outcome.unwrap();
                assert_eq!(outcome.code(), Some(42));
                assert_eq!(
                    outcome.diagnostics(),
                    &[SessionDiagnostic::OutputDrainTimedOut]
                );
            }
        }
        let (warnings, summary) = owned.finish_session(false);
        assert!(warnings.contains(&SessionDiagnostic::GraphicsCleanupUncertain));
        assert_eq!(summary.tmux_frames_submitted, 0);
    }

    #[test]
    fn large_upload_yields_before_start_and_drains_before_exit_output() {
        use crate::session::TerminalAttempt;
        use std::collections::VecDeque;

        let (mut owned, mut writer, expected) = exiting_during_upload();
        let mut tail = VecDeque::from(*b"tail");
        for _ in 0..3 {
            assert!(matches!(
                writer.write_once(
                    &mut tail,
                    GraphicsAdmission::Closed,
                    |_| Err(std::io::ErrorKind::WouldBlock.into()),
                    |_| panic!()
                ),
                TerminalAttempt::Graphics(output::Outcome::Pending)
            ));
        }
        for chunk in expected[1..].chunks(CHUNK) {
            let result = writer.write_once(
                &mut tail,
                GraphicsAdmission::Closed,
                |part| {
                    assert_eq!(part, chunk);
                    Ok(part.len())
                },
                |_| panic!(),
            );
            match result {
                TerminalAttempt::Graphics(output::Outcome::Pending) => {}
                TerminalAttempt::Graphics(output::Outcome::Sent(op)) => {
                    assert!(op.stale);
                    owned.written(op);
                }
                _ => panic!("interleaved or failed upload"),
            }
        }
        assert_eq!(tail, *b"tail");
        assert!(!writer.graphics.has_pending());
        assert!(matches!(
            writer.write_once(
                &mut tail,
                GraphicsAdmission::Closed,
                |part| {
                    assert_eq!(part, b"tail");
                    Ok(part.len())
                },
                |_| {}
            ),
            TerminalAttempt::Application(Ok(()))
        ));
        assert!(tail.is_empty());
    }

    #[test]
    fn losing_file_access_reselects_the_raster_and_requests_inline_bytes() {
        let mut clients = test_clients(10, 20);
        // The original client supported files, the current one does not.
        clients.baseline |= crate::TMUX_LOCAL_FILE_CLIENT;
        let mut owned = test_pane_with_clients(None, clients);
        let manifest = Manifest::parse(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        let spec = manifest.frame(0).unwrap();
        owned.metadata = Some(Metadata::from_test_manifest(
            manifest,
            Some(std::path::Path::new("/frames.bin").into()),
        ));
        let area = CellRegion {
            column: 1,
            row: 1,
            width: 2,
            height: 2,
        };
        let surface = owned.tmux.as_mut().unwrap();
        surface.uploaded_to = surface.snapshot;
        surface.presented = Some(area);
        owned.last_tier_region = Some(area);
        let request = |owned: &mut Owned| {
            owned.request_frame(SourceFrame { source: 0, spec });
            let Load::Submit(AssetRequest::Frame(request)) = owned.load else {
                panic!("expected frame request")
            };
            request.verification
        };
        assert!(matches!(request(&mut owned), FrameVerification::PreferFile));
        assert!(owned.tmux_update_route(&mut TerminalWriter::default(), Instant::now()));
        assert!(owned.tmux.as_ref().unwrap().relayout);
        assert!(owned.last_tier_region.is_none());
        assert!(matches!(request(&mut owned), FrameVerification::Header));
    }

    #[test]
    fn a_badge_read_cannot_bypass_initial_reselection_after_losing_file_access() {
        use crate::session::graphics_allocation::cached_frame;

        let mut clients = test_clients(10, 20);
        clients.baseline |= crate::TMUX_LOCAL_FILE_CLIENT;
        let mut owned = test_pane_with_clients(None, clients);
        owned.disabled = false;
        owned.overlays = super::super::properties::test_overlays();
        let mut index: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        index.clips[0].durations_us.truncate(1);
        index.clips[0].variants[0].frame_blob_indices.truncate(1);
        let manifest = Manifest::parse(&serde_json::to_vec(&index).unwrap()).unwrap();
        let spec = manifest.frame(0).unwrap();
        let path = std::path::Path::new("/frames.bin");
        owned.metadata = Some(Metadata::from_test_manifest(manifest, Some(path.into())));
        owned.media = OwnedMedia::Static {
            clip: "main".into(),
        };
        let region = CellRegion {
            row: 4,
            column: 4,
            width: 20,
            height: 8,
        };
        owned.locate = Box::new(move |_| {
            Ok(OwnedTargets {
                decoration: Some(region),
                badge: None,
                title: None,
            })
        });
        let mut view = TerminalObservation::new_tmux(24, 80);
        let welcome = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[20;2H";
        view.advance_unlimited(welcome);
        owned.committed(welcome);
        let mut writer = TerminalWriter::default();
        let first = owned.select_tier(region).unwrap();
        owned.last_tier_region = Some(region);
        owned.request_frame(first);
        assert!(matches!(
            owned.load,
            Load::Submit(AssetRequest::Frame(FrameRequest {
                verification: FrameVerification::PreferFile,
                ..
            }))
        ));
        assert!(owned.tmux_update_route(&mut writer, Instant::now()));

        // The old worker result arrives after the same-size route change.
        let (_cache, _worker, frame) = cached_frame();
        owned.art_dimensions = Some(frame.dimensions());
        owned.frame = Some(frame.into_test_snapshot(spec, path));
        owned.load = Load::Done;
        let badge = OverlayId::Badge;
        owned.request_overlay(badge, 1, FrameVerification::TransparentOverlay);
        let Load::Submit(request) = owned.load else {
            panic!("expected badge request")
        };
        for pending in [Load::Submit(request), Load::Wait(request)] {
            owned.load = pending;
            owned.tmux_tick(&mut writer, &view, true);
            assert!(!owned.disabled);
            assert!(!writer.graphics.has_pending());
            assert!(
                matches!(owned.load, Load::Submit(r) | Load::Wait(r) if r.tag() == request.tag())
            );
        }
        let (_cache, _worker, badge_frame) = cached_frame();
        owned.complete_overlay(badge.layer(), Some(badge_frame));
        owned.tmux_tick(&mut writer, &view, true);
        let Load::Submit(AssetRequest::Frame(inline)) = owned.load else {
            panic!("expected inline reload");
        };
        assert!(matches!(inline.verification, FrameVerification::Header));
        assert_eq!(inline.spec, spec);
        assert!(owned.frame.is_none());
        assert!(
            owned.overlays[badge.index()]
                .as_ref()
                .unwrap()
                .frame
                .is_some()
        );
        assert!(!owned.disabled && !writer.graphics.has_pending());
    }

    #[test]
    fn returning_client_must_not_receive_an_unsent_selection_before_its_upload() {
        for operation in [Operation::SelectFrame(Slot::Second), Operation::Remove] {
            for started in [false, true] {
                let mut owned = test_pane(None);
                let mut writer = TerminalWriter::default();
                let view = TerminalObservation::new_tmux(24, 80);
                let surface = owned.tmux.as_mut().unwrap();
                let bytes = if operation.is_removal() {
                    Transaction::raw(surface.encoder.delete().unwrap())
                } else {
                    surface.encoder.select_frame(Slot::Second).unwrap()
                };
                // Same geometry and transport, different observing client.
                let next = surface.snapshot + (1 << u32::BITS);
                surface.clients.store(next, Ordering::Release);
                owned.tmux_submit(&mut writer, operation, bytes);
                if started {
                    assert!(matches!(
                        writer.graphics.write_once(|_| Ok(1), |_| {}),
                        output::Outcome::Pending
                    ));
                }
                // Leave the next transaction to a later tick.
                owned.batch.admit(1);
                owned.tmux_tick(&mut writer, &view, false);
                let keep = started || operation.is_removal();
                let surface = owned.tmux.as_ref().unwrap();
                assert_eq!(surface.snapshot, next);
                assert_eq!(surface.staged.is_some(), keep);
                assert_eq!(writer.graphics.has_pending(), keep);
                if started {
                    let output::Outcome::Sent(sent) =
                        writer.graphics.write_once(|s| Ok(s.len()), |_| {})
                    else {
                        panic!("started envelope did not finish")
                    };
                    assert_eq!(sent.stale, !operation.is_removal());
                }
            }
        }
    }

    #[test]
    fn rejected_recovery_does_not_shorten_the_probe_backoff() {
        let (probe, _requests, results) = TmuxBlankProbe::pair();
        let mut owned = test_pane(Some(probe));
        let committed = TerminalObservation::new_tmux(24, 80);
        let status = committed.view().unwrap().status();
        let request = TmuxBlankRequest {
            version: status.observed_bytes,
            rows: 24,
            columns: 80,
            cursor_row: 0,
            cursor_column: 0,
            region: Some(CellRegion {
                row: 8,
                column: 10,
                width: 2,
                height: 2,
            }),
            witness_row: 1,
            witness_column: 0,
            witness: 'X',
            overlay: None,
        };
        owned.locate = Box::new(move |_| {
            Ok(OwnedTargets {
                decoration: request.region,
                badge: None,
                title: None,
            })
        });
        owned.trust.invalidate();
        let deadline = Instant::now() + Duration::from_secs(1);
        let surface = owned.tmux.as_mut().unwrap();
        surface.expect_capture(request, status.epoch);
        surface.blank_retry_after = Some(deadline);
        results
            .send(TmuxBlankResult {
                request,
                default_blank: false,
                overlay: None,
            })
            .unwrap();
        owned.tmux_probe_pane(&committed);
        let surface = owned.tmux.as_ref().unwrap();
        assert_eq!(surface.blank_retry_version, Some(request.version));
        assert!(surface.blank_retry_after >= Some(deadline));
    }

    #[test]
    fn unplaced_uploads_are_deleted_before_untrusted_application_bytes() {
        let area = CellRegion {
            row: 4,
            column: 2,
            width: 3,
            height: 1,
        };
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[10;2H";
        for partial in [false, true] {
            for (batch, withdraw) in [
                (b"\x1b[?1049l".as_slice(), true),
                (b"\x1bPtmux;\x1b\x1b_Ga=T,i=7;img\x1b\x1b\\\x1b\\", true),
                (b"\x1b[10;2Hstatus\x1b[10;2H", false),
            ] {
                let mut owned = test_pane(None);
                owned.disabled = false;
                owned.locate = Box::new(move |_| {
                    Ok(OwnedTargets {
                        decoration: Some(area),
                        badge: None,
                        title: None,
                    })
                });
                let mut writer = TerminalWriter::default();
                let mut view = TerminalObservation::new_tmux(24, 80);
                view.advance_unlimited(startup);
                owned.committed(startup);
                let surface = owned.tmux.as_ref().unwrap();
                let snapshot = surface.snapshot;
                let upload = surface
                    .encoder
                    .upload(area, HeaderCheckedPng::new(PROBE_PNG).unwrap())
                    .unwrap();
                let deletion = surface.encoder.delete().unwrap();
                owned.tmux_submit(&mut writer, Operation::Seed { area, snapshot }, upload);
                if partial {
                    assert!(matches!(
                        writer.graphics.write_once(|_| Ok(1), |_| {}),
                        output::Outcome::Pending
                    ));
                } else {
                    let output::Outcome::Sent(sent) =
                        writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                    else {
                        panic!("upload");
                    };
                    owned.tmux_written(sent);
                }
                let mut received = TerminalObservation::new_tmux(24, 80);
                received.advance_unlimited(startup);
                received.advance_unlimited(batch);
                owned.app_bytes(batch, &received, &mut writer);
                assert_eq!(owned.hold_application(), withdraw, "partial={partial}");
                if partial {
                    let output::Outcome::Sent(sent) =
                        writer.graphics.write_once(|b| Ok(b.len()), |_| {})
                    else {
                        panic!("upload tail");
                    };
                    owned.tmux_written(sent);
                }
                owned.tmux_tick(&mut writer, &view, false);
                assert_eq!(writer.graphics.has_pending(), withdraw);
                if withdraw {
                    let output::Outcome::Sent(sent) = writer.graphics.write_once(
                        |b| {
                            assert_eq!(b, deletion);
                            Ok(b.len())
                        },
                        |_| {},
                    ) else {
                        panic!("exact ID cleanup")
                    };
                    owned.tmux_written(sent);
                    assert!(!owned.has_cleanup());
                }
                assert!(!owned.hold_application());
            }
        }
    }

    #[test]
    fn protected_copy_without_a_live_anchor_never_submits_raw_cells() {
        let mut owned = test_pane(None);
        let surface = owned.tmux.as_mut().unwrap();
        surface.grid = Some(output::GridStamp {
            pane: 7,
            epoch: NonZeroU32::new(1).unwrap(),
        });
        let mut writer = TerminalWriter::default();
        let copy = b"\x1b[?2026h\x1b[3;2Htext\x1b[10;2H\x1b[?2026l";
        assert!(owned.trust.tmux_cursor().is_none());
        owned.tmux_submit(
            &mut writer,
            Operation::Copy,
            Transaction::raw(copy.to_vec()),
        );
        assert!(owned.copy_failed);
        assert!(!writer.graphics.has_pending());
        assert!(!owned.hold_application());
    }

    #[test]
    fn partial_relayout_protects_both_placements_but_leaves_the_gap_free() {
        let old = CellRegion {
            row: 4,
            column: 2,
            width: 3,
            height: 1,
        };
        let area = CellRegion { row: 6, ..old };
        let band = CellRegion { height: 3, ..old };
        for (row, protected) in (5..=7).flat_map(|row| [(row, false), (row, true)]) {
            let mut owned = test_pane(None);
            owned.locate = Box::new(move |_| {
                Ok(OwnedTargets {
                    decoration: Some(band),
                    badge: None,
                    title: None,
                })
            });
            let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[10;2H";
            owned.committed(startup);
            let (anchor, pen) = owned.trust.tmux_cursor().unwrap();
            let surface = owned.tmux.as_mut().unwrap();
            surface.presented = Some(old);
            surface.grid = protected.then_some(output::GridStamp {
                pane: 7,
                epoch: NonZeroU32::new(1).unwrap(),
            });
            let op = Operation::Relayout {
                area,
                band,
                snapshot: surface.snapshot,
                replace_copy: false,
                replace_frame: false,
            };
            let bytes = surface
                .encoder
                .relayout(old, area, None, anchor, pen, None)
                .unwrap();
            let mut writer = TerminalWriter::default();
            owned.tmux_submit(&mut writer, op, Transaction::raw(bytes));
            assert!(matches!(
                writer.graphics.write_once(
                    |part| {
                        if protected {
                            assert!(part.starts_with(b"\x1b[=1;7;1;"));
                            assert!(
                                !part
                                    .windows(output::UPDATE_START.len())
                                    .any(|w| w == output::UPDATE_START)
                            );
                        } else {
                            assert!(part.starts_with(output::UPDATE_START));
                        }
                        Ok(1)
                    },
                    |_| {}
                ),
                output::Outcome::Pending
            ));

            let batch = format!("\x1b[{row};3H\x1b[10;2H");
            let mut received = TerminalObservation::new_tmux(24, 80);
            received.advance_unlimited(startup);
            received.advance_unlimited(batch.as_bytes());
            owned.app_bytes(batch.as_bytes(), &received, &mut writer);
            assert!(writer.graphics.is_started());
            assert_eq!(owned.hold_application(), row != 6);
            assert_eq!(owned.batch.active(), row == 6);
        }
    }

    #[test]
    fn revoked_upload_finishes_its_envelope_without_starting_a_grid() {
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 3,
            height: 1,
        };
        let old = CellRegion { row: 6, ..area };
        let png = HeaderCheckedPng::new(PROBE_PNG).unwrap();
        #[derive(Clone, Copy, Debug)]
        enum Change {
            Denied,
            NewClient,
            Hidden,
        }
        for badge in [true, false] {
            let changes = [Change::Denied, Change::NewClient, Change::Hidden];
            for (partial, change) in [true, false]
                .into_iter()
                .flat_map(|partial| changes.map(|change| (partial, change)))
            {
                let (probe, rx, _results) = TmuxBlankProbe::pair();
                let mut owned = test_pane(Some(probe));
                owned.disabled = false;
                owned.trust.enable_tmux_badge_backup();
                let mut view = TerminalObservation::new_tmux(24, 80);
                let frame =
                    b"\x1b[?1049h\x1b[?1049l\x1b[?1049h\x1b[0m\x1b[2J\x1b[2;3HABC\x1b[20;2H";
                owned.committed(frame);
                view.advance_unlimited(frame);
                let mut writer = TerminalWriter::default();
                assert!(owned.tmux_hold_graphics(&mut writer, view.alternate_entries()));
                let Ok(TmuxObservationRequest::Reentry(verdict)) = rx.try_recv() else {
                    panic!("missing route check")
                };
                let (anchor, pen) = owned.trust.tmux_cursor().unwrap();
                let surface = owned.tmux.as_mut().unwrap();
                let snapshot = surface.snapshot;
                verdict.store(snapshot, Ordering::Release);
                let (operation, bytes, upload, deletion) = if badge {
                    let mut overlay = PaneOverlay::new(ImageIdLease::reserve().unwrap());
                    let encoder = TmuxOutput::new(overlay.lease.as_ref().unwrap().id(), CAPACITY);
                    let backup = owned
                        .trust
                        .tmux_badge_backup(&view.view().unwrap(), area)
                        .unwrap();
                    let bytes = encoder
                        .overlay_initial(area, png, anchor, pen, Some(&backup))
                        .unwrap();
                    overlay.staged = Some(backup);
                    surface.overlays[OverlayId::Badge.index()] = Some(overlay);
                    (
                        Operation::OverlayPresent(OverlayId::Badge, snapshot),
                        bytes,
                        encoder.upload(area, png).unwrap().into_bytes(),
                        encoder.delete().unwrap(),
                    )
                } else {
                    surface.presented = Some(old);
                    let encoder = &surface.encoder;
                    (
                        Operation::Relayout {
                            area,
                            band: area,
                            snapshot,
                            replace_copy: false,
                            replace_frame: true,
                        },
                        encoder
                            .relayout(old, area, Some(png), anchor, pen, None)
                            .unwrap(),
                        encoder.upload(area, png).unwrap().into_bytes(),
                        encoder.delete().unwrap(),
                    )
                };
                owned.tmux_submit(&mut writer, operation, Transaction::raw(bytes));
                let mut sent = Vec::new();
                assert!(matches!(
                    writer.graphics.write_once(
                        |part| Ok(if partial { 1 } else { part.len() }),
                        |part| sent.extend_from_slice(part)
                    ),
                    output::Outcome::Pending
                ));
                let clients = &owned.tmux.as_ref().unwrap().clients;
                match change {
                    Change::Denied => verdict.store(0, Ordering::Release),
                    Change::NewClient => {
                        let next = snapshot + (1 << u32::BITS);
                        verdict.store(next, Ordering::Release);
                        clients.store(next, Ordering::Release);
                    }
                    Change::Hidden => clients.store(TMUX_HIDDEN_SNAPSHOT, Ordering::Release),
                }
                owned.tmux_tick(&mut writer, &view, true);
                if partial {
                    let output::Outcome::Sent(op) = writer
                        .graphics
                        .write_once(|part| Ok(part.len()), |part| sent.extend_from_slice(part))
                    else {
                        panic!("upload did not stop at the grid for {change:?}")
                    };
                    owned.tmux_written(op);
                    owned.tmux_tick(&mut writer, &view, true);
                }
                assert_eq!(sent, upload);
                assert_eq!(owned.summary.tmux_placements_submitted, 0);
                assert_eq!(owned.summary.tmux_badge_placements_submitted, 0);
                assert!(writer.graphics.is_removal());
                let output::Outcome::Sent(op) = writer.graphics.write_once(
                    |part| {
                        if badge {
                            assert_eq!(part, deletion, "never restore cells that were not touched");
                        } else {
                            assert!(part.ends_with(&deletion));
                        }
                        Ok(part.len())
                    },
                    |_| {},
                ) else {
                    panic!("missing exact image cleanup")
                };
                owned.tmux_written(op);
                assert!(!owned.has_cleanup());
            }
        }
    }

    #[test]
    fn resize_at_end_of_upload_does_not_require_a_spare_writable_event() {
        let mut owned = test_pane(None);
        let mut writer = TerminalWriter::default();
        let mut view = TerminalObservation::new_tmux(24, 80);
        view.advance_unlimited(b"\x1b[?2026l");
        let area = CellRegion {
            row: 4,
            column: 5,
            width: 4,
            height: 3,
        };
        let surface = owned.tmux.as_mut().unwrap();
        surface.presented = Some(area);
        let snapshot = surface.snapshot;
        let delete = surface.encoder.delete().unwrap();
        let bytes = surface
            .encoder
            .relayout(
                CellRegion { width: 2, ..area },
                area,
                None,
                Anchor { row: 0, column: 0 },
                Rendition::default(),
                None,
            )
            .unwrap();
        owned.tmux_submit(
            &mut writer,
            Operation::Relayout {
                area,
                band: area,
                snapshot,
                replace_copy: false,
                replace_frame: false,
            },
            Transaction::raw(bytes),
        );
        assert!(matches!(
            writer.graphics.write_once(|b| Ok(b.len()), |_| {}),
            output::Outcome::Pending
        ));
        owned.revoke(&mut writer, RevokeReason::Suspend);
        owned.tick(&mut writer, &view, true);
        assert!(
            !writer.graphics.is_started(),
            "there are no remaining upload bytes"
        );
        assert!(writer.graphics.is_removal());
        let output::Outcome::Sent(sent) = writer.graphics.write_once(
            |b| {
                assert_eq!(b, delete);
                Ok(b.len())
            },
            |_| {},
        ) else {
            panic!()
        };
        owned.written(sent);
        assert!(!owned.has_cleanup());
        assert_eq!(owned.summary.tmux_placements_submitted, 0);
    }

    #[test]
    fn resize_finishes_frame_uploads_and_discards_unsent_relayout_edits() {
        let old = CellRegion {
            row: 8,
            column: 10,
            width: 2,
            height: 2,
        };
        let area = CellRegion {
            row: 12,
            column: 18,
            width: 4,
            height: 3,
        };
        let png = HeaderCheckedPng::new(include_bytes!(
            "../../../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap();
        for relayout in [false, true] {
            for from_end in [0, 1, 8] {
                if !relayout && from_end == 0 {
                    continue; // No pending transaction after the last image byte.
                }
                let mut owned = test_pane(None);
                let mut writer = TerminalWriter::default();
                let surface = owned.tmux.as_mut().unwrap();
                surface.presented = Some(old);
                let (operation, bytes, upload) = if relayout {
                    let operation = Operation::Relayout {
                        area,
                        band: area,
                        snapshot: surface.snapshot,
                        replace_copy: false,
                        replace_frame: true,
                    };
                    let bytes = surface
                        .encoder
                        .relayout(
                            old,
                            area,
                            Some(png),
                            Anchor { row: 0, column: 0 },
                            Rendition::default(),
                            None,
                        )
                        .unwrap();
                    (
                        operation,
                        Transaction::raw(bytes),
                        surface.encoder.upload(area, png).unwrap().into_bytes(),
                    )
                } else {
                    let op = Operation::PrepareFrame(FrameRef {
                        source: 0,
                        index: 1,
                    });
                    let frame = surface
                        .encoder
                        .prepare_frame(png, Slot::Second, true)
                        .unwrap();
                    let upload = frame.bytes().to_vec();
                    (op, frame, upload)
                };
                let split = upload.len() - from_end;
                assert!(bytes.bytes().starts_with(&upload));
                owned.tmux_submit(&mut writer, operation, bytes);
                assert!(matches!(
                    writer.graphics.write_once(|_| Ok(split), |_| {}),
                    output::Outcome::Pending
                ));
                owned.revoke(&mut writer, RevokeReason::ResizeSignal);
                let mut rest = Vec::new();
                let output::Outcome::Sent(sent) = writer.graphics.write_once(
                    |bytes| Ok(bytes.len()),
                    |bytes| rest.extend_from_slice(bytes),
                ) else {
                    panic!("completed upload");
                };
                assert!(sent.stale);
                assert_eq!(rest, upload[split..]);
                owned.tmux_written(sent);
                assert_eq!(owned.summary.tmux_placements_submitted, 0);
                assert!(owned.tmux.as_ref().unwrap().withdraw);
            }
        }
    }

    #[test]
    fn lost_geometry_during_shutdown_cancels_partial_erase_but_deletes_the_image() {
        let mut owned = test_pane(None);
        let mut writer = TerminalWriter::default();
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 2,
            height: 1,
        };
        let surface = owned.tmux.as_mut().unwrap();
        surface.presented = Some(area);
        let mut erase = surface
            .encoder
            .erase(
                area,
                Anchor {
                    row: 14,
                    column: 20,
                },
                Rendition::default(),
            )
            .unwrap();
        let split = erase.iter().position(|&b| b == b'X').unwrap();
        let delete = surface.encoder.delete().unwrap();
        erase.extend(&delete);
        owned.tmux_submit(&mut writer, Operation::Remove, Transaction::raw(erase));
        owned.disabled = true;
        assert!(matches!(
            writer.graphics.write_once(|_| Ok(split), |_| {}),
            output::Outcome::Pending
        ));
        // A failed geometry lookup before the next write revokes even if
        // SIGWINCH has not yet reached the session.
        let terminal = std::fs::File::open("/dev/null").unwrap();
        owned.refresh_geometry(&terminal, &mut writer);
        assert!(owned.tmux.as_ref().unwrap().geometry_lost);
        owned.revoke(&mut writer, RevokeReason::ResizeSignal);
        let output::Outcome::Sent(sent) = writer.graphics.write_once(
            |bytes| {
                let grid = bytes.strip_suffix(delete.as_slice()).unwrap();
                assert_eq!(grid, b"\x18\x1b[49m\x1b[15;21H\x1b[?2026l");
                Ok(bytes.len())
            },
            |_| {},
        ) else {
            panic!("image deletion");
        };
        owned.tmux_written(sent);
        let surface = owned.tmux.as_ref().unwrap();
        assert!(!surface.has_cleanup());
        assert!(surface.cleanup_unproven());
        let (warnings, _) = owned.finish_session(true);
        assert!(warnings.contains(&SessionDiagnostic::GraphicsCleanupUncertain));
    }

    #[test]
    fn a_grid_finishing_after_a_transport_change_preserves_tier_reselection() {
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 3,
            height: 1,
        };
        for initial in [true, false] {
            for file in [true, false] {
                let mut owned = test_pane(None);
                owned.disabled = false;
                owned.last_tier_region = Some(area);
                let surface = owned.tmux.as_mut().unwrap();
                if file {
                    surface.snapshot |= crate::TMUX_LOCAL_FILE_CLIENT;
                }
                let snapshot = surface.snapshot;
                surface.uploaded_to = snapshot;
                let next = (snapshot ^ crate::TMUX_LOCAL_FILE_CLIENT) + (1 << u32::BITS);
                surface.clients.store(next, Ordering::Release);
                surface.staged = Some(if initial {
                    surface.seeded = Some(area);
                    Operation::Initial { area, band: area }
                } else {
                    surface.presented = Some(area);
                    Operation::Relayout {
                        area,
                        band: area,
                        snapshot,
                        replace_copy: false,
                        replace_frame: true,
                    }
                });
                let token = RequestToken {
                    generation: TMUX_GENERATION,
                    sequence: surface.sequence,
                };
                // The first grid byte has already gone out. Finish the grid
                // and reevaluate the tier before attempting a replay.
                assert!(owned.tmux_update_route(&mut TerminalWriter::default(), Instant::now()));
                owned.tmux_written(output::Operation { token, stale: true });
                let surface = owned.tmux.as_ref().unwrap();
                assert_eq!(surface.snapshot, next);
                assert_eq!(surface.uploaded_to, snapshot);
                assert_eq!(owned.last_tier_region, None);
                assert!(surface.relayout, "initial={initial}, file={file}");
            }
        }
    }

    #[test]
    fn a_withdrawn_static_image_can_be_loaded_again_in_the_same_band() {
        let mut owned = test_pane(None);
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 3,
            height: 1,
        };
        owned.last_tier_region = Some(area);
        let surface = owned.tmux.as_mut().unwrap();
        surface.presented = Some(area);
        surface.staged = Some(Operation::Remove);
        let token = RequestToken {
            generation: TMUX_GENERATION,
            sequence: surface.sequence,
        };
        owned.tmux_written(output::Operation {
            token,
            stale: false,
        });
        assert!(owned.frame.is_some() || owned.last_tier_region.is_none());
    }

    #[test]
    fn relayout_that_only_fits_as_a_fresh_upload_releases_the_old_grid() {
        let mut owned = test_pane(None);
        let mut index: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        let length = super::super::properties::largest_inline_frame(Transport::Tmux) as u64;
        index.blobs.truncate(1);
        index.blobs[0].length = length;
        index.pack.bytes = length;
        index.clips[0].durations_us.truncate(1);
        index.clips[0].variants[0].frame_blob_indices.truncate(1);
        owned.metadata = Some(Metadata::from_test_manifest(
            Manifest::parse(&serde_json::to_vec(&index).unwrap()).unwrap(),
            None,
        ));
        owned.disabled = false;
        owned.media = OwnedMedia::Static {
            clip: "main".into(),
        };
        owned.load = Load::Done;
        let region = CellRegion {
            row: 4,
            column: 4,
            width: 20,
            height: 8,
        };
        owned.locate = Box::new(move |_| {
            Ok(OwnedTargets {
                decoration: Some(region),
                badge: None,
                title: None,
            })
        });
        let mut view = TerminalObservation::new_tmux(24, 80);
        let welcome = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[20;2H";
        view.advance_unlimited(welcome);
        owned.committed(welcome);
        owned.art_dimensions = Some((16, 16));
        let old = CellRegion {
            width: 1,
            height: 1,
            ..region
        };
        owned.tmux.as_mut().unwrap().presented = Some(old);
        let mut writer = TerminalWriter::default();
        owned.tick(&mut writer, &view, true);
        assert!(owned.tmux.as_ref().unwrap().withdraw);
        owned.tick(&mut writer, &view, true);
        assert!(matches!(
            owned.tmux.as_ref().unwrap().staged,
            Some(Operation::Remove)
        ));
        let output::Outcome::Sent(op) = writer.graphics.write_once(|b| Ok(b.len()), |_| {}) else {
            panic!("incomplete removal")
        };
        owned.written(op);
        assert!(owned.tmux.as_ref().unwrap().presented.is_none());
        // Observe the next request without reading the synthetic pack.
        owned.worker = None;
        owned.tick(&mut writer, &view, true);
        let Load::Submit(AssetRequest::Frame(request)) = owned.load else {
            panic!("expected fresh upload");
        };
        assert_eq!(request.spec.length, length);
        assert!(!owned.disabled);
    }

    #[test]
    fn relayout_reloads_a_base_frame_after_an_optional_read_fails() {
        use crate::session::graphics_allocation::cached_frame;
        use sha2::{Digest, Sha256};
        use std::{
            fs,
            time::{Duration, Instant},
        };

        let (fixture, _worker, _first_frame) = cached_frame();
        let red = include_bytes!("../../../../../tests/fixtures/graphics/red.png").as_slice();
        let green = include_bytes!("../../../../../tests/fixtures/graphics/green.png").as_slice();
        let template: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        let refs = fixture.0.join("refs");
        let themes = fixture.0.join("themes");
        fs::create_dir(&refs).unwrap();
        fs::create_dir(&themes).unwrap();
        let base_key = "a".repeat(64);
        let action_key = "b".repeat(64);
        let stamp = "c".repeat(64);
        let publish = |key: &str, pngs: [&[u8]; 2], clips: &[&str]| {
            let mut index = template.clone();
            let pack = pngs.concat();
            index["build_key"] = key.into();
            index["pack"]["sha256"] = format!("{:x}", Sha256::digest(&pack)).into();
            for (entry, png) in index["blobs"].as_array_mut().unwrap().iter_mut().zip(pngs) {
                entry["sha256"] = format!("{:x}", Sha256::digest(png)).into();
            }
            index["clips"] = serde_json::Value::Array(
                clips
                    .iter()
                    .map(|name| {
                        let mut clip = template["clips"][0].clone();
                        clip["id"] = (*name).into();
                        if *name == "idle-action-shy" {
                            clip["variants"][0]["frame_blob_indices"] = serde_json::json!([1, 0]);
                        }
                        clip
                    })
                    .collect(),
            );
            let manifest = serde_json::to_vec(&index).unwrap();
            let id = format!("{:x}", Sha256::digest(&manifest));
            let object = fixture.0.join("objects").join(&id);
            fs::create_dir(&object).unwrap();
            fs::File::create(object.join("lease.lock")).unwrap();
            fs::write(object.join("manifest.json"), manifest).unwrap();
            fs::write(object.join("frames.bin"), pack).unwrap();
            fs::write(
                refs.join(format!("{key}.json")),
                serde_json::json!({"artifact_id": id}).to_string(),
            )
            .unwrap();
        };
        publish(&base_key, [red, green], &["intro", "idle"]);
        publish(
            &action_key,
            [green, red],
            &["idle-action", "idle-action-shy"],
        );
        fs::write(
            themes.join("test.json"),
            serde_json::json!({
                "version": 1,
                "source_stamp": stamp,
                "toolchain_fingerprint": stamp,
                "profiles": {"base": base_key, "actions": action_key}
            })
            .to_string(),
        )
        .unwrap();
        let rate = FrameRate::new(60, 1).unwrap();
        let mut owned = Owned::new_tmux(
            OwnedTheme {
                cache: fixture.0.clone(),
                source: AssetSource::Selection {
                    name: "test".into(),
                    source_stamp: stamp,
                    profiles: vec!["base".into(), "actions".into()],
                },
                copy: None,
                badge: None,
                title: None,
                media: OwnedMedia::AnimationTrial {
                    intro: "intro".into(),
                    idle: "idle".into(),
                    intro_rate: rate,
                    idle_rate: rate,
                },
                variants: vec![],
                hero_sizing: OwnedHeroSizing::Contain {
                    reference_variant: "small".into(),
                },
                locate: Box::new(|_| {
                    Ok(OwnedTargets {
                        decoration: Some(CellRegion {
                            row: 1,
                            column: 1,
                            height: 8,
                            width: 20,
                        }),
                        badge: None,
                        title: None,
                    })
                }),
            },
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            test_clients(10, 20),
            ImageIdLease::reserve().unwrap(),
            None,
            None,
            Arc::new(super::super::super::Poller::new().unwrap()),
        );
        let load = |owned: &mut Owned| {
            let until = Instant::now() + Duration::from_secs(5);
            while !matches!(owned.load, Load::Done) {
                assert!(Instant::now() < until);
                owned.load();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        load(&mut owned);
        let region = CellRegion {
            row: 1,
            column: 1,
            height: 8,
            width: 20,
        };
        let initial = owned.select_tier(region).unwrap();
        assert_eq!(initial.source, 0);
        let animation = owned.animation.as_ref().unwrap();
        assert_eq!(animation.idle.len(), 6);
        assert_eq!(
            animation.reference(Phase::Idle, 2).unwrap(),
            FrameRef {
                source: 1,
                index: 0
            }
        );
        assert_ne!(
            animation.reference(Phase::Intro, 0).unwrap(),
            animation.reference(Phase::Idle, 2).unwrap()
        );
        let action = animation
            .frame(animation.reference(Phase::Idle, 2).unwrap())
            .unwrap();
        assert_eq!(action.spec.offset, initial.spec.offset);
        assert_ne!(action.spec.sha256, initial.spec.sha256);

        for (sample, index) in [0, 1, 0, 1, 1, 0].into_iter().enumerate() {
            let expected = FrameRef {
                source: u8::from(sample >= 2),
                index,
            };
            assert_eq!(animation.reference(Phase::Idle, sample), Some(expected));
        }
        assert_eq!(animation.reference(Phase::Idle, 6), None);
        assert_eq!(animation.reference(Phase::Intro, 2), None);

        let wrong_pack = SourceFrame {
            source: action.source,
            spec: initial.spec,
        };
        owned.request_frame(initial);
        load(&mut owned);
        assert_eq!(owned.frame.take().unwrap().bytes(), red);
        owned.request_frame(action);
        load(&mut owned);
        assert_eq!(owned.frame.take().unwrap().bytes(), green);
        let mut committed = TerminalObservation::new_tmux(24, 80);
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[15;2H";
        committed.advance_unlimited(startup);
        owned.committed(startup);
        let (anchor, rendition) = owned.trust.tmux_cursor().unwrap();
        let surface = owned.tmux.as_mut().unwrap();
        surface.presented = Some(region);
        surface.relayout = true;
        owned.last_tier_region = Some(region);
        owned.request_frame(wrong_pack);
        load(&mut owned);
        assert_eq!(
            owned.diagnostics,
            [SessionDiagnostic::IdleActionsUnavailable]
        );
        assert!(!owned.hero_failed);
        assert!(!owned.disabled);
        assert_eq!(owned.animation.as_ref().unwrap().idle.len(), 2);
        assert_eq!(
            owned.animation.as_ref().unwrap().reference(Phase::Idle, 2),
            None
        );
        assert!(owned.frame.is_none());
        let mut writer = TerminalWriter::default();
        // The same band and dimensions must allow a new base request
        // despite the pending relayout already having attempted this tier.
        owned.tmux_relayout(&mut writer, &committed, region, region, anchor, rendition);
        assert!(matches!(
            owned.load,
            Load::Wait(AssetRequest::Frame(FrameRequest { source: 0, .. }))
                | Load::Submit(AssetRequest::Frame(FrameRequest { source: 0, .. }))
        ));
        load(&mut owned);
        assert_eq!(owned.frame.as_ref().unwrap().bytes(), red);
        owned.tmux_relayout(&mut writer, &committed, region, region, anchor, rendition);
        assert!(matches!(
            owned.tmux.as_ref().unwrap().staged,
            Some(Operation::Relayout { .. })
        ));
    }

    #[test]
    fn raster_transport_limit_only_matters_when_display_demands_more_detail() {
        let mut manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        manifest["pack"]["bytes"] = 1_300_164.into();
        manifest["blobs"] = serde_json::json!([
            {"offset":0, "length":82, "sha256":"1".repeat(64), "width":96, "height":108},
            {"offset":82, "length":82, "sha256":"2".repeat(64), "width":960, "height":1080},
            {"offset":164, "length":1300000, "sha256":"3".repeat(64), "width":1440, "height":1620}
        ]);
        manifest["clips"][0]["durations_us"] = serde_json::json!([1_000_000]);
        manifest["clips"][0]["variants"] = serde_json::json!([
            {"id":"small","width":96,"height":108,"frame_blob_indices":[0]},
            {"id":"standard","width":960,"height":1080,"frame_blob_indices":[1]},
            {"id":"retina","width":1440,"height":1620,"frame_blob_indices":[2]}
        ]);
        let metadata = Metadata::from_test_manifest(
            Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap(),
            Some(std::path::Path::new("/tmp/frames").into()),
        );
        let mut owned = Owned::new_tmux(
            OwnedTheme {
                cache: std::env::temp_dir(),
                source: AssetSource::Artifact(metadata.artifact_id().clone()),
                copy: None,
                title: None,
                badge: None,
                media: OwnedMedia::Static {
                    clip: "main".into(),
                },
                variants: vec![],
                hero_sizing: OwnedHeroSizing::Contain {
                    reference_variant: "small".into(),
                },
                locate: Box::new(|_| {
                    Ok(OwnedTargets {
                        decoration: None,
                        badge: None,
                        title: None,
                    })
                }),
            },
            Winsize {
                ws_row: 55,
                ws_col: 122,
                ws_xpixel: 2074,
                ws_ypixel: 2035,
            },
            test_clients(17, 37),
            ImageIdLease::reserve().unwrap(),
            None,
            None,
            Arc::new(super::super::super::Poller::new().unwrap()),
        );
        owned.metadata = Some(metadata);
        let region = CellRegion {
            row: 0,
            column: 0,
            width: 120,
            height: 50,
        };
        let small = CellRegion {
            width: 30,
            height: 10,
            ..region
        };
        assert_eq!(owned.select_tier(small).unwrap().spec.width, 960);
        assert!(!owned.resolution_limited_by_transport);
        assert_eq!(owned.select_tier(region).unwrap().spec.width, 960);
        assert!(owned.resolution_limited_by_transport);
        assert!(
            owned.diagnostics.is_empty(),
            "only report an actual placement"
        );
        for _ in 0..2 {
            let surface = owned.tmux.as_mut().unwrap();
            surface.seeded = Some(region);
            surface.staged = Some(Operation::Initial {
                area: region,
                band: region,
            });
            let sequence = surface.sequence;
            owned.tmux_written(output::Operation {
                token: RequestToken {
                    generation: TMUX_GENERATION,
                    sequence,
                },
                stale: false,
            });
        }
        assert_eq!(
            owned.diagnostics,
            [SessionDiagnostic::HeroResolutionLimitedByTransport]
        );

        owned.tmux.as_mut().unwrap().snapshot |= crate::TMUX_LOCAL_FILE_CLIENT;
        assert_eq!(owned.select_tier(region).unwrap().spec.width, 1440);
        assert!(!owned.resolution_limited_by_transport);
    }

    #[test]
    fn focus_hints_follow_split_reports_without_matching_other_input() {
        let mut prefix = 0;
        assert!(!has_focus_report(&mut prefix, b"text\x1b"));
        assert!(!has_focus_report(&mut prefix, b"["));
        assert!(has_focus_report(&mut prefix, b"I\x1b["));
        assert!(has_focus_report(&mut prefix, b"O"));
        assert!(!has_focus_report(&mut prefix, b"out\x1b[A\x1b[F\x1b[1I"));
    }

    fn title_pane() -> Owned {
        let mut owned = Owned::new_tmux(
            OwnedTheme {
                cache: std::env::temp_dir(),
                source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                copy: None,
                title: Some(OwnedOverlay {
                    clip: "unused".into(),
                    title_columns: Some(4),
                    native_title: Some("Skin".into()),
                }),
                badge: None,
                media: OwnedMedia::Static {
                    clip: "unused".into(),
                },
                variants: vec!["unused".into()],
                hero_sizing: OwnedHeroSizing::Native {
                    allow_integer_upscale: false,
                },
                locate: Box::new(|_| {
                    Ok(OwnedTargets {
                        decoration: None,
                        badge: None,
                        title: Some(CellRegion {
                            row: 1,
                            column: 1,
                            width: 6,
                            height: 1,
                        }),
                    })
                }),
            },
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            test_clients(10, 20),
            ImageIdLease::reserve().unwrap(),
            None,
            None,
            Arc::new(super::super::super::Poller::new().unwrap()),
        );
        owned.load = Load::Done;
        owned
    }

    #[test]
    fn badge_cache_errors_are_distinct_from_a_temporary_shape_mismatch() {
        use crate::assets::manifest::Manifest;
        for (clip, broken) in [("missing", true), ("main", true), ("still", false)] {
            let mut manifest: Manifest = serde_json::from_slice(include_bytes!(
                "../../../../../tests/fixtures/assets/valid.json"
            ))
            .unwrap();
            let mut still = manifest.clips[0].clone();
            still.id = "still".into();
            still.durations_us.truncate(1);
            still.variants[0].frame_blob_indices.truncate(1);
            manifest.clips.push(still);
            let mut owned = test_pane(None);
            owned.metadata = Some(Metadata::from_test_manifest(
                Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap(),
                None,
            ));
            let id = OverlayId::Badge;
            owned.overlays = super::super::properties::test_overlays();
            owned.overlays[id.index()].as_mut().unwrap().config.clip = clip.into();
            owned.tmux.as_mut().unwrap().overlays[id.index()] =
                Some(PaneOverlay::new(ImageIdLease::reserve().unwrap()));
            owned.trust.enable_tmux_badge_backup();
            let mut view = TerminalObservation::new_tmux(24, 80);
            let frame = b"\x1b[?1049h\x1b[0m\x1b[2J\x1b[2;3HABC\x1b[20;2H";
            owned.committed(frame);
            view.advance_unlimited(frame);
            let (anchor, pen) = owned.trust.tmux_cursor().unwrap();
            let mut writer = TerminalWriter::default();
            let area = CellRegion {
                row: 1,
                column: 2,
                width: 3,
                height: 1,
            };
            assert!(!owned.tmux_tick_overlay(
                id,
                &mut writer,
                &view.view().unwrap(),
                Some(area),
                anchor,
                pen
            ));
            assert_eq!(
                owned
                    .diagnostics
                    .contains(&SessionDiagnostic::OverlayUnavailable),
                broken,
                "{clip}"
            );
            assert_eq!(
                owned.summary.badge_failure,
                broken.then_some(OverlayFailure::Cache)
            );
            assert!(!owned.disabled);
            assert!(
                !owned.overlays[OverlayId::Title.index()]
                    .as_ref()
                    .unwrap()
                    .failed
            );
            assert!(!writer.graphics.has_pending());
        }
    }

    #[test]
    fn missing_badge_lease_keeps_title_and_warns_only_for_a_requested_badge() {
        for requested in [true, false] {
            let mut owned = title_pane();
            owned.diagnostics.clear();
            if requested {
                let [badge, _] = super::super::properties::test_overlays();
                owned.overlays[OverlayId::Badge.index()] = badge;
            }
            owned.check_tmux_badge_lease();
            for _ in 0..HISTORY_CAPACITY {
                owned.transition("tmux_placement_submitted", None);
            }
            assert_eq!(
                owned.summary.badge_failure,
                requested.then_some(OverlayFailure::ImageLease)
            );
            assert!(owned.overlays[OverlayId::Badge.index()].is_none());
            assert!(owned.overlays[OverlayId::Title.index()].is_some());
            assert!(
                owned.tmux.as_ref().unwrap().overlays[OverlayId::Title.index()]
                    .as_ref()
                    .unwrap()
                    .lease
                    .is_none()
            );
            assert_eq!(
                owned
                    .diagnostics
                    .contains(&SessionDiagnostic::OverlayUnavailable),
                requested
            );
        }
    }

    #[test]
    fn stopped_pane_only_abandons_unstarted_cleanup_without_replaying_it_on_resume() {
        for (partial, passing) in [(false, 0), (true, 0), (false, 37)] {
            let mut owned = title_pane();
            let mut writer = TerminalWriter::default();
            let mut view = TerminalObservation::new_tmux(24, 80);
            let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
            view.advance_unlimited(startup);
            owned.committed(startup);
            owned.tick(&mut writer, &view, true);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
            else {
                panic!()
            };
            owned.written(sent);
            let surface = owned.tmux.as_mut().unwrap();
            let id = surface.lease.id();
            let delete = surface.encoder.delete().unwrap();
            surface.presented = Some(CellRegion {
                row: 4,
                column: 5,
                width: 4,
                height: 3,
            });
            owned.batch.admit(passing);
            owned.revoke(&mut writer, RevokeReason::Suspend);
            owned.tick(&mut writer, &view, passing == 0);
            assert_eq!(writer.graphics.is_removal(), passing == 0);
            let now = Instant::now();
            assert_eq!(
                owned.tmux_suspend_deadline(now, &mut writer),
                Some(now + REPLY_TIME)
            );
            if partial {
                assert!(matches!(
                    writer.graphics.write_once(|_| Ok(1), |_| {}),
                    output::Outcome::Pending
                ));
            }
            assert_eq!(
                owned.tmux_suspend_deadline(now - REPLY_TIME, &mut writer),
                None
            );
            assert_eq!(owned.has_cleanup(), partial);
            assert_eq!(writer.graphics.has_pending(), partial);
            assert_eq!(owned.batch.remaining(), passing);
            assert_eq!(owned.tmux.as_ref().unwrap().lease.id(), id);
            if partial {
                let output::Outcome::Sent(sent) = writer.graphics.write_once(
                    |b| {
                        assert_eq!(b, &delete[1..]);
                        Ok(b.len())
                    },
                    |_| {},
                ) else {
                    panic!()
                };
                owned.written(sent);
            } else {
                assert!(
                    owned
                        .diagnostics
                        .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
                );
            }
            owned.revoke(&mut writer, RevokeReason::Resume);
            owned.tick(&mut writer, &view, passing == 0);
            assert!(!owned.has_cleanup() && !owned.hold_application());
            assert!(!writer.graphics.has_pending());
            assert_eq!(owned.summary.tmux_removals_submitted, u64::from(partial));
        }
    }

    fn presented_title() -> (Owned, TerminalWriter, TerminalObservation) {
        let mut owned = title_pane();
        let mut writer = TerminalWriter::default();
        let mut view = TerminalObservation::new_tmux(24, 80);
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
        view.advance_unlimited(startup);
        owned.committed(startup);
        owned.tick(&mut writer, &view, true);
        let output::Outcome::Sent(sent) = writer.graphics.write_once(|b| Ok(b.len()), |_| {})
        else {
            panic!("expected a title");
        };
        owned.written(sent);
        (owned, writer, view)
    }

    #[test]
    fn epoch_change_cancels_started_private_title_without_publishing_or_restoring_it() {
        for cut in [1, 2, 3, 12] {
            let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            assert!(layout.publish_grid(7, NonZeroU32::new(1), true));
            let mut owned = title_pane();
            let surface = owned.tmux.as_mut().unwrap();
            surface.grid = layout.grid_stamp();
            surface.blank_probe = Some(probe);
            let mut writer = TerminalWriter::default();
            let mut view = TerminalObservation::new_tmux(24, 80);
            let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
            view.advance_unlimited(startup);
            owned.committed(startup);
            owned.tick(&mut writer, &view, true);
            assert!(matches!(
                writer.graphics.write_once(
                    |bytes| {
                        assert!(bytes.starts_with(b"\x1b[=1;7;1;80;24;1;14;"));
                        assert_eq!(bytes.last(), Some(&b'g'));
                        Ok(cut)
                    },
                    |_| {}
                ),
                output::Outcome::Pending
            ));
            // No size change reached the relay. Old evidence cannot survive
            // a complete resize round trip observed by tmux.
            assert!(layout.publish_grid(7, NonZeroU32::new(3), false));
            owned.tick(&mut writer, &view, true);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(
                |bytes| {
                    assert_eq!(bytes, &b"\x1b[=~"[cut.min(3)..]);
                    Ok(bytes.len())
                },
                |_| {},
            ) else {
                panic!("expected cancelled private update")
            };
            owned.written(sent);
            owned.tick(&mut writer, &view, true);
            assert!(!writer.graphics.has_pending());
            assert!(!owned.hold_application());
            assert_eq!(owned.summary.tmux_title_placements_submitted, 0);
            assert!(!owned.tmux.as_ref().unwrap().cleanup_unproven());
            assert!(owned.trust.tmux_cursor().is_none());
            let redraw = b"\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
            view.advance_unlimited(redraw);
            owned.committed(redraw);
            owned.tick(&mut writer, &view, true);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(
                |bytes| {
                    assert!(bytes.starts_with(b"\x1b[=1;7;3;80;24;1;14;"));
                    Ok(bytes.len())
                },
                |_| {},
            ) else {
                panic!("missing placement after repaint")
            };
            owned.written(sent);
            assert_eq!(owned.summary.tmux_title_placements_submitted, 1);
            owned.revoke(&mut writer, RevokeReason::ChildExit);
            owned.tick(&mut writer, &view, true);
            assert!(matches!(
                writer.graphics.write_once(
                    |bytes| {
                        assert!(bytes.starts_with(b"\x1b[=1;7;3;80;24;1;14;"));
                        assert_eq!(bytes.last(), Some(&b'r'));
                        Ok(bytes.len())
                    },
                    |_| {}
                ),
                output::Outcome::Sent(_)
            ));
        }
    }

    #[test]
    fn an_inflight_startup_resize_requires_a_fresh_capture_of_the_first_paint() {
        for audit_failed in [false, true] {
            let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            assert!(layout.publish_grid(0, NonZeroU32::new(1), true));
            probe.hint_resize();
            let clients = test_clients(10, 20);
            let pending = layout.begin_audit();
            if audit_failed {
                // Startup accepted the baseline, but the observer timed out
                // while the relay was preparing the presenter.
                clients.current.store(0, Ordering::Release);
                assert!(layout.finish_audit(pending));
            }
            let mut owned = test_pane_with_clients(Some(probe), clients);
            let surface = owned.tmux.as_mut().unwrap();
            assert!(layout.publish_grid(0, NonZeroU32::new(2), false));
            surface.clients.store(surface.snapshot, Ordering::Release);
            if !audit_failed {
                assert!(layout.finish_audit(pending));
            }
            assert_eq!(surface.reconcile_grid(), Some(GridChange::RecheckRepaint));
            assert_eq!(surface.grid, layout.grid_stamp());
        }
    }

    #[test]
    fn failed_grid_audit_keeps_the_resize_until_the_server_responds() {
        let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
        let layout = probe.track_layout();
        assert!(layout.publish_grid(0, NonZeroU32::new(7), true));
        let mut owned = test_pane(Some(probe));
        let mut size = owned.initial_size;
        size.ws_row += 1;
        owned.resize(size, &mut TerminalWriter::default());
        let surface = owned.tmux.as_mut().unwrap();
        let pending = layout.begin_audit();
        surface.clients.store(0, Ordering::Release);
        assert!(layout.finish_audit(pending));
        assert_eq!(surface.reconcile_grid(), None);
        assert!(layout.publish_grid(0, NonZeroU32::new(8), false));
        surface.clients.store(surface.snapshot, Ordering::Release);
        assert_eq!(surface.reconcile_grid(), None);
        assert_eq!(surface.grid, layout.grid_stamp());

        // The observer can also see a change before SIGWINCH arrives.
        // A matching successful audit must retire that signal, so it
        // cannot hide an unrelated future change.
        assert!(layout.publish_grid(0, NonZeroU32::new(9), false));
        assert_eq!(surface.reconcile_grid(), Some(GridChange::Unobserved));
        surface.note_resize();
        assert_eq!(surface.reconcile_grid(), None);
        assert!(layout.publish_grid(0, NonZeroU32::new(10), false));
        assert_eq!(surface.reconcile_grid(), Some(GridChange::Unobserved));
    }

    #[test]
    fn grid_audit_preserves_a_fresh_resize_repaint_and_rejects_an_unseen_round_trip() {
        let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
        let layout = probe.track_layout();
        assert!(layout.publish_grid(0, NonZeroU32::new(7), true));
        let mut owned = test_pane(Some(probe));
        let mut writer = TerminalWriter::default();
        let mut size = owned.initial_size;
        size.ws_row += 1;
        owned.resize(size, &mut writer);
        let surface = owned.tmux.as_mut().unwrap();
        assert!(surface.grid_pending());
        let pending = layout.begin_audit();
        assert!(layout.publish_grid(0, NonZeroU32::new(8), false));
        assert_eq!(surface.reconcile_grid(), None);
        assert!(surface.grid_pending());
        assert!(layout.finish_audit(pending));
        assert_eq!(surface.reconcile_grid(), None);
        assert!(!surface.grid_pending());
        assert_eq!(surface.grid, layout.grid_stamp());
        assert!(layout.publish_grid(0, NonZeroU32::new(10), false));
        assert!(surface.grid_pending());
        assert_eq!(surface.reconcile_grid(), Some(GridChange::Unobserved));
        assert!(!surface.grid_pending());
        assert_eq!(surface.reconcile_grid(), None);
        assert_eq!(surface.grid, layout.grid_stamp());
    }

    #[test]
    fn incompatible_cell_widths_revoke_grid_edits_until_the_application_repaints() {
        for coalesced in [false, true] {
            let (mut owned, mut writer, mut view) = presented_title();
            let (mut probe, _requests, _results) = TmuxBlankProbe::pair();
            let layout = probe.track_layout();
            let surface = owned.tmux.as_mut().unwrap();
            let clients = Arc::clone(&surface.clients);
            let snapshot = surface.snapshot;
            surface.blank_probe = Some(probe);
            surface.presented = Some(CellRegion {
                row: 5,
                column: 3,
                width: 4,
                height: 3,
            });
            let delete = surface.encoder.delete().unwrap();
            // A queued restore was authorized under the old cell widths.
            owned.tmux_revoke(&mut writer, RevokeReason::ApplicationOutput);
            owned.tick(&mut writer, &view, true);
            assert!(writer.graphics.is_removal());
            layout.publish_widths(false);
            clients.store(0, Ordering::Release);
            if coalesced {
                layout.publish_widths(true);
                clients.store(snapshot, Ordering::Release);
            }
            owned.tick(&mut writer, &view, true);
            let output::Outcome::Sent(sent) = writer.graphics.write_once(
                |bytes| {
                    assert_eq!(bytes, delete, "no text, erase or cursor motion");
                    Ok(bytes.len())
                },
                |_| {},
            ) else {
                panic!("missing exact deletion");
            };
            owned.written(sent);
            if !coalesced {
                layout.publish_widths(true);
                clients.store(snapshot, Ordering::Release);
                owned.tick(&mut writer, &view, true);
                if writer.graphics.is_removal() {
                    let output::Outcome::Sent(sent) = writer.graphics.write_once(
                        |bytes| {
                            assert_eq!(bytes, delete);
                            Ok(bytes.len())
                        },
                        |_| {},
                    ) else {
                        panic!("retry")
                    };
                    owned.written(sent);
                }
            }
            owned.tick(&mut writer, &view, true);
            assert!(!writer.graphics.has_pending());
            assert!(!owned.hold_application());
            assert!(owned.trust.tmux_cursor().is_none());
            assert_eq!(
                owned
                    .diagnostics
                    .iter()
                    .filter(|&&d| d == SessionDiagnostic::TmuxWidthsChanged)
                    .count(),
                1
            );
            let repaint = b"\x1b[0m\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
            view.advance_unlimited(repaint);
            owned.committed(repaint);
            owned.tick(&mut writer, &view, true);
            assert!(
                writer.graphics.has_pending(),
                "the repaint must allow a new title"
            );
        }
    }

    #[test]
    fn title_cleanup_after_resize_requires_a_committed_screen_replacement() {
        for (replacement, uncertain) in [
            (b"".as_slice(), true),
            (b"\x1b[2K", true),
            (b"\x1b[2J", false),
            (b"\x1b[?1049l", false),
        ] {
            let (mut owned, mut writer, view) = presented_title();
            owned.revoke(&mut writer, RevokeReason::ResizeSignal);
            owned.tick(&mut writer, &view, false);
            assert!(!writer.graphics.has_pending());
            assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
            for byte in replacement.chunks(1) {
                owned.committed(byte);
            }
            let (warnings, _) = owned.finish_session(true);
            assert_eq!(
                warnings.contains(&SessionDiagnostic::GraphicsCleanupUncertain),
                uncertain,
                "after {replacement:?}"
            );
        }
    }

    #[test]
    fn losing_title_geometry_still_schedules_image_cleanup_without_an_external_event() {
        for reason in [RevokeReason::Suspend, RevokeReason::ResizeSignal] {
            let (mut owned, mut writer, committed) = presented_title();
            let surface = owned.tmux.as_mut().unwrap();
            let delete = surface.encoder.delete().unwrap();
            surface.seeded = Some(CellRegion {
                row: 4,
                column: 5,
                width: 4,
                height: 3,
            });
            // A stopped child cannot wake us, and a disabled surface drops
            // the client poll on this tick. No application bytes are queued.
            surface.client_wake = Some(Instant::now());
            owned.revoke(&mut writer, reason);
            owned.tick(&mut writer, &committed, true);
            assert!(
                writer.graphics.is_removal(),
                "cleanup must not wait for another poll, deadline {:?}",
                owned.deadline()
            );
            let output::Outcome::Sent(sent) = writer.graphics.write_once(
                |b| {
                    assert_eq!(b, delete);
                    Ok(b.len())
                },
                |_| {},
            ) else {
                panic!("expected only the owned delete")
            };
            owned.written(sent);
            assert!(!owned.has_cleanup());
            assert!(!owned.hold_application());
            assert!(owned.tmux.as_ref().unwrap().cleanup_unproven());
        }
    }

    #[test]
    fn lost_geometry_does_not_requeue_the_first_title_on_every_tick() {
        let mut owned = title_pane();
        let mut committed = TerminalObservation::new_tmux(24, 80);
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
        committed.advance_unlimited(startup);
        owned.committed(startup);
        let mut writer = TerminalWriter::default();
        owned.tick(&mut writer, &committed, true);
        assert!(writer.graphics.has_pending());
        let invalid = std::fs::File::open("/dev/null").unwrap();
        owned.refresh_geometry(&invalid, &mut writer);
        assert!(!writer.graphics.has_pending());
        let pty = rustix_openpty::openpty(None, Some(&owned.initial_size)).unwrap();
        let terminal = std::fs::File::from(pty.user);
        let future = Instant::now() + Duration::from_secs(60);
        owned.tmux.as_mut().unwrap().geometry_retry = Some(future);
        owned.retry_geometry(&terminal);
        assert_eq!(owned.tmux.as_ref().unwrap().geometry_retry, Some(future));
        let narrower = Winsize {
            ws_col: 60,
            ..owned.initial_size
        };
        rustix::termios::tcsetwinsize(&terminal, narrower).unwrap();
        for failed in [&invalid, &terminal] {
            let now = Instant::now();
            owned.tmux.as_mut().unwrap().geometry_retry = Some(now);
            owned.retry_geometry(failed);
            assert!(owned.tmux.as_ref().unwrap().geometry_retry >= Some(now + CLIENT_POLL));
        }
        for _ in 0..3 {
            owned.tick(&mut writer, &committed, true);
            assert!(
                !writer.graphics.has_pending(),
                "would subscribe to writable again"
            );
            assert!(!owned.hold_application());
        }
        rustix::termios::tcsetwinsize(&terminal, owned.initial_size).unwrap();
        owned.tmux.as_mut().unwrap().geometry_retry = Some(Instant::now());
        owned.retry_geometry(&terminal);
        owned.tick(&mut writer, &committed, true);
        assert!(
            writer.graphics.has_pending(),
            "confirmed geometry permits redraw"
        );
        owned.refresh_geometry(&invalid, &mut writer);
        assert!(owned.tmux.as_ref().unwrap().geometry_retry.is_some());
        owned.resize(narrower, &mut writer);
        assert!(owned.tmux.as_ref().unwrap().geometry_retry.is_none());
        assert!(owned.trust.tmux_cursor().is_none(), "wait for child redraw");
    }

    #[test]
    fn title_without_decoration_is_restored_before_overlapping_app_output() {
        let mut owned = title_pane();
        let mut committed = TerminalObservation::new_tmux(24, 80);
        let mut received = TerminalObservation::new_tmux(24, 80);
        let startup = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[2;2HClaude\x1b[15;2H";
        committed.advance_unlimited(startup);
        received.advance_unlimited(startup);
        owned.committed(startup);
        assert!(owned.trust.tmux_cursor().is_some(), "fixture cursor");
        let view = committed.view().unwrap();
        let title = (owned.locate)(&view).unwrap().title.unwrap();
        assert!(
            owned
                .trust
                .tmux_backup(&view, title)
                .is_some_and(|b| b.has_proven_backgrounds()),
            "fixture title restore proof"
        );
        let mut writer = TerminalWriter::default();
        owned.tick(&mut writer, &committed, true);
        let mut host = TerminalObservation::new_tmux(24, 80);
        host.advance_unlimited(startup);
        let mut send = |writer: &mut TerminalWriter, text: &str| {
            let output::Outcome::Sent(operation) = writer.graphics.write_once(
                |bytes| {
                    host.advance_unlimited(bytes);
                    Ok(bytes.len())
                },
                |_| {},
            ) else {
                panic!("expected a serialized write for {text}");
            };
            let view = host.view().unwrap();
            let actual: String = (1..7)
                .map(|column| view.cell(1, column).unwrap().text)
                .collect();
            assert_eq!(actual, text);
            operation
        };
        owned.written(send(&mut writer, "Skin  "));
        assert!(owned.tmux.as_ref().unwrap().presented.is_none());
        let keys = std::collections::VecDeque::new();
        assert!(owned.has_cleanup());
        assert!(owned.can_read(&keys, false));
        assert!(
            !owned.can_read(&keys, true),
            "quiet cleanup must leave keys for the shell"
        );

        owned.tmux.as_mut().unwrap().seeded = Some(CellRegion {
            row: 4,
            column: 5,
            width: 4,
            height: 3,
        });
        owned.required_asset_failed(RequestTag {
            sequence: 2,
            ..ASSET_TAG
        });
        assert!(!owned.disabled);
        assert!(owned.hero_failed);
        owned.tick(&mut writer, &committed, true);
        owned.written(send(&mut writer, "Skin  "));
        assert!(owned.tmux.as_ref().unwrap().seeded.is_none());
        owned.tick(&mut writer, &committed, true);
        assert!(!writer.graphics.has_pending());

        let start = b"\x1b[?2026h";
        let end = b"\x1b[7;4Hstatus\x1b[15;2H\x1b[?2026l";
        received.advance_unlimited(start);
        assert!(received.awaiting_batch_end() && owned.may_join_application());
        received.advance_unlimited(end);
        let batch = [start.as_slice(), end.as_slice()].concat();
        let unrelated = batch.as_slice();
        owned.app_bytes(unrelated, &received, &mut writer);
        assert!(!owned.hold_application());
        committed.advance_unlimited(unrelated);
        owned.committed(unrelated);

        let overlaps = b"\x1b[2;2HNative\x1b[15;2H";
        received.advance_unlimited(overlaps);
        owned.app_bytes(overlaps, &received, &mut writer);
        assert!(owned.hold_application());
        owned.tick(&mut writer, &committed, false);
        owned.written(send(&mut writer, "Claude"));
        assert!(!owned.hold_application());
        assert_eq!(owned.batch.remaining(), overlaps.len());
    }
}
