//! Experimental scene geometry and source-pixel admission, not a theme schema.
//!
//! Caller-supplied bounds and epoch numbers are geometry inputs, not evidence of
//! authorization. Session must still validate its current VT state, real lease
//! token and resource ownership immediately before committing terminal output.
//! This module performs no I/O, image allocation, quality reduction or layer
//! removal. Protected-region checks borrow the caller's already-bounded view;
//! work is O(layers * protected regions), with at most eight layers.
//! The ledger covers this proposed scene. Session must additionally account for
//! any retiring/preparing resources before admitting a transition.

use crate::graphics::PixelSize;

/// A zero-based rectangle in terminal cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRegion {
    pub column: u16,
    pub row: u16,
    pub width: u16,
    pub height: u16,
}

/// A direct placement can inherit its source dimensions or explicitly set
/// one axis. Setting both axes would stretch the image to the cell grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlacementScale {
    Native,
    Columns(u16),
    Rows(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) footprint: CellRegion,
    pub(crate) scale: PlacementScale,
}

impl CellRegion {
    fn centered(
        self,
        (width, height): (u32, u32),
        (cell_width, cell_height): (u32, u32),
        scale: PlacementScale,
    ) -> Option<Placement> {
        // Session and tmux use half-open u16 ranges. Check the far edges,
        // not just the centered origin, before deriving a footprint.
        self.column.checked_add(self.width)?;
        self.row.checked_add(self.height)?;
        let width = u16::try_from(width.div_ceil(cell_width)).ok()?;
        let height = u16::try_from(height.div_ceil(cell_height)).ok()?;
        Some(Placement {
            footprint: CellRegion {
                row: self.row + self.height.checked_sub(height)? / 2,
                column: self.column + self.width.checked_sub(width)? / 2,
                width,
                height,
            },
            scale,
        })
    }
}

pub(crate) fn placement(
    region: CellRegion,
    (width, height): (u32, u32),
    (cell_width, cell_height): (u16, u16),
    allow_integer_upscale: bool,
) -> Option<Placement> {
    if cell_width == 0 || cell_height == 0 || width == 0 || height == 0 {
        return None;
    }
    let (cell_width, cell_height) = (u32::from(cell_width), u32::from(cell_height));
    let cells = (cell_width, cell_height);
    if allow_integer_upscale
        && let (Some(width), Some(height)) = (width.checked_mul(2), height.checked_mul(2))
    {
        // An exact cell-aligned axis represents a proportional integer scale.
        let scale = if height.is_multiple_of(cell_height) {
            u16::try_from(height / cell_height)
                .ok()
                .map(PlacementScale::Rows)
        } else if width.is_multiple_of(cell_width) {
            u16::try_from(width / cell_width)
                .ok()
                .map(PlacementScale::Columns)
        } else {
            None
        };
        if let Some(scale) = scale
            && let Some(placement) = region.centered((width, height), cells, scale)
        {
            return Some(placement);
        }
    }
    region.centered((width, height), cells, PlacementScale::Native)
}

/// Aspect-fit a reference-sized illustration and return the pixel demand
/// separately from its cell footprint. Only the limiting axis is snapped.
pub(crate) fn contained_placement(
    region: CellRegion,
    minimum: (u32, u32),
    cells: (u16, u16),
) -> Option<(Placement, (u32, u32))> {
    let (cell_width, cell_height) = (u32::from(cells.0), u32::from(cells.1));
    let max_width = u32::from(region.width) * cell_width;
    let max_height = u32::from(region.height) * cell_height;
    let (minimum_width, minimum_height) = minimum;
    if minimum_width == 0
        || minimum_height == 0
        || max_width < minimum_width
        || max_height < minimum_height
    {
        return None;
    }

    let proportional_width = u64::from(max_height) * u64::from(minimum_width);
    let proportional_height = u64::from(max_width) * u64::from(minimum_height);
    let (demand_width, demand_height, scale) = if proportional_height <= proportional_width {
        let height = proportional_height.div_ceil(u64::from(minimum_width));
        (
            max_width,
            u32::try_from(height).ok()?,
            PlacementScale::Columns(region.width),
        )
    } else {
        let width = proportional_width.div_ceil(u64::from(minimum_height));
        (
            u32::try_from(width).ok()?,
            max_height,
            PlacementScale::Rows(region.height),
        )
    };
    let demand = (demand_width, demand_height);
    let placement = region.centered(demand, (cell_width, cell_height), scale)?;
    Some((placement, demand))
}

