//! Reply-free presentation in a tmux pane using the session's bounded assets,
//! timeline and serialized output writer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::tmux_output::TmuxOutput;
use super::*;
use crate::TMUX_HIDDEN_SNAPSHOT;
use crate::graphics::{Slot, id_lease::ImageIdLease};

mod overlay;
mod probe;
use overlay::PaneOverlay;
pub use probe::{TmuxBlankProbe, TmuxBlankRequest, TmuxBlankResult, TmuxCapturedCell};

const CLIENT_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
enum Operation {
    Seed { area: CellRegion, snapshot: u64 },
    Initial(CellRegion),
    Frame(Slot),
    Replay(u64),
    Copy,
    OverlayPresent(OverlayId, u64),
    OverlayReplay(OverlayId, u64),
    OverlayRemove(OverlayId),
    Remove,
}

impl Operation {
    fn is_removal(self) -> bool {
        matches!(self, Self::Remove | Self::OverlayRemove(_))
    }
}

pub(super) struct Surface {
    overlays: [Option<PaneOverlay>; 2],
    lease: ImageIdLease,
    encoder: TmuxOutput,
    clients: Arc<AtomicU64>,
    snapshot: u64,
    hidden: bool,
    uploaded_to: u64,
    client_wake: Option<Instant>,
    blank_probe: Option<TmuxBlankProbe>,
    blank_pending: Option<(TmuxBlankRequest, u64, u64)>,
    blank_last_version: Option<u64>,
    blank_attempts: u8,
    staged: Option<Operation>,
    sequence: u64,
    pub(super) presented: Option<CellRegion>,
    seeded: Option<CellRegion>,
    selected: Slot,
    second_exists: bool,
    current_frame: Option<BudgetedFrame>,
    pub(super) withdraw: bool,
    geometry_lost: bool,
    unknown_cells_since: Option<u64>,
    pub(super) recover_after_resize: bool,
}

