//! Owned opaque overlay transport and exact target coverage.

use std::num::NonZeroU32;
use std::time::Instant;

use crate::assets::manifest::Clip;

use super::{
    ASSET_TAG, Anchor, AssetRequest, BudgetedFrame, CellRegion, Encoder, FrameRequest,
    HeaderCheckedPng, Image, Load, Metadata, Outcome, Owned, RequestTag, SessionDiagnostic, Step,
    SynchronizedUpdate, TerminalObservation, TerminalWriter, outcome_label,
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
    /// Authored title width. The badge has no text width requirement.
    pub title_columns: Option<u16>,
    /// Authored native text for the pane renderer.
    pub native_title: Option<String>,
}

/// The first failure of a requested layer survives transition history rotation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlayFailure {
    Cache,
    ImageLease,
    Preparation,
    Allocation(Outcome),
    Placement(Outcome),
}

impl OverlayFailure {
    pub fn stage(self) -> &'static str {
        match self {
            Self::Cache => "cache",
            Self::ImageLease => "image_lease",
            Self::Preparation => "preparation",
            Self::Allocation(_) => "allocation",
            Self::Placement(_) => "placement",
        }
    }

    pub fn outcome(self) -> Option<&'static str> {
        match self {
            Self::Allocation(outcome) | Self::Placement(outcome) => Some(outcome_label(outcome)),
            _ => None,
        }
    }
}

pub(super) struct Overlay {
    pub(super) config: OwnedOverlay,
    pub(super) frame: Option<BudgetedFrame>,
    /// Index of the frame requested by this overlay, or held in frame.
    pub(super) requested: Option<u32>,
    pub(super) failed: bool,
    pub(super) image: Option<Image>,
    pub(super) area: Option<CellRegion>,
    pub(super) retry_after: Option<Instant>,
    pub(super) withdraw: bool,
}

impl Overlay {
    /// A static clip is required. A valid clip can lack a matching raster
    /// until the next cell or target size change.
    pub(super) fn select(
        &self,
        metadata: &Metadata,
        area: CellRegion,
        cell: (u16, u16),
    ) -> Result<Option<u32>, OverlayFailure> {
        let clip = metadata
            .manifest()
            .clip(&self.config.clip)
            .filter(|clip| clip.durations_us.len() == 1)
            .ok_or(OverlayFailure::Cache)?;
        Ok(select_variant(clip, area, cell))
    }
}

impl Owned {
    pub(super) fn fail_overlay(&mut self, id: OverlayId, failure: OverlayFailure) {
        if let Some(overlay) = &mut self.overlays[id.index()] {
            overlay.failed = true;
        }
        let (reason, event) = match id {
            OverlayId::Badge => (&mut self.summary.badge_failure, "badge_unavailable"),
            OverlayId::Title => (&mut self.summary.title_failure, "title_unavailable"),
        };
        if reason.is_none() {
            *reason = Some(failure);
            self.transition(event, Some(failure.stage()));
            self.record(SessionDiagnostic::OverlayUnavailable);
        }
    }

    pub(super) fn request_overlay(
        &mut self,
        id: OverlayId,
        selected: u32,
        verification: crate::assets::worker::FrameVerification,
    ) {
        let Some(spec) = self
            .metadata
            .as_ref()
            .and_then(|meta| meta.manifest().frame(selected))
        else {
            self.complete_overlay(id.layer(), None);
            return;
        };
        let overlay = self.overlays[id.index()].as_mut().unwrap();
        overlay.frame = None;
        overlay.requested = Some(selected);
        self.asset_sequence += 1;
        self.load = Load::Submit(AssetRequest::Frame(FrameRequest {
            verification,
            tag: RequestTag {
                layer: id.layer(),
                sequence: self.asset_sequence,
                ..ASSET_TAG
            },
            source: 0,
            spec,
        }));
        self.load();
    }

    pub(super) fn direct_overlay_target(
        &self,
        id: OverlayId,
        committed: &TerminalObservation,
    ) -> Option<(CellRegion, Anchor)> {
        let view = committed.view()?;
        let targets = self.committed_targets(&view).ok()?;
        let areas = self.overlay_targets(targets, |area| self.trust.address(&view, area).is_some());
        let area = areas[id.index()]?;
        Some((area, self.trust.address(&view, area)?))
    }