/// Resolution affects precision only. Reject a different raster aspect, pick
/// the smallest source that covers the display, or the largest source so the
/// terminal can scale above the available native detail.
pub(crate) fn select_raster<T>(
    candidates: impl Iterator<Item = (T, (u32, u32))>,
    reference: (u32, u32),
    demand: (u32, u32),
) -> Option<T> {
    if reference.0 == 0 || reference.1 == 0 {
        return None;
    }
    candidates
        .filter(|(_, (width, height))| {
            *width != 0
                && *height != 0
                && u64::from(*width) * u64::from(reference.1)
                    == u64::from(*height) * u64::from(reference.0)
        })
        .min_by_key(|(_, (width, height))| {
            let adequate = *width >= demand.0 && *height >= demand.1;
            let pixels = u64::from(*width) * u64::from(*height);
            (!adequate, if adequate { pixels } else { u64::MAX - pixels })
        })
        .map(|(candidate, _)| candidate)
}

const MAX_LAYERS: usize = 8;
const MAX_ANIMATED: usize = 2;
const MAX_LEDGER_BYTES: u64 = 32 * 1024 * 1024;

static_error! {
    PresentationError {
        InvalidRect => "pixel rectangles must have positive dimensions",
        GeometryOverflow => "pixel geometry overflows its coordinate range",
        TooSmall => "contain scaling would remove a source dimension",
        EpochMismatch => "scene and geometry epochs differ",
        TooManyLayers => "scene exceeds eight layers",
        TooManyAnimations => "scene exceeds two animated layers",
        DuplicateLayer => "scene layer IDs are not unique",
        OutsideBounds => "layer destination box is outside the supplied bounds",
        ProtectedRegion => "layer destination box intersects a protected region",
        PixelBudget => "scene exceeds its terminal source-pixel ledger budget",
    }
}

