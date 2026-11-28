//! Owned opaque overlay transport and exact target coverage.

use std::num::NonZeroU32;
use std::time::Instant;

use super::{
    ASSET_TAG, Anchor, AssetRequest, Authority, BudgetedFrame, CellRegion, Encoder, FrameRequest,
    HeaderCheckedPng, Image, Load, Owned, PredictionView, RequestTag, SessionDiagnostic, Step,
    SynchronizedUpdate, TerminalObservation, TerminalWriter,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OverlayId {
    Badge = 0,
    Title = 1,
}

impl OverlayId {
    pub(super) const ALL: [Self; 2] = [Self::Badge, Self::Title];

    pub(super) const fn index(self) -> usize {
        self as usize
    }

    pub(super) const fn layer(self) -> u8 {
        self as u8 + 1
    }
}

pub struct OwnedOverlay {
    pub clip: String,
    pub variant: String,
    /// Authored title width. The badge has no text width requirement.
    pub title_columns: Option<u16>,
    /// Identify the exact application target rectangle in the original view.
    pub locate: fn(&PredictionView<'_>) -> Option<CellRegion>,
}

pub(super) struct Overlay {
    pub(super) config: OwnedOverlay,
    pub(super) frame: Option<BudgetedFrame>,
    pub(super) failed: bool,
    pub(super) image: Option<Image>,
    pub(super) area: Option<CellRegion>,
    pub(super) retry_after: Option<Instant>,
    pub(super) withdraw: bool,
}

impl Owned {
    pub(super) fn tick_overlay(
        &mut self,
        id: OverlayId,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
        anchor: Anchor,
    ) -> bool {
        if !matches!(self.load, Load::Done) {
            return false;
        }
        let Ok(Authority { overlay_areas, .. }) = self.authority(committed) else {
            return false;
        };
        let Some(area) = overlay_areas[id.index()] else {
            return false;
        };
        let Some(overlay) = &self.overlays[id.index()] else {
            return false;
        };
        if let Some(retry) = overlay.retry_after.filter(|&retry| Instant::now() < retry) {
            self.overlay_wake = Some(self.overlay_wake.map_or(retry, |prior| prior.min(retry)));
            return false;
        }
        if let Some(columns) = overlay.config.title_columns
            && columns > area.width
        {
            self.summary.title_width_rejected = Some((columns, area.width));
            self.record(SessionDiagnostic::TitleDoesNotFit);
            return false;
        }
        if overlay.failed || overlay.area.is_some() {
            return false;
        }
        if overlay.frame.is_none() {
            let spec = self.metadata.as_ref().and_then(|metadata| {
                let manifest = metadata.manifest();
                let clip = manifest.clip(&overlay.config.clip)?;
                if clip.durations_us.len() != 1 {
                    return None;
                }
                let variant = clip
                    .variants
                    .iter()
                    .find(|variant| variant.id == overlay.config.variant)?;
                manifest.frame(*variant.frame_blob_indices.first()?)
            });
            if let Some(spec) = spec {
                self.load = Load::Submit(AssetRequest::Frame(FrameRequest {
                    verification: crate::assets::worker::FrameVerification::OpaqueOverlay,
                    tag: RequestTag {
                        layer: id.layer(),
                        generation: ASSET_TAG.generation,
                        sequence: 1,
                    },
                    source: 0,
                    spec,
                }));
                self.load();
            } else {
                self.overlays[id.index()].as_mut().unwrap().failed = true;
            }
            return false;
        }
        if !overlay_aspect_fits(
            self.overlays[id.index()]
                .as_ref()
                .unwrap()
                .frame
                .as_ref()
                .unwrap()
                .dimensions(),
            area,
            (self.width_px_per_cell, self.height_px_per_cell),
        ) {
            return false;
        }
        let Some(nonce) = self.next_nonce() else {
            return false;
        };
        let overlay = self.overlays[id.index()].as_mut().unwrap();
        if let Some(image) = &mut overlay.image {
            if let Ok(prepared) = image.stage_owned_overlay(
                encoder,
                (area.row, area.column),
                (anchor.row, anchor.column),
                (area.width, area.height),
            ) {
                let (ticket, request) = prepared.into_request();
                if let Ok(request) = request.with_barrier(encoder, nonce, probe)
                    && self.start(writer, Step::OverlayPlace(id), request, Some(ticket), nonce)
                {
                    self.overlays[id.index()].as_mut().unwrap().area = Some(area);
                    return true;
                }
                let _ = self.overlays[id.index()]
                    .as_mut()
                    .unwrap()
                    .image
                    .as_mut()
                    .unwrap()
                    .cancel_unsent(ticket);
            }
        } else if let Ok(request) = HeaderCheckedPng::new(overlay.frame.as_ref().unwrap().bytes())
            .and_then(|png| encoder.allocate(NonZeroU32::new(self.nonce_floor).unwrap(), png))
            .and_then(|request| request.with_barrier(encoder, nonce, probe))
            && self.start(writer, Step::OverlayAllocate(id), request, None, nonce)
        {
            return true;
        }
        self.overlays[id.index()].as_mut().unwrap().failed = true;
        false
    }

    pub(super) fn remove_overlay(
        &mut self,
        id: OverlayId,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
    ) -> bool {
        if !self.overlays[id.index()]
            .as_ref()
            .is_some_and(|overlay| overlay.image.is_some())
        {
            return false;
        }
        if committed.is_ground()
            && committed.synchronized_update() == SynchronizedUpdate::Disabled
            && let Some(nonce) = self.next_nonce()
            && let Some(image) = self.resource_mut(Step::OverlayRemove(id))
            && let Ok(prepared) = image.stage_delete(encoder)
        {
            let (ticket, request) = prepared.into_request();
            if let Ok(request) = request.with_barrier(encoder, nonce, probe)
                && self.start(
                    writer,
                    Step::OverlayRemove(id),
                    request,
                    Some(ticket),
                    nonce,
                )
            {
                return true;
            }
        }
        let overlay = self.overlays[id.index()].as_mut().unwrap();
        overlay.image = None;
        overlay.area = None;
        overlay.withdraw = false;
        overlay.failed = true;
        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        false
    }
}

pub(super) fn regions_overlap(a: CellRegion, b: CellRegion) -> bool {
    a.row < b.row.saturating_add(b.height)
        && b.row < a.row.saturating_add(a.height)
        && a.column < b.column.saturating_add(b.width)
        && b.column < a.column.saturating_add(a.width)
}

fn overlay_aspect_fits(source: (u32, u32), target: CellRegion, cell: (u16, u16)) -> bool {
    let expected = u64::from(source.0) * u64::from(target.height) * u64::from(cell.1);
    let actual = u64::from(source.1) * u64::from(target.width) * u64::from(cell.0);
    expected != 0 && expected.abs_diff(actual) * 5 <= expected
}