impl Surface {
    pub(super) fn has_cleanup(&self) -> bool {
        self.presented.is_some()
            || self.seeded.is_some()
            || self.staged.is_some()
            || self
                .overlays
                .iter()
                .flatten()
                .any(|overlay| overlay.drawn.is_some())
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

    pub(super) fn cleanup_unproven(&self) -> bool {
        self.unknown_cells_since.is_some()
    }

    pub(super) fn recheck_cleanup(&mut self, replacement: u64) {
        if self
            .unknown_cells_since
            .is_some_and(|start| replacement != start)
        {
            self.unknown_cells_since = None;
        }
    }

    pub(super) fn admission(&self) -> GraphicsAdmission {
        match self.staged {
            Some(operation) if operation.is_removal() => GraphicsAdmission::RemovalOnly,
            Some(_) if !self.withdraw => GraphicsAdmission::Open,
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
    decoration: CellRegion,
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
    (area.row.checked_add(area.height)? <= decoration.row
        && u32::from(area.height) * u32::from(area.width) <= 128)
        .then_some(area)
}

fn dimensions(snapshot: u64) -> (u16, u16) {
    (snapshot as u16, (snapshot >> 16) as u16)
}

impl Owned {
    pub(in crate::session) fn new_tmux(
        mut theme: OwnedTheme,
        size: Winsize,
        clients: Arc<AtomicU64>,
        lease: ImageIdLease,
        overlay_leases: [Option<ImageIdLease>; 2],
        blank_probe: Option<TmuxBlankProbe>,
        poller: super::super::Arc<super::super::Poller>,
    ) -> Self {
        let overlays = overlay_leases.map(|lease| lease.map(PaneOverlay::new));
        if overlays[OverlayId::Badge.index()].is_none() {
            theme.badge = None;
        }
        if overlays[OverlayId::Title.index()].is_none() {
            theme.title = None;
        }
        let snapshot = clients.load(Ordering::Acquire);
        let cell = dimensions(snapshot);
        let encoder = TmuxOutput::new(lease.id(), CAPACITY);
        if let Some(probe) = &blank_probe {
            probe.bind(&poller);
        }
        let mut owned = Self::new(theme, size, Some(cell), 1, poller);
        owned.trust = OwnedTrust::new_tmux(size.ws_row, size.ws_col);
        if overlays.iter().any(Option::is_some) {
            owned.trust.enable_tmux_badge_backup();
        }
        owned.tmux = Some(Surface {
            overlays,
            lease,
            encoder,
            clients,
            snapshot,
            hidden: false,
            uploaded_to: 0,
            client_wake: Some(Instant::now() + CLIENT_POLL),
            blank_probe,
            blank_pending: None,
            blank_last_version: None,
            blank_attempts: 0,
            staged: None,
            sequence: 0,
            presented: None,
            seeded: None,
            selected: Slot::First,
            second_exists: false,
            current_frame: None,
            withdraw: false,
            geometry_lost: false,
            unknown_cells_since: None,
            recover_after_resize: false,
        });
        owned
    }

    pub(super) fn tmux_app_bytes(
        &mut self,
        bytes: &[u8],
        received: &TerminalObservation,
        writer: &mut TerminalWriter,
    ) {
        let surface = self.tmux.as_mut().unwrap();
        let staged = match surface.staged {
            Some(Operation::Initial(area)) if writer.graphics.is_started() => Some(area),
            _ => None,
        };
        if !surface.staged.is_some_and(Operation::is_removal)
            && matches!(
                writer.graphics.revoke(2),
                output::Revocation::Cancelled { .. }
            )
        {
            surface.cancel_staged();
            self.copy_staged = None;
            self.sampled_copy = None;
        }
        if surface.presented.is_none() && staged.is_none() {
            // A pending resource upload changes no application cells. Let
            // app output advance; placement gets a new proof on its next tick.
            return;
        }
        if !surface.withdraw
            && let Some(area) = surface.presented.or(staged)
            && let Some(view) = received.view()
            && let Ok(targets) = (self.locate)(&view)
            && region_contains(targets.decoration, area)
            && self.trust.preserves_tmux(area, bytes)
            && self.copy_drawn.iter().chain(&self.copy_staged).all(|draw| {
                region_contains(targets.decoration, draw.footprint)
                    && self.trust.preserves_tmux(draw.footprint, bytes)
            })
        {
            // Main artwork and copy remain valid. Restore overlays which
            // lose their target before committing the next application batch.
            for (overlay, target) in surface
                .overlays
                .iter_mut()
                .zip([targets.badge, targets.title])
            {
                if let Some(overlay) = overlay
                    && !overlay.preserved_by(target, bytes, &self.trust)
                {
                    overlay.waiting_app = bytes.len();
                }
            }
            if surface.overlays_hold_application() {
                return;
            }
            self.passing_app = bytes.len();
            self.summary.preserved_output_batches += 1;
            return;
        }
        self.tmux_revoke(writer, RevokeReason::ApplicationOutput);
    }

    pub(super) fn tmux_revoke(&mut self, writer: &mut TerminalWriter, reason: RevokeReason) {
        let surface = self.tmux.as_mut().unwrap();
        if matches!(
            reason,
            RevokeReason::ResizeSignal
                | RevokeReason::GeometryChanged
                | RevokeReason::Suspend
                | RevokeReason::Resume
        ) {
            surface.geometry_lost = true;
            if surface.staged.is_some_and(Operation::is_removal)
                && matches!(
                    writer.graphics.revoke(2),
                    output::Revocation::Cancelled { .. }
                )
            {
                surface.cancel_staged();
            }
        }
        if !surface.staged.is_some_and(Operation::is_removal)
            && matches!(
                writer.graphics.revoke(2),
                output::Revocation::Cancelled { .. }
            )
        {
            surface.cancel_staged();
            self.copy_staged = None;
            self.sampled_copy = None;
        }
        if !matches!(
            reason,
            RevokeReason::ApplicationOutput
                | RevokeReason::ResizeSignal
                | RevokeReason::GeometryChanged
        ) {
            self.disabled = true;
        }
        if surface.has_cleanup() {
            self.summary.revoke_reason.get_or_insert(reason.label());
            surface.withdraw = true;
            self.pause_animation(PauseReason::TargetAbsent);
        }
    }

    fn tmux_submit(&mut self, writer: &mut TerminalWriter, operation: Operation, bytes: Vec<u8>) {
        let surface = self.tmux.as_mut().unwrap();
        let Some(sequence) = surface.sequence.checked_add(1) else {
            self.unavailable();
            return;
        };
        let image = match operation {
            Operation::OverlayPresent(id, _)
            | Operation::OverlayReplay(id, _)
            | Operation::OverlayRemove(id) => surface.overlays[id.index()]
                .as_ref()
                .expect("overlay operation has lease")
                .lease
                .id(),
            _ => surface.lease.id(),
        };
        let request = EncodedRequest::quiet(bytes, image, operation.is_removal());
        if writer
            .graphics
            .submit(
                request,
                RequestToken {
                    generation: 2,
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
                generation: 2,
                sequence: surface.sequence
            }
        );
        let operation = surface.staged.take().expect("complete pane transaction");
        let mut presented = false;
        match operation {
            Operation::Seed { area, snapshot } => {
                surface.seeded = Some(area);
                surface.selected = Slot::First;
                surface.second_exists = false;
                surface.uploaded_to = snapshot;
            }
            Operation::Initial(area) => {
                debug_assert_eq!(surface.seeded, Some(area));
                surface.seeded = None;
                surface.presented = Some(area);
                self.ever_placed = true;
                self.summary.tmux_placements_submitted += 1;
                self.summary.last_hero_cells = Some((area.width, area.height));
                self.summary.last_hero_pixels = self.art_dimensions;
                presented = true;
            }
            Operation::Frame(slot) => {
                surface.selected = slot;
                surface.second_exists = true;
                self.summary.tmux_frames_submitted += 1;
                presented = true;
            }
            Operation::Replay(snapshot) => {
                surface.selected = Slot::First;
                surface.second_exists = false;
                surface.uploaded_to = snapshot;
                self.summary.tmux_replays_submitted += 1;
            }
            Operation::Copy => {
                self.copy_drawn = self.copy_staged.take();
                self.summary.tmux_copy_updates_submitted += 1;
            }
            Operation::OverlayPresent(id, snapshot) => {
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
                let passing = surface.overlays[id.index()]
                    .as_mut()
                    .unwrap()
                    .finish_removal();
                if !surface.withdraw && !surface.overlays_hold_application() {
                    self.passing_app = passing;
                }
            }
            Operation::Remove => {
                self.copy_drawn = None;
                self.copy_staged = None;
                self.sampled_copy = None;
                self.summary.tmux_removals_submitted += 1;
                surface.presented = None;
                surface.seeded = None;
                surface.withdraw = false;
                surface.geometry_lost = false;
                surface.current_frame = None;
            }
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
            if matches!(operation, Operation::Initial(_)) {
                self.transition("tmux_placement_submitted", None);
            }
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
        if let Some((result, (request, route, epoch))) = result {
            surface.blank_pending = None;
            let rejection = if result.request != request || surface.snapshot != route {
                Some("route_or_request_changed")
            } else if let Some(view) = committed.view() {
                let size_matches = view.status().epoch == epoch
                    && (request.rows, request.columns) == (view.rows(), view.columns());
                let targets = (self.locate)(&view).ok();
                if size_matches
                    && let Some(area) = request.current_header(
                        view.status().observed_bytes,
                        targets.and_then(|targets| self.tmux_missing_header(&view, targets)),
                    )
                    && let Some(cells) = &result.overlay
                    && self.trust.adopt_tmux_overlay_capture(&view, area, cells)
                {
                    self.cached_authority.set(None);
                    self.transition("tmux_header_style_observed", None);
                }
                if !self.trust.needs_tmux_blank_probe() {
                    None
                } else if !result.default_blank {
                    Some("pane_capture_rejected")
                } else if !size_matches
                    || !targets.is_some_and(|targets| targets.decoration == request.region)
                {
                    Some("candidate_changed")
                } else if !self.trust.adopt_tmux_blank(&view, request.region) {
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
        if !opening_erase_unproven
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
        if surface.blank_attempts >= 6 {
            self.tmux.as_mut().unwrap().blank_probe = None;
            return;
        }
        let Some(view) = committed.view() else { return };
        let version = view.status().observed_bytes;
        if surface.blank_last_version == Some(version) {
            return;
        }
        let Ok(targets) = (self.locate)(&view) else {
            return;
        };
        let region = targets.decoration;
        let Some(anchor) = self.trust.address(&view, region) else {
            return;
        };
        let overlay = self.tmux_missing_header(&view, targets);
        let need_blank = opening_erase_unproven && self.trust.authorize(&view, region).is_none();
        if !need_blank && overlay.is_none() {
            self.tmux.as_mut().unwrap().blank_last_version = Some(version);
            return;
        }
        let Some((witness_row, witness_column, witness)) = (0..region.row).find_map(|row| {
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
        }) else {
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
            .request
            .try_send(request)
            .is_ok()
        {
            surface.blank_pending = Some((request, surface.snapshot, view.status().epoch));
            surface.blank_last_version = Some(version);
            surface.blank_attempts += 1;
        }
    }

    pub(super) fn tmux_tick(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        empty: bool,
    ) {
        let now = Instant::now();
        let surface = self.tmux.as_mut().unwrap();
        if surface.client_wake.is_some_and(|wake| now >= wake) {
            surface.client_wake = (!self.disabled).then_some(now + CLIENT_POLL);
            let observed = surface.clients.load(Ordering::Acquire);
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
            if was_hidden && !surface.hidden {
                // allow-passthrough on may have dropped an in-flight upload
                // while the pane was hidden. Reestablish the current pixels.
                surface.uploaded_to = 0;
            }
            let snapshot = if surface.hidden {
                surface.snapshot
            } else {
                observed
            };
            if dimensions(snapshot) != dimensions(surface.snapshot) {
                if snapshot != 0 {
                    (self.width_px_per_cell, self.height_px_per_cell) = dimensions(snapshot);
                    self.cached_authority.set(None);
                    surface.recover_after_resize = true;
                }
                if !surface.withdraw && surface.has_cleanup() {
                    surface.withdraw = true;
                    if let Some(animation) = &mut self.animation {
                        let _ = animation
                            .playback
                            .pause(PauseReason::TargetAbsent, now - self.began);
                    }
                    self.sampled_copy = None;
                }
                if !surface.staged.is_some_and(Operation::is_removal)
                    && matches!(
                        writer.graphics.revoke(2),
                        output::Revocation::Cancelled { .. }
                    )
                {
                    surface.cancel_staged();
                    self.copy_staged = None;
                    self.sampled_copy = None;
                }
            }
            if surface.hidden
                && !surface.staged.is_some_and(Operation::is_removal)
                && matches!(
                    writer.graphics.revoke(2),
                    output::Revocation::Cancelled { .. }
                )
            {
                surface.cancel_staged();
                self.copy_staged = None;
                self.sampled_copy = None;
            }
            surface.snapshot = snapshot;
        }
        if self.passing_app != 0 || surface.staged.is_some() {
            return;
        }
        if let Some(id) = OverlayId::ALL.into_iter().find(|id| {
            surface.overlays[id.index()]
                .as_ref()
                .is_some_and(|overlay| {
                    overlay.drawn.is_some()
                        && (surface.withdraw || self.disabled || overlay.waiting_app != 0)
                })
        }) {
            let overlay = surface.overlays[id.index()].as_mut().unwrap();
            if committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                let authority = (!surface.geometry_lost)
                    .then_some(overlay.drawn.as_ref())
                    .flatten()
                    .and_then(|backup| self.trust.tmux_restore_cursor(backup));
                if authority.is_none() {
                    surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                }
                let cleanup = overlay
                    .removal(id, authority)
                    .expect("bounded overlay removal");
                if !cleanup.is_empty() {
                    self.tmux_submit(writer, Operation::OverlayRemove(id), cleanup);
                    return;
                }
            }
            surface.unknown_cells_since = Some(self.trust.tmux_replacement());
            let passing = overlay.finish_removal();
            if !surface.withdraw && !surface.overlays_hold_application() {
                self.passing_app = passing;
            }
            // A native title leaves only cells. A later app full erase or
            // screen switch can still prove their cleanup before session exit.
            // A badge also owns an image that could not be deleted here.
            if id == OverlayId::Badge {
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
            }
            return;
        }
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
                        erase.extend(cleanup);
                        cleanup = erase;
                    } else {
                        // A resize can move grid cells before SIGWINCH reaches us.
                        // Withdraw the image by ID and wait for a child full erase
                        // or screen switch before claiming the grid is restored.
                        surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                    }
                }
                self.tmux_submit(writer, Operation::Remove, cleanup);
                return;
            }
            surface.withdraw = false;
            surface.geometry_lost = false;
            if self.disabled {
                return;
            }
        }
        self.load();
        if self.disabled
            || !empty
            || !committed.is_ground()
            || committed.synchronized_update() != SynchronizedUpdate::Disabled
        {
            return;
        }
        let surface = self.tmux.as_mut().unwrap();
        if surface.snapshot == 0 || surface.hidden {
            return;
        }

        if surface.recover_after_resize && matches!(self.load, Load::Done) {
            surface.recover_after_resize = false;
            self.art_dimensions = None;
            self.cached_authority.set(None);
            self.frame = None;
            self.selected_tier = None;
            self.last_tier_region = None;
        }
        self.tmux_probe_pane(committed);
        let surface = self.tmux.as_ref().unwrap();
        if surface.presented.is_none()
            && matches!(self.load, Load::Done)
            && self.metadata.is_some()
            && let Ok(authority) = self.authority(committed)
            && self.last_tier_region != Some(authority.region)
        {
            // A resize may produce several valid welcome bands before its
            // final redraw. An already loaded frame belongs to the old band
            // and cannot prevent reconsidering a better fitting tier.
            if surface.seeded.is_some() {
                self.tmux_revoke(writer, RevokeReason::ApplicationOutput);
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
        let area = placement.footprint;
        if self.tmux.as_ref().unwrap().presented == Some(area)
            && let Some((draw, bytes)) = self.tmux_copy_update(committed, anchor, rendition)
        {
            self.copy_staged = Some(draw);
            self.tmux_submit(writer, Operation::Copy, bytes);
            return;
        }
        if self.tmux.as_ref().unwrap().presented == Some(area)
            && OverlayId::ALL
                .into_iter()
                .any(|id| self.tmux_tick_overlay(id, writer, committed, anchor, rendition))
        {
            return;
        }
        let surface = self.tmux.as_mut().unwrap();
        let (op, result) = if let Some(old) = surface.presented {
            if old != area {
                self.tmux_revoke(writer, RevokeReason::ApplicationOutput);
                self.sample_wake = Some(now);
                return;
            }
            if surface.uploaded_to != surface.snapshot {
                let Some(frame) = &surface.current_frame else {
                    return;
                };
                let result = HeaderCheckedPng::new(frame.bytes())
                    .and_then(|png| surface.encoder.upload(area, png));
                (Operation::Replay(surface.snapshot), result)
            } else {
                let Some(animation) = &mut self.animation else {
                    return;
                };
                let Some((wanted, phase, next)) = animation.sample(now - self.began) else {
                    return;
                };
                let interval = animation.interval(phase);
                if let Some(at) = select_due(animation.selected_at, interval, now) {
                    self.sample_wake = Some(at);
                    return;
                }
                if !matches!(self.load, Load::Done) {
                    return;
                }
                if animation.current == Some(wanted) {
                    self.frame = None;
                    animation.requested = None;
                    self.sample_wake = next.map(|delay| now + delay);
                    return;
                }
                if animation.requested != Some(wanted) {
                    self.frame = None;
                }
                let Some(frame) = self.frame.as_ref() else {
                    let Some(spec) = animation.metadata.manifest().frame(wanted) else {
                        return;
                    };
                    animation.requested = Some(wanted);
                    self.request_frame(spec);
                    self.load();
                    return;
                };
                let slot = match surface.selected {
                    Slot::First => Slot::Second,
                    Slot::Second => Slot::First,
                };
                let result = HeaderCheckedPng::new(frame.bytes())
                    .and_then(|png| surface.encoder.frame(png, slot, !surface.second_exists));
                (Operation::Frame(slot), result)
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
                Operation::Initial(area),
                surface.encoder.placement(area, anchor, rendition),
            )
        } else {
            if surface.seeded.is_some_and(|seeded| seeded != area) {
                self.tmux_revoke(writer, RevokeReason::ApplicationOutput);
                self.sample_wake = Some(now);
                return;
            }
            if let Some(animation) = &mut self.animation
                && matches!(self.load, Load::Done)
                && let Some((wanted, _, _)) = animation.sample(now - self.began)
                && animation.requested != Some(wanted)
                && let Some(spec) = animation.metadata.manifest().frame(wanted)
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
                HeaderCheckedPng::new(frame.bytes())
                    .and_then(|png| surface.encoder.upload(area, png)),
            )
        };
        match result {
            Ok(bytes) => self.tmux_submit(writer, op, bytes),
            Err(_) => self.unavailable(),
        }
    }
}