/// Half-open pixel rectangle, with checked exclusive right/bottom coordinates.
/// It is neither a terminal-cell rectangle nor a logical-layout rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}
impl PixelRect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Result<Self, PresentationError> {
        if width == 0 || height == 0 {
            return Err(PresentationError::InvalidRect);
        }
        x.checked_add(width)
            .ok_or(PresentationError::GeometryOverflow)?;
        y.checked_add(height)
            .ok_or(PresentationError::GeometryOverflow)?;
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }
    pub fn x(self) -> u32 {
        self.x
    }
    pub fn y(self) -> u32 {
        self.y
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
    fn right(self) -> u32 {
        self.x + self.width
    }
    fn bottom(self) -> u32 {
        self.y + self.height
    }
    fn contains(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.right() >= other.right()
            && self.bottom() >= other.bottom()
    }
    fn intersects(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// Fits the complete source within the box, preserving its aspect ratio up to
/// downward integer rounding of less than one pixel on the non-limiting axis.
/// The odd leftover pixel goes on the right/bottom. No source crop is produced.
pub fn contain(
    source: PixelSize,
    destination_box: PixelRect,
) -> Result<PixelRect, PresentationError> {
    let sw = u64::from(source.width());
    let sh = u64::from(source.height());
    let dw = u64::from(destination_box.width);
    let dh = u64::from(destination_box.height);
    // Each operand is u32, so cross-products fit u64 without floating point.
    let (width, height) = if dw * sh <= dh * sw {
        (dw, dw * sh / sw)
    } else {
        (dh * sw / sh, dh)
    };
    if width == 0 || height == 0 {
        return Err(PresentationError::TooSmall);
    }
    // The limiting-axis comparison above guarantees width <= dw and
    // height <= dh. The centered edges stay within the checked box.
    let (width, height) = (width as u32, height as u32);
    Ok(PixelRect {
        x: destination_box.x + (destination_box.width - width) / 2,
        y: destination_box.y + (destination_box.height - height) / 2,
        width,
        height,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Static,
    Animated,
}

/// Layout request in pixels. Validation always computes contain geometry; this
/// input cannot request stretch or crop through an arbitrary final rectangle.
#[derive(Debug, Clone, Copy)]
pub struct LayerPlan {
    pub layer_id: u32,
    pub z: u32,
    /// PixelSize already enforces positive dimensions and the 16 MiB RGBA cap.
    pub source: PixelSize,
    pub destination_box: PixelRect,
    pub kind: LayerKind,
}

/// Supplied geometry constraints only: this is not a signed/current region lease.
#[derive(Debug, Clone, Copy)]
pub struct GeometryBounds<'a> {
    pub epoch: u64,
    pub safe: PixelRect,
    pub protected: &'a [PixelRect],
}

#[derive(Debug)]
pub struct ScenePlan {
    pub epoch: u64,
    pub layers: Vec<LayerPlan>,
}

/// Immutable result of geometry/resource validation. This must not be submitted
/// without Session's separate current-authorization and transport admission.
#[derive(Debug)]
pub struct ValidatedScene {
    epoch: u64,
    layers: Vec<ValidatedLayer>,
    ledger_bytes: u64,
}
impl ValidatedScene {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn layers(&self) -> &[ValidatedLayer] {
        &self.layers
    }
    /// Source RGBA bookkeeping, not measured terminal footprint or GPU memory.
    pub fn ledger_bytes(&self) -> u64 {
        self.ledger_bytes
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ValidatedLayer {
    plan: LayerPlan,
    destination: PixelRect,
    backend_z: u32,
}
impl ValidatedLayer {
    pub fn layer_id(self) -> u32 {
        self.plan.layer_id
    }
    pub fn source(self) -> PixelSize {
        self.plan.source
    }
    pub fn destination(self) -> PixelRect {
        self.destination
    }
    pub fn kind(self) -> LayerKind {
        self.plan.kind
    }
    /// Unique positive scene-local z rank; not an image/placement resource ID.
    pub fn backend_z(self) -> u32 {
        self.backend_z
    }
}

impl ScenePlan {
    pub fn validate(self, bounds: GeometryBounds<'_>) -> Result<ValidatedScene, PresentationError> {
        // Check before sorting/allocating derived data. Empty means no layers.
        if self.layers.len() > MAX_LAYERS {
            return Err(PresentationError::TooManyLayers);
        }
        if self.epoch != bounds.epoch {
            return Err(PresentationError::EpochMismatch);
        }
        let mut animated = 0;
        let mut ledger_bytes = 0u64;
        // Pair each fit with its plan index so we can sort after validation
        // without recomputing geometry or allocating for rejected scenes.
        let mut fitted = [(0, bounds.safe); MAX_LAYERS];
        for (index, layer) in self.layers.iter().enumerate() {
            if self.layers[..index]
                .iter()
                .any(|previous| previous.layer_id == layer.layer_id)
            {
                return Err(PresentationError::DuplicateLayer);
            }
            // Conservatively reserve the whole destination box, including its
            // letterbox space. Transparent pixels never bypass protection.
            if !bounds.safe.contains(layer.destination_box) {
                return Err(PresentationError::OutsideBounds);
            }
            if bounds
                .protected
                .iter()
                .any(|region| layer.destination_box.intersects(*region))
            {
                return Err(PresentationError::ProtectedRegion);
            }
            let frames = match layer.kind {
                LayerKind::Static => 1,
                LayerKind::Animated => {
                    animated += 1;
                    2
                }
            };
            if animated > MAX_ANIMATED {
                return Err(PresentationError::TooManyAnimations);
            }
            // At most eight layers, two frames per layer and 16 MiB
            // per validated PixelSize fit well within the u64 ledger.
            ledger_bytes +=
                4 * frames * u64::from(layer.source.width()) * u64::from(layer.source.height());
            if ledger_bytes > MAX_LEDGER_BYTES {
                return Err(PresentationError::PixelBudget);
            }
            fitted[index] = (index, contain(layer.source, layer.destination_box)?);
        }
        let fitted = &mut fitted[..self.layers.len()];
        fitted.sort_unstable_by_key(|&(i, _)| (self.layers[i].z, self.layers[i].layer_id));
        let layers = fitted
            .iter()
            .enumerate()
            .map(|(rank, &(index, destination))| ValidatedLayer {
                plan: self.layers[index],
                destination,
                backend_z: rank as u32 + 1,
            })
            .collect();
        Ok(ValidatedScene {
            epoch: self.epoch,
            layers,
            ledger_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn contained_art_uses_pixel_demand_without_cell_padding() {
        let area = CellRegion {
            column: 4,
            row: 3,
            width: 65,
            height: 9,
        };
        let (art, demand) = contained_placement(area, (320, 288), (14, 32)).unwrap();
        assert_eq!(art.scale, PlacementScale::Rows(9));
        assert_eq!(
            art.footprint,
            CellRegion {
                column: 25,
                row: 3,
                width: 23,
                height: 9
            }
        );
        assert_eq!(demand, (320, 288));
        let selected = |demand| {
            select_raster(
                [
                    ("retina", (1250, 1125)),
                    ("large", (640, 576)),
                    ("small", (320, 288)),
                    ("invalid", (4096, 4096)),
                ]
                .into_iter(),
                (320, 288),
                demand,
            )
        };
        for (source, reference) in [((0, 0), (1, 1)), ((1, 1), (0, 0))] {
            assert_eq!(
                select_raster([((), source)].into_iter(), reference, demand),
                None
            );
        }
        assert_eq!(selected(demand), Some("small"));
        assert_eq!(selected((321, 289)), Some("large"));
        assert_eq!(selected((640, 576)), Some("large"));
        assert_eq!(selected((641, 577)), Some("retina"));
        assert_eq!(selected((3000, 2700)), Some("retina"));
        assert!(
            contained_placement(CellRegion { height: 8, ..area }, (320, 288), (14, 32)).is_none()
        );
        assert!(
            contained_placement(CellRegion { width: 22, ..area }, (320, 288), (14, 32)).is_none()
        );
        let (width_limited, demand) = contained_placement(
            CellRegion {
                width: 24,
                height: 25,
                ..area
            },
            (320, 288),
            (14, 32),
        )
        .unwrap();
        assert_eq!(width_limited.scale, PlacementScale::Columns(24));
        assert_eq!(demand, (336, 303));
    }

    #[test]
    fn resizing_preserves_checked_edges_and_minimum_pixel_demand() {
        for width in 0..=65 {
            for height in 0..=38 {
                let area = CellRegion {
                    column: u16::MAX - width,
                    row: u16::MAX - height,
                    width,
                    height,
                };
                let placement = contained_placement(area, (320, 288), (14, 32));
                let extent = (u32::from(width) * 14, u32::from(height) * 32);
                assert_eq!(placement.is_some(), extent.0 >= 320 && extent.1 >= 288);
                let Some((art, (w, h))) = placement else {
                    continue;
                };
                assert!((320..=extent.0).contains(&w) && (288..=extent.1).contains(&h));
                assert!(w == extent.0 || h == extent.1);
                assert!((w * 9).abs_diff(h * 10) < 10);
                let f = art.footprint;
                assert_eq!(u32::from(f.width), w.div_ceil(14));
                assert_eq!(u32::from(f.height), h.div_ceil(32));
                assert!(f.column >= area.column && f.column.checked_add(f.width).is_some());
                assert!(f.row >= area.row && f.row.checked_add(f.height).is_some());
                let invalid = CellRegion {
                    row: area.row + 1,
                    ..area
                };
                assert!(contained_placement(invalid, (320, 288), (14, 32)).is_none());
            }
        }
    }

    use super::*;
    fn rect(x: u32, y: u32, w: u32, h: u32) -> PixelRect {
        PixelRect::new(x, y, w, h).unwrap()
    }
    fn layer(id: u32, z: u32, width: u32, height: u32, kind: LayerKind) -> LayerPlan {
        LayerPlan {
            layer_id: id,
            z,
            source: PixelSize::new(width, height).unwrap(),
            destination_box: rect(10, 20, 100, 100),
            kind,
        }
    }
    fn bounds<'a>(protected: &'a [PixelRect]) -> GeometryBounds<'a> {
        GeometryBounds {
            epoch: 7,
            safe: rect(0, 0, 200, 200),
            protected,
        }
    }
    #[test]
    fn integer_contain_keeps_whole_source_and_centers_letterboxing() {
        assert_eq!(
            contain(PixelSize::new(16, 8).unwrap(), rect(10, 20, 100, 100)).unwrap(),
            rect(10, 45, 100, 50)
        );
        assert_eq!(
            contain(PixelSize::new(8, 16).unwrap(), rect(10, 20, 100, 100)).unwrap(),
            rect(35, 20, 50, 100)
        );
        assert_eq!(
            contain(PixelSize::new(3, 2).unwrap(), rect(5, 7, 10, 10)).unwrap(),
            rect(5, 9, 10, 6)
        );
        assert_eq!(
            contain(
                PixelSize::new(16, 16).unwrap(),
                rect(u32::MAX - 100, u32::MAX - 100, 100, 100)
            )
            .unwrap(),
            rect(u32::MAX - 100, u32::MAX - 100, 100, 100)
        );
        assert_eq!(
            contain(PixelSize::new(1, 4096).unwrap(), rect(0, 0, 1, 1)),
            Err(PresentationError::TooSmall)
        );
        assert_eq!(
            PixelRect::new(0, 0, 0, 1),
            Err(PresentationError::InvalidRect)
        );
        assert_eq!(
            PixelRect::new(u32::MAX, 0, 1, 1),
            Err(PresentationError::GeometryOverflow)
        );
        assert_eq!(
            PixelRect::new(0, u32::MAX, 1, 1),
            Err(PresentationError::GeometryOverflow)
        );
    }
    #[test]
    fn generic_scene_orders_ties_by_identity_and_assigns_unique_backend_z() {
        let input = vec![
            layer(9, 3, 16, 8, LayerKind::Animated),
            layer(2, 3, 16, 16, LayerKind::Static),
            layer(8, 0, 8, 16, LayerKind::Static),
        ];
        let scene = ScenePlan {
            epoch: 7,
            layers: input,
        }
        .validate(bounds(&[]))
        .unwrap();
        assert_eq!(scene.epoch(), 7);
        assert_eq!(
            scene
                .layers()
                .iter()
                .map(|layer| (layer.layer_id(), layer.backend_z()))
                .collect::<Vec<_>>(),
            [(8, 1), (2, 2), (9, 3)]
        );
        assert_eq!(scene.layers()[2].destination(), rect(10, 45, 100, 50));
        assert_eq!(scene.layers()[2].source(), PixelSize::new(16, 8).unwrap());
        assert_eq!(scene.layers()[2].kind(), LayerKind::Animated);
        assert_eq!(scene.ledger_bytes(), 4 * (8 * 16 + 16 * 16 + 2 * 16 * 8));
    }
    #[test]
    fn scene_reports_the_first_invalid_layer_in_input_order_before_z_sorting() {
        let too_thin = layer(1, 9, 1, 4096, LayerKind::Static);
        let outside = LayerPlan {
            destination_box: rect(150, 20, 100, 100),
            ..layer(2, 0, 8, 16, LayerKind::Static)
        };
        for (layers, expected) in [
            (vec![too_thin, outside], PresentationError::TooSmall),
            (vec![outside, too_thin], PresentationError::OutsideBounds),
        ] {
            let scene = ScenePlan { epoch: 7, layers };
            assert_eq!(scene.validate(bounds(&[])).unwrap_err(), expected);
        }
    }

    #[test]
    fn stale_outside_and_protected_destinations_are_rejected_without_clipping() {
        let input = layer(1, 0, 16, 8, LayerKind::Static);
        assert!(matches!(
            ScenePlan {
                epoch: 6,
                layers: vec![input]
            }
            .validate(bounds(&[])),
            Err(PresentationError::EpochMismatch)
        ));
        let outside = LayerPlan {
            destination_box: rect(150, 20, 100, 100),
            ..input
        };
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: vec![outside]
            }
            .validate(bounds(&[])),
            Err(PresentationError::OutsideBounds)
        ));
        // This protection intersects only letterboxing; the full box is still reserved.
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: vec![input]
            }
            .validate(bounds(&[rect(10, 20, 100, 10)])),
            Err(PresentationError::ProtectedRegion)
        ));
        assert!(
            ScenePlan {
                epoch: 7,
                layers: vec![input]
            }
            .validate(bounds(&[rect(110, 20, 10, 100)]))
            .is_ok()
        );
    }
    #[test]
    fn layer_identity_and_count_limits_precede_derived_allocations() {
        let input = layer(1, 0, 1, 1, LayerKind::Static);
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: vec![input; 9]
            }
            .validate(bounds(&[])),
            Err(PresentationError::TooManyLayers)
        ));
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: vec![input; 2]
            }
            .validate(bounds(&[])),
            Err(PresentationError::DuplicateLayer)
        ));
        let animations = (0..3)
            .map(|id| layer(id, 0, 1, 1, LayerKind::Animated))
            .collect();
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: animations
            }
            .validate(bounds(&[])),
            Err(PresentationError::TooManyAnimations)
        ));
        let at_limits = ScenePlan {
            epoch: 7,
            layers: (0..8)
                .map(|id| {
                    layer(
                        id,
                        0,
                        1,
                        1,
                        if id < 2 {
                            LayerKind::Animated
                        } else {
                            LayerKind::Static
                        },
                    )
                })
                .collect(),
        }
        .validate(bounds(&[]))
        .unwrap();
        assert_eq!(at_limits.layers().len(), 8);
        assert_eq!(at_limits.layers()[7].backend_z(), 8);
        assert_eq!(at_limits.ledger_bytes(), 40);
        let empty = ScenePlan {
            epoch: 7,
            layers: vec![],
        }
        .validate(bounds(&[]))
        .unwrap();
        assert!(empty.layers().is_empty());
        assert_eq!(empty.ledger_bytes(), 0);
    }
    #[test]
    fn source_ledger_counts_two_animation_frames_and_one_static_frame() {
        let full = layer(1, 0, 2048, 2048, LayerKind::Animated);
        let exact = ScenePlan {
            epoch: 7,
            layers: vec![full],
        }
        .validate(bounds(&[]))
        .unwrap();
        assert_eq!(exact.ledger_bytes(), MAX_LEDGER_BYTES);
        assert!(matches!(
            ScenePlan {
                epoch: 7,
                layers: vec![full, layer(2, 1, 1, 1, LayerKind::Static)]
            }
            .validate(bounds(&[])),
            Err(PresentationError::PixelBudget)
        ));
        let static_layers = vec![
            layer(1, 0, 2048, 2048, LayerKind::Static),
            layer(2, 1, 2048, 2048, LayerKind::Static),
        ];
        assert_eq!(
            ScenePlan {
                epoch: 7,
                layers: static_layers
            }
            .validate(bounds(&[]))
            .unwrap()
            .ledger_bytes(),
            MAX_LEDGER_BYTES
        );
        assert!(PixelSize::new(2049, 2048).is_err());
    }
}
