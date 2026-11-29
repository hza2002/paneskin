//! A pane overlay replaces cells temporarily. Retain their original glyphs and
//! rendition while the adapter target and terminal provenance both agree.

use crate::session::owned_trust::{Backup, Rendition};

use super::*;
use crate::graphics::Error;

const STABLE_FOR: Duration = Duration::from_millis(250);

pub(super) struct PaneOverlay {
    pub lease: ImageIdLease,
    encoder: TmuxOutput,
    pub drawn: Option<Backup>,
    pub staged: Option<Backup>,
    pub uploaded_to: u64,
    pub waiting_app: usize,
    last_removal: Option<Instant>,
    retry_after: Option<Instant>,
}

impl PaneOverlay {
    pub fn new(lease: ImageIdLease) -> Self {
        let encoder = TmuxOutput::new(lease.id(), CAPACITY);
        Self {
            lease,
            encoder,
            drawn: None,
            staged: None,
            uploaded_to: 0,
            waiting_app: 0,
            last_removal: None,
            retry_after: None,
        }
    }

    pub fn cancel_staged(&mut self) {
        self.staged = None;
    }

    pub fn finish_draw(&mut self, snapshot: u64) {
        self.drawn = self.staged.take();
        self.uploaded_to = snapshot;
    }

    pub fn reset_contention(&mut self) {
        self.last_removal = None;
        self.retry_after = None;
    }

    pub fn finish_removal(&mut self, id: OverlayId, geometry_lost: bool) -> usize {
        // Only repeated competing image transfers need backoff. A proven
        // native title uses one bounded text write and no image transfer.
        if self.drawn.take().is_some()
            && id == OverlayId::Badge
            && !geometry_lost
            && self.waiting_app != 0
        {
            let now = Instant::now();
            // One clean app repaint (common just after startup) can be
            // re-themed immediately. Back off only from repeated contention.
            self.retry_after = self
                .last_removal
                .filter(|previous| now.duration_since(*previous) < STABLE_FOR)
                .map(|_| now + STABLE_FOR);
            self.last_removal = Some(now);
        }
        std::mem::take(&mut self.waiting_app)
    }

    pub fn removal(
        &self,
        id: OverlayId,
        authority: Option<(Anchor, Rendition)>,
    ) -> Result<Vec<u8>, Error> {
        let mut bytes = match (&self.drawn, authority) {
            (Some(backup), Some((anchor, rendition))) => backup.restore(anchor, rendition),
            _ => Vec::new(),
        };
        if id == OverlayId::Badge {
            bytes.extend(self.encoder.delete()?);
        }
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
            .all(|backup| region == Some(backup.area) && trust.preserves_tmux_backup(backup, bytes))
    }
}

