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
    candidate: Option<(Backup, Instant)>,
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

    fn preview(&mut self, backup: Backup, now: Instant) -> Instant {
        if let Some((previous, ready)) = &self.candidate
            && previous == &backup
        {
            return *ready;
        }
        // First paint already has a verified target and an exact backup.
        // Debounce only after a displayed overlay has been disturbed by the app.
        let ready = if self.uploaded_to == 0 {
            now
        } else {
            now + STABLE_FOR
        };
        self.candidate = Some((backup, ready));
        ready
    }

    pub fn omit_candidate(&mut self) {
        self.candidate = None;
    }
}

impl Owned {
    pub(super) fn tmux_tick_overlay(
        &mut self,
        id: OverlayId,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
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
            if id == OverlayId::Title || pane_overlay.uploaded_to == surface.snapshot {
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
        let area = self
            .authority(committed)
            .ok()
            .and_then(|authority| authority.overlay_areas[index]);
        if let Some((columns, area)) = overlay.config.title_columns.zip(area)
            && columns > area.width
        {
            self.summary.title_width_rejected = Some((columns, area.width));
            self.record(SessionDiagnostic::TitleDoesNotFit);
            return false;
        }
        let backup = area
            .and_then(|area| {
                let view = committed.view()?;
                if id == OverlayId::Badge {
                    self.trust.tmux_badge_backup(&view, area)
                } else {
                    self.trust.tmux_backup(&view, area)
                }
            })
            .filter(Backup::has_proven_backgrounds);
        let pane_overlay = self.tmux.as_mut().unwrap().overlays[index]
            .as_mut()
            .unwrap();
        let Some(backup) = backup else {
            pane_overlay.omit_candidate();
            return false;
        };
        let area = backup.area;
        let now = Instant::now();
        let ready = pane_overlay.preview(backup, now);
        if ready > now {
            self.overlay_wake = Some(self.overlay_wake.map_or(ready, |prior| prior.min(ready)));
            return false;
        }
        if id == OverlayId::Title {
            let Some(title) = overlay.config.native_title.as_deref() else {
                return false;
            };
            let Some((backup, _)) = &pane_overlay.candidate else {
                return false;
            };
            let Ok(bytes) = pane_overlay.encoder.title(title, backup, anchor, rendition) else {
                return false;
            };
            pane_overlay.staged = pane_overlay.candidate.take().map(|(backup, _)| backup);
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
        let backdrop = (id == OverlayId::Badge).then(|| {
            &pane_overlay
                .candidate
                .as_ref()
                .expect("stable overlay backup")
                .0
        });
        let result =
            HeaderCheckedPng::new(overlay.frame.as_ref().unwrap().bytes()).and_then(|png| {
                pane_overlay
                    .encoder
                    .overlay_initial(area, png, anchor, rendition, backdrop)
            });
        let Ok(bytes) = result else {
            self.overlays[index].as_mut().unwrap().failed = true;
            return false;
        };
        pane_overlay.staged = pane_overlay.candidate.take().map(|(backup, _)| backup);
        let snapshot = self.tmux.as_ref().unwrap().snapshot;
        self.tmux_submit(writer, Operation::OverlayPresent(id, snapshot), bytes);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn explicit_claude_pen_supports_exact_title_backup() {
        use std::time::Duration;

        use base64::{Engine, engine::general_purpose::STANDARD};
        use serde_json::Value;

        use super::*;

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
        let view = model.view().unwrap();
        assert!(trust.tmux_cursor().is_some());
        assert!(trust.address(&view, title).is_some());
        assert!(trust.tmux_backup(&view, title).is_some());
    }
}
