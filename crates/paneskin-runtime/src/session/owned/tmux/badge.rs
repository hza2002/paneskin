//! A tmux badge replaces cells temporarily. Retain their original glyphs and
//! rendition while the adapter target and terminal provenance both agree.

use crate::session::owned_trust::{Backup, Rendition};

use super::*;
use crate::graphics::Error;

const STABLE_FOR: Duration = Duration::from_millis(250);

pub(super) struct Badge {
    pub lease: ImageIdLease,
    encoder: TmuxOutput,
    pub drawn: Option<Backup>,
    pub staged: Option<Backup>,
    pub uploaded_to: u64,
    pub waiting_app: usize,
    candidate: Option<(Backup, Instant)>,
}

impl Badge {
    pub fn new(lease: ImageIdLease) -> Self {
        let encoder = TmuxOutput::new(lease.id(), CAPACITY);
        Self {
            lease,
            encoder,
            drawn: None,
            staged: None,
            uploaded_to: 0,
            waiting_app: 0,
            candidate: None,
        }
    }

    pub fn cancel_staged(&mut self) {
        self.staged = None;
    }

    pub fn finish_draw(&mut self, snapshot: u64) {
        self.drawn = self.staged.take();
        self.uploaded_to = snapshot;
        self.candidate = None;
    }

    pub fn finish_removal(&mut self) -> usize {
        self.drawn = None;
        self.candidate = None;
        std::mem::take(&mut self.waiting_app)
    }

    pub fn removal(&self, authority: Option<(Anchor, Rendition)>) -> Result<Vec<u8>, Error> {
        let mut bytes = match (&self.drawn, authority) {
            (Some(backup), Some((anchor, rendition))) => backup.restore(anchor, rendition),
            _ => Vec::new(),
        };
        bytes.extend(self.encoder.delete()?);
        Ok(bytes)
    }

    pub fn preserved_by(
        &self,
        region: Option<CellRegion>,
        bytes: &[u8],
        trust: &OwnedTrust,
    ) -> bool {
        self.drawn
            .iter()
            .chain(&self.staged)
            .all(|backup| region == Some(backup.area) && trust.preserves_tmux(backup.area, bytes))
    }

    fn preview(&mut self, backup: Backup, now: Instant) -> Instant {
        if let Some((previous, ready)) = &self.candidate
            && previous == &backup
        {
            return *ready;
        }
        let ready = now + STABLE_FOR;
        self.candidate = Some((backup, ready));
        ready
    }

    pub fn omit_candidate(&mut self) {
        self.candidate = None;
    }
}

impl Owned {
    pub(super) fn tmux_tick_badge(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        anchor: Anchor,
        rendition: Rendition,
    ) -> bool {
        let index = OverlayId::Badge.index();
        let Some(overlay) = self.overlays[index]
            .as_ref()
            .filter(|overlay| !overlay.failed)
        else {
            return false;
        };
        let Some(surface) = &mut self.tmux else {
            return false;
        };
        let Some(badge) = &mut surface.badge else {
            return false;
        };
        if let Some(drawn) = &badge.drawn {
            if badge.uploaded_to == surface.snapshot {
                return false;
            }
            let snapshot = surface.snapshot;
            let result = overlay
                .frame
                .as_ref()
                .ok_or(Error::InvalidState)
                .and_then(|frame| {
                    badge
                        .encoder
                        .upload(drawn.area, HeaderCheckedPng::new(frame.bytes())?)
                });
            match result {
                Ok(bytes) => {
                    self.tmux_submit(writer, Operation::BadgeReplay(snapshot), bytes);
                    return true;
                }
                Err(_) => return false,
            }
        }
        let backup = self
            .authority(committed)
            .ok()
            .and_then(|authority| authority.overlay_areas[index])
            .and_then(|area| self.trust.tmux_backup(&committed.view()?, area))
            .filter(|backup| backup.has_default_background());
        let badge = self.tmux.as_mut().unwrap().badge.as_mut().unwrap();
        let Some(backup) = backup else {
            badge.omit_candidate();
            return false;
        };
        let area = backup.area;
        let now = Instant::now();
        let ready = badge.preview(backup, now);
        if ready > now {
            self.overlay_wake = Some(ready);
            return false;
        }
        if !matches!(self.load, Load::Done) {
            return false;
        }
        let Some(manifest) = self.metadata.as_ref().map(|metadata| metadata.manifest()) else {
            return false;
        };
        let Some(selected) = manifest.clip(&overlay.config.clip).and_then(|clip| {
            super::super::overlay::select_variant(
                clip,
                area,
                (self.width_px_per_cell, self.height_px_per_cell),
            )
        }) else {
            return false;
        };
        if overlay.frame.is_none() || overlay.requested != Some(selected) {
            let Some(spec) = manifest.frame(selected) else {
                return false;
            };
            let overlay = self.overlays[index].as_mut().unwrap();
            overlay.frame = None;
            overlay.requested = Some(selected);
            self.load = Load::Submit(AssetRequest::Frame(FrameRequest {
                verification: crate::assets::worker::FrameVerification::TransparentOverlay,
                tag: RequestTag {
                    layer: OverlayId::Badge.layer(),
                    generation: ASSET_TAG.generation,
                    sequence: 1,
                },
                source: 0,
                spec,
            }));
            self.load();
            return false;
        }
        let result = HeaderCheckedPng::new(overlay.frame.as_ref().unwrap().bytes())
            .and_then(|png| badge.encoder.badge_initial(area, png, anchor, rendition));
        let Ok(bytes) = result else {
            self.overlays[index].as_mut().unwrap().failed = true;
            return false;
        };
        badge.staged = badge.candidate.take().map(|(backup, _)| backup);
        let snapshot = self.tmux.as_ref().unwrap().snapshot;
        self.tmux_submit(writer, Operation::BadgePresent(snapshot), bytes);
        true
    }
}
