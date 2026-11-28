//! Reply-free presentation in a tmux pane using the session's bounded assets,
//! timeline and serialized output writer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::tmux_output::TmuxOutput;
use super::*;
use crate::TMUX_HIDDEN_SNAPSHOT;
use crate::graphics::{Slot, id_lease::ImageIdLease};

mod badge;
use badge::Badge;

const CLIENT_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
enum Operation {
    Initial { area: CellRegion, snapshot: u64 },
    Frame(Slot),
    Replay(u64),
    Copy,
    BadgePresent(u64),
    BadgeReplay(u64),
    BadgeRemove,
    Remove,
}

impl Operation {
    fn is_removal(self) -> bool {
        matches!(self, Self::Remove | Self::BadgeRemove)
    }
}

pub(super) struct Surface {
    badge: Option<Badge>,
    lease: ImageIdLease,
    encoder: TmuxOutput,
    clients: Arc<AtomicU64>,
    snapshot: u64,
    hidden: bool,
    uploaded_to: u64,
    client_wake: Option<Instant>,
    staged: Option<Operation>,
    sequence: u64,
    pub(super) presented: Option<CellRegion>,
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
            || self.staged.is_some()
            || self
                .badge
                .as_ref()
                .is_some_and(|badge| badge.drawn.is_some())
    }

    pub(super) fn hold_application(&self) -> bool {
        (self.withdraw && self.has_cleanup())
            || self
                .badge
                .as_ref()
                .is_some_and(|badge| badge.waiting_app != 0)
    }

    fn cancel_staged(&mut self) {
        self.staged = None;
        if let Some(badge) = &mut self.badge {
            badge.cancel_staged();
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

fn dimensions(snapshot: u64) -> (u16, u16) {
    (snapshot as u16, (snapshot >> 16) as u16)
}

impl Owned {
    pub(in crate::session) fn new_tmux(
        mut theme: OwnedTheme,
        size: Winsize,
        clients: Arc<AtomicU64>,
        lease: ImageIdLease,
        badge_lease: Option<ImageIdLease>,
        poller: super::super::Arc<super::super::Poller>,
    ) -> Self {
        // D69 authorizes title cover in the dedicated direct window.
        theme.title = None;
        let badge = badge_lease.map(Badge::new);
        if badge.is_none() {
            theme.badge = None;
        }
        let snapshot = clients.load(Ordering::Acquire);
        let cell = dimensions(snapshot);
        let encoder = TmuxOutput::new(lease.id(), CAPACITY);
        let mut owned = Self::new(theme, size, Some(cell), 1, poller);
        owned.trust = OwnedTrust::new_tmux(size.ws_row, size.ws_col);
        if badge.is_some() {
            owned.trust.enable_tmux_badge_backup();
        }
        owned.tmux = Some(Surface {
            badge,
            lease,
            encoder,
            clients,
            snapshot,
            hidden: false,
            uploaded_to: 0,
            client_wake: Some(Instant::now() + CLIENT_POLL),
            staged: None,
            sequence: 0,
            presented: None,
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
            Some(Operation::Initial { area, .. }) if writer.graphics.is_started() => Some(area),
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
            if let Some(badge) = &mut surface.badge
                && !badge.preserved_by(targets.badge, bytes, &self.trust)
            {
                // Main artwork and copy both remain valid. Restore only the
                // badge before committing bytes that touch its original cells.
                badge.waiting_app = bytes.len();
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
            Operation::BadgePresent(_) | Operation::BadgeReplay(_) | Operation::BadgeRemove => {
                surface
                    .badge
                    .as_ref()
                    .expect("badge operation has lease")
                    .lease
                    .id()
            }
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
            Operation::Initial { area, snapshot } => {
                surface.presented = Some(area);
                surface.selected = Slot::First;
                surface.second_exists = false;
                surface.uploaded_to = snapshot;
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
            }
            Operation::BadgePresent(snapshot) => {
                surface.badge.as_mut().unwrap().finish_draw(snapshot);
            }
            Operation::BadgeReplay(snapshot) => {
                surface.badge.as_mut().unwrap().uploaded_to = snapshot;
            }
            Operation::BadgeRemove => {
                let passing = surface.badge.as_mut().unwrap().finish_removal();
                if !surface.withdraw {
                    self.passing_app = passing;
                }
            }
            Operation::Remove => {
                self.copy_drawn = None;
                self.copy_staged = None;
                self.sampled_copy = None;
                self.summary.tmux_removals_submitted += 1;
                surface.presented = None;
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
            if matches!(operation, Operation::Initial { .. }) {
                self.transition("tmux_placement_submitted", None);
            }
        }
        if matches!(operation, Operation::BadgePresent(_)) {
            self.transition("tmux_badge_submitted", None);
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
                surface.withdraw |= surface.has_cleanup();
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
        if let Some(badge) = &mut surface.badge
            && badge.drawn.is_some()
            && (surface.withdraw || self.disabled || badge.waiting_app != 0)
        {
            if committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                let authority = (!surface.geometry_lost && self.trust.tmux_full_pen())
                    .then(|| self.trust.tmux_cursor())
                    .flatten();
                if authority.is_none() {
                    surface.unknown_cells_since = Some(self.trust.tmux_replacement());
                }
                let cleanup = badge.removal(authority).expect("bounded badge removal");
                self.tmux_submit(writer, Operation::BadgeRemove, cleanup);
                return;
            }
            surface.unknown_cells_since = Some(self.trust.tmux_replacement());
            let passing = badge.finish_removal();
            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
            if !self.tmux.as_ref().unwrap().withdraw {
                self.passing_app = passing;
            }
            return;
        }
        if surface.withdraw || self.disabled {
            if let Some(area) = surface.presented {
                if !committed.is_ground()
                    || committed.synchronized_update() != SynchronizedUpdate::Disabled
                {
                    // Cannot insert a reply-free DCS into incomplete application
                    // syntax. Relinquish the overlay and prioritize app output.
                    surface.presented = None;
                    surface.current_frame = None;
                    self.copy_drawn = None;
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    return;
                }
                let mut cleanup = surface
                    .encoder
                    .delete()
                    .expect("bounded exact image deletion");
                if !surface.geometry_lost
                    && let Some((anchor, rendition)) = self.trust.tmux_cursor()
                    && let Ok(mut erase) = surface.encoder.erase(area, anchor, rendition)
                {
                    if let Some(copy) = &self.copy_drawn
                        && let Ok(reset) = surface.encoder.erase(copy.footprint, anchor, rendition)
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
        if surface.presented.is_none()
            && self.frame.is_none()
            && matches!(self.load, Load::Done)
            && self.metadata.is_some()
            && let Ok(authority) = self.authority(committed)
            && let Some(spec) = self.select_tier(authority.region)
        {
            self.request_frame(spec);
            self.load();
            return;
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
            && self.trust.tmux_full_pen()
            && let Some((draw, bytes)) = self.tmux_copy_update(committed, anchor, rendition)
        {
            self.copy_staged = Some(draw);
            self.tmux_submit(writer, Operation::Copy, bytes);
            return;
        }
        if self.tmux.as_ref().unwrap().presented == Some(area)
            && self.tmux_tick_badge(writer, committed, anchor, rendition)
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
                    self.sample_wake = next.map(|delay| now + delay);
                    return;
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
        } else {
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
            // A previously withdrawn timeline resumes only when its current
            // sample has been read and the new placement can be submitted.
            if let Some(animation) = &mut self.animation {
                let _ = animation
                    .playback
                    .resume(PauseReason::TargetAbsent, now - self.began);
            }
            (
                Operation::Initial {
                    area,
                    snapshot: surface.snapshot,
                },
                HeaderCheckedPng::new(frame.bytes())
                    .and_then(|png| surface.encoder.initial(area, png, anchor, rendition)),
            )
        };
        match result {
            Ok(bytes) => self.tmux_submit(writer, op, bytes),
            Err(_) => self.unavailable(),
        }
    }
}