    pub(super) fn tick_header(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
    ) -> bool {
        for id in OverlayId::ALL {
            if !self.overlays[id.index()]
                .as_ref()
                .is_some_and(|overlay| !overlay.failed && overlay.area.is_none())
            {
                continue;
            }
            let Some(target) = self.direct_overlay_target(id, committed) else {
                continue;
            };
            if !self.supported {
                if self.metadata.is_none() {
                    return false;
                }
                let submitted = self.next_nonce().is_some_and(|nonce| {
                    encoder
                        .query(nonce, probe)
                        .is_ok_and(|request| self.start(writer, Step::Probe, request, None, nonce))
                });
                if !submitted {
                    self.unavailable();
                }
                return submitted;
            }
            if self.tick_overlay(id, writer, committed, encoder, probe, target) {
                return true;
            }
        }
        false
    }

    pub(super) fn tick_overlay(
        &mut self,
        id: OverlayId,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
        (area, anchor): (CellRegion, Anchor),
    ) -> bool {
        if !matches!(self.load, Load::Done) {
            return false;
        }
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
        let Some(metadata) = &self.metadata else {
            return false;
        };
        let cell = (self.width_px_per_cell, self.height_px_per_cell);
        let selected = match overlay.select(metadata, area, cell) {
            Ok(selected) => selected,
            Err(reason) => {
                self.fail_overlay(id, reason);
                return false;
            }
        };
        if overlay.requested != selected && overlay.image.is_some() {
            // An allocation can finish after the target moves. Retire that
            // texture before staging bytes from a different cache variant.
            return self.remove_overlay(id, writer, committed, encoder, probe);
        }
        let Some(selected) = selected else {
            return false;
        };
        if overlay.frame.is_none() || overlay.requested != Some(selected) {
            self.request_overlay(
                id,
                selected,
                crate::assets::worker::FrameVerification::OpaqueOverlay,
            );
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
            .and_then(|png| encoder.allocate(NonZeroU32::new(nonce.get()).unwrap(), png))
            .and_then(|request| request.with_barrier(encoder, nonce, probe))
            && self.start(writer, Step::OverlayAllocate(id), request, None, nonce)
        {
            return true;
        }
        self.fail_overlay(id, OverlayFailure::Preparation);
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

fn select_variant(clip: &Clip, target: CellRegion, cell: (u16, u16)) -> Option<u32> {
    // Allow a fifth of the source aspect ratio for cell-grid rounding.
    // Divide the cross product to avoid overflow at maximum dimensions.
    const ASPECT_TOLERANCE_DENOMINATOR: u64 = 5;
    let width = u64::from(target.width) * u64::from(cell.0);
    let height = u64::from(target.height) * u64::from(cell.1);
    if width == 0 || height == 0 {
        return None;
    }
    clip.variants
        .iter()
        .filter_map(|variant| {
            let [index] = variant.frame_blob_indices.as_slice() else {
                return None;
            };
            let (source_width, source_height) =
                (u64::from(variant.width), u64::from(variant.height));
            let expected = source_width * height;
            let actual = source_height * width;
            if expected == 0 || expected.abs_diff(actual) > expected / ASPECT_TOLERANCE_DENOMINATOR
            {
                return None;
            }
            // Prefer the nearest raster with enough pixels on both axes.
            // If every fitting variant needs upscaling, use the nearest one.
            let upscaled = source_width < width || source_height < height;
            let size_distance = (source_width * source_height).abs_diff(width * height);
            Some((upscaled, size_distance, *index))
        })
        .min()
        .map(|(_, _, index)| index)
}

#[cfg(test)]
mod tests {
    use crate::assets::manifest::{Rate, Variant};

    use super::*;

    #[test]
    fn variant_selection_follows_target_geometry() {
        let clip = Clip {
            id: "badge".into(),
            native_fps: Rate { num: 1, den: 1 },
            durations_us: vec![1_000_000],
            variants: [
                ("square-large", 32, 32, 1),
                ("wide", 72, 48, 2),
                ("square-small", 16, 16, 3),
                ("square-native", 28, 28, 4),
            ]
            .map(|(id, width, height, index)| Variant {
                id: id.into(),
                width,
                height,
                frame_blob_indices: vec![index],
            })
            .into(),
        };
        let square = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        assert_eq!(select_variant(&clip, square, (14, 28)), Some(4));
        assert_eq!(
            select_variant(
                &clip,
                CellRegion {
                    width: 9,
                    height: 3,
                    ..square
                },
                (14, 32)
            ),
            Some(2)
        );
        assert_eq!(select_variant(&clip, square, (16, 32)), Some(1));
        assert_eq!(select_variant(&clip, square, (8, 16)), Some(3));
        assert_eq!(select_variant(&clip, square, (20, 20)), None);
    }
}