impl Owned {
    pub(super) fn tmux_tick_overlay(
        &mut self,
        id: OverlayId,
        writer: &mut TerminalWriter,
        view: &PredictionView<'_>,
        area: Option<CellRegion>,
        anchor: Anchor,
        rendition: Rendition,
    ) -> bool {
        let index = id.index();
        let Some(overlay) = self.overlays[index]
            .as_ref()
            .filter(|overlay| !overlay.failed)
        else {
            return false;
        };
        let Some(surface) = &mut self.tmux else {
            return false;
        };
        let Some(pane_overlay) = &mut surface.overlays[index] else {
            return false;
        };
        if let Some(drawn) = &pane_overlay.drawn {
            if id == OverlayId::Title
                || area != Some(drawn.area)
                || pane_overlay.uploaded_to == surface.snapshot
            {
                return false;
            }
            let snapshot = surface.snapshot;
            let result = overlay
                .frame
                .as_ref()
                .ok_or(Error::InvalidState)
                .and_then(|frame| {
                    pane_overlay
                        .encoder
                        .upload(drawn.area, HeaderCheckedPng::new(frame.bytes())?)
                });
            match result {
                Ok(bytes) => {
                    self.tmux_submit(writer, Operation::OverlayReplay(id, snapshot), bytes);
                    return true;
                }
                Err(_) => return false,
            }
        }
        if let Some((columns, area)) = overlay.config.title_columns.zip(area)
            && columns > area.width
        {
            self.summary.title_width_rejected = Some((columns, area.width));
            self.record(SessionDiagnostic::TitleDoesNotFit);
            return false;
        }
        let backup = area
            .and_then(|area| {
                if id == OverlayId::Badge {
                    self.trust.tmux_badge_backup(view, area)
                } else {
                    self.trust.tmux_backup(view, area)
                }
            })
            .filter(Backup::has_proven_backgrounds);
        let pane_overlay = self.tmux.as_mut().unwrap().overlays[index]
            .as_mut()
            .unwrap();
        let Some(backup) = backup else {
            return false;
        };
        let area = backup.area;
        if let Some(ready) = pane_overlay.retry_after.filter(|at| *at > Instant::now()) {
            self.overlay_wake = Some(self.overlay_wake.map_or(ready, |prior| prior.min(ready)));
            return false;
        }
        if id == OverlayId::Title {
            let Some(title) = overlay.config.native_title.as_deref() else {
                return false;
            };
            let Ok(bytes) = pane_overlay
                .encoder
                .title(title, &backup, anchor, rendition)
            else {
                return false;
            };
            pane_overlay.staged = Some(backup);
            let snapshot = self.tmux.as_ref().unwrap().snapshot;
            self.tmux_submit(writer, Operation::OverlayPresent(id, snapshot), bytes);
            return true;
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
                    layer: id.layer(),
                    generation: ASSET_TAG.generation,
                    sequence: 1,
                },
                source: 0,
                spec,
            }));
            self.load();
            return false;
        }
        let result =
            HeaderCheckedPng::new(overlay.frame.as_ref().unwrap().bytes()).and_then(|png| {
                pane_overlay
                    .encoder
                    .overlay_initial(area, png, anchor, rendition, Some(&backup))
            });
        let Ok(bytes) = result else {
            self.overlays[index].as_mut().unwrap().failed = true;
            return false;
        };
        pane_overlay.staged = Some(backup);
        let snapshot = self.tmux.as_ref().unwrap().snapshot;
        self.tmux_submit(writer, Operation::OverlayPresent(id, snapshot), bytes);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn resize_withdrawals_do_not_delay_a_proven_native_title() {
        let mut overlay = PaneOverlay::new(ImageIdLease::reserve().unwrap());
        let (trust, model, area) = claude_title_fixture();
        for (id, waiting) in [
            (OverlayId::Badge, 0),
            (OverlayId::Badge, 0),
            (OverlayId::Title, 1),
            (OverlayId::Title, 1),
            (OverlayId::Badge, 1),
            (OverlayId::Badge, 1),
        ] {
            overlay.drawn = Some(trust.tmux_backup(&model.view().unwrap(), area).unwrap());
            overlay.waiting_app = waiting;
            assert_eq!(overlay.finish_removal(id, waiting == 0), waiting);
            if waiting == 0 || id == OverlayId::Title {
                assert!(overlay.retry_after.is_none());
            }
        }
        assert!(overlay.retry_after.is_some());
    }

    use super::*;

    fn claude_title_fixture() -> (OwnedTrust, TerminalObservation, CellRegion) {
        use std::time::Duration;

        use base64::{Engine, engine::general_purpose::STANDARD};
        use serde_json::Value;

        let title = CellRegion {
            row: 1,
            column: 11,
            width: 11,
            height: 1,
        };
        let mut trust = OwnedTrust::new_tmux(58, 160);
        trust.enable_tmux_badge_backup();
        let mut model = TerminalObservation::new_tmux(58, 160);
        // The recording did not select a rendition before drawing the title.
        // This control establishes a known pen at the start of the app stream.
        for bytes in std::iter::once(b"\x1b[0m".to_vec()).chain(
            serde_json::from_str::<Vec<Value>>(include_str!(
                "../../../../../../docs/evidence/owned-preview-2026-11-25/claude-2.1.326-startup.events.json"
            ))
            .unwrap()
            .into_iter()
            .filter(|event| event["kind"] == "output")
            .map(|event| STANDARD.decode(event["base64"].as_str().unwrap()).unwrap()),
        ) {
            trust.advance(&bytes);
            model.advance_with_clock(&bytes, || Duration::ZERO);
        }
        (trust, model, title)
    }

    #[test]
    fn explicit_claude_pen_supports_exact_title_backup() {
        let (trust, model, title) = claude_title_fixture();
        let view = model.view().unwrap();
        assert!(trust.tmux_cursor().is_some());
        assert!(trust.address(&view, title).is_some());
        assert!(trust.tmux_backup(&view, title).is_some());
    }
}
