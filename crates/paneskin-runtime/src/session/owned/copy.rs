//! Native copy orchestration on the owned artwork clock.

use super::{
    Authority, CellRegion, Draw, Encoder, HeaderCheckedPng, Owned, OwnedCopy, Placement, Step,
    TerminalObservation, TerminalWriter,
};
use crate::presentation::contained_placement;
use std::time::{Duration, Instant};

impl Owned {
    pub(super) fn start_copy(
        &mut self,
        writer: &mut TerminalWriter,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
        bytes: Vec<u8>,
        step: Step,
    ) -> bool {
        let Some(nonce) = self.next_nonce() else {
            return false;
        };
        let request = encoder
            .query(nonce, probe)
            .and_then(|query| query.with_owned_text(encoder, bytes, step == Step::ClearCopy));
        request.is_ok_and(|request| self.start(writer, step, request, None, nonce))
    }

    pub(super) fn tick_copy(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        encoder: &Encoder,
        probe: HeaderCheckedPng<'_>,
    ) -> bool {
        let Some(anchor) = self.trust.copy_cursor() else {
            return false;
        };
        let Some(draw) = self.sample_copy(committed, true, Instant::now()) else {
            return false;
        };
        if self.start_copy(
            writer,
            encoder,
            probe,
            draw.bytes(anchor, false),
            Step::Copy,
        ) {
            self.copy_staged = Some(draw);
            return true;
        }
        self.copy_failed = true;
        false
    }

    pub(super) fn tmux_copy_update(
        &mut self,
        committed: &TerminalObservation,
        anchor: super::Anchor,
        rendition: super::super::owned_trust::Rendition,
        now: Instant,
    ) -> Option<(Draw, Vec<u8>)> {
        if !self.trust.tmux_copy_pen() {
            return None;
        }
        let draw = self.sample_copy(committed, false, now)?;
        let bytes = draw.tmux_bytes(self.copy_drawn.as_ref(), anchor, rendition);
        Some((draw, bytes))
    }

    fn sample_copy(
        &mut self,
        committed: &TerminalObservation,
        restore_repeat_source: bool,
        now: Instant,
    ) -> Option<Draw> {
        if self.copy_failed {
            return None;
        }
        let copy = self.copy.as_ref()?;
        let Authority {
            copy_area: Some(area),
            ..
        } = self.authority(committed).ok()?
        else {
            return None;
        };
        // The authored copy shares the hero clock, but hero frame replies and
        // unrelated terminal reads do not advance the copy to a new sample.
        if let Some((previous_area, wake)) = self.sampled_copy
            && area == previous_area
            && wake.is_none_or(|at| at > now)
        {
            self.copy_wake = wake;
            return None;
        }
        let animated = self.animation.is_some();
        let sample = self
            .animation
            .as_mut()?
            .playback
            .sample(now - self.began)
            .ok()?;
        let elapsed = sample.elapsed.as_micros().try_into().unwrap_or(u64::MAX);
        let frame = (copy.sample)(elapsed, animated, area)?;
        self.copy_wake = frame
            .next_change_us
            .filter(|&when| when > elapsed)
            .and_then(|when| now.checked_add(Duration::from_micros(when - elapsed)));
        let draw = if restore_repeat_source {
            Draw::sample(frame, area, self.initial_size.ws_col)
        } else {
            Draw::sample_tmux(frame, area, self.initial_size.ws_col)
        };
        let Some(draw) = draw else {
            // The intro can begin with entirely invisible copy. Its next
            // authored change wakes the renderer, independent of hero frames.
            self.sampled_copy = Some((area, self.copy_wake));
            return None;
        };
        // Includes the cells the transport may erase or use to restore REP.
        // A later redraw can establish blank provenance for a rejected sample.
        self.trust.authorize(&committed.view()?, draw.footprint)?;
        self.sampled_copy = Some((area, self.copy_wake));
        if self.copy_drawn.as_ref().is_some_and(|previous| {
            *previous == draw || (restore_repeat_source && previous.footprint != draw.footprint)
        }) {
            return None;
        }
        Some(draw)
    }
}

pub(super) fn contained_layout(
    region: CellRegion,
    minimum: (u32, u32),
    cell: (u16, u16),
    copy: Option<&OwnedCopy>,
) -> Option<(Placement, Option<CellRegion>, (u32, u32))> {
    let Some(copy) = copy else {
        let (hero, demand) = contained_placement(region, minimum, cell)?;
        return Some((hero, None, demand));
    };
    let cell_height = std::num::NonZeroU32::new(u32::from(cell.1))?;
    let min_rows = u16::try_from(minimum.1.div_ceil(cell_height.get())).ok()?;
    let spare = region.height.checked_sub(min_rows)?;
    let copy_rows = copy.rows.checked_add(copy.gap)?;
    let free = spare.checked_sub(copy_rows);
    // Reserve the potential copy space progressively. Optional padding only
    // consumes rows beyond the minimum complete scene.
    let height = free.map_or(min_rows, |free| {
        let top = copy.padding_top.min(free);
        let bottom = copy.padding_bottom.min(free - top);
        region.height - copy_rows - top - bottom
    });
    let (mut hero, demand) = contained_placement(CellRegion { height, ..region }, minimum, cell)?;
    // Keep the same vertical budget even when the viewport is too narrow for
    // the copy. Widening by one cell must not install text by shrinking art.
    if free.is_none() || region.width < copy.minimum_columns {
        hero.footprint.row = region
            .row
            .checked_add((region.height - hero.footprint.height) / 2)?;
        Some((hero, None, demand))
    } else {
        let (hero, copy_area) = copy_layout(region, hero, copy)?;
        Some((hero, copy_area, demand))
    }
}

pub(super) fn copy_layout(
    region: CellRegion,
    mut hero: Placement,
    copy: &OwnedCopy,
) -> Option<(Placement, Option<CellRegion>)> {
    if region.width < copy.minimum_columns {
        return None;
    }
    let content = hero
        .footprint
        .height
        .checked_add(copy.gap)?
        .checked_add(copy.rows)?;
    let free = region.height.checked_sub(content)?;
    // Keep the hero's selected scale. On short bands use available outer
    // padding before dropping copy. The adapter already excludes guard rows.
    let top = copy.padding_top.min(free);
    let bottom = copy.padding_bottom.min(free - top);
    let spare = free - top - bottom;
    hero.footprint.row = region.row.checked_add(top + spare / 2)?;
    let area = CellRegion {
        row: hero
            .footprint
            .row
            .checked_add(hero.footprint.height)?
            .checked_add(copy.gap)?,
        height: copy.rows,
        ..region
    };
    Some((hero, Some(area)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_copy_is_sampled_only_at_its_next_authored_change() {
        use super::super::{
            CachedAuthority, OwnedMedia,
            properties::{idle_owner, main_clip_fixture},
        };
        use std::{cell::Cell, rc::Rc};

        let mut owned = idle_owner();
        let (metadata, rate) = main_clip_fixture();
        owned.metadata = Some(metadata);
        owned.media = OwnedMedia::AnimationTrial {
            intro: "main".into(),
            idle: "main".into(),
            intro_rate: rate,
            idle_rate: rate,
        };
        let area = CellRegion {
            row: 2,
            column: 4,
            width: 16,
            height: 4,
        };
        owned.select_tier(area).unwrap();
        let view = TerminalObservation::new_tmux(24, 80);
        // Fix the approved band and vary only the render clock.
        owned.cached_authority.set(Some(CachedAuthority {
            prediction: view.status(),
            dimensions: owned.art_dimensions,
            previous_band: None,
            result: Ok(Authority {
                region: area,
                placement: None,
                anchor: None,
                copy_area: Some(area),
                overlay_areas: [None, None],
            }),
        }));
        let period_us = u64::try_from(rate.minimum_interval().as_micros()).unwrap();
        let calls = Rc::new(Cell::new(0));
        let counter = calls.clone();
        owned.copy = Some(OwnedCopy {
            padding_top: 0,
            padding_bottom: 0,
            gap: 0,
            rows: 1,
            minimum_columns: 1,
            sample: Box::new(move |elapsed, _, _| {
                counter.set(counter.get() + 1);
                Some(crate::OwnedCopyFrame {
                    lines: vec![],
                    next_change_us: Some(elapsed + period_us),
                })
            }),
        });
        let now = Instant::now();
        assert!(owned.sample_copy(&view, false, now).is_none());
        let due = owned.copy_wake.unwrap();
        for at in [now, now + (due - now) / 2, due - Duration::from_nanos(1)] {
            assert!(owned.sample_copy(&view, false, at).is_none());
            assert_eq!(owned.copy_wake, Some(due));
            assert_eq!(calls.get(), 1);
        }
        assert!(owned.sample_copy(&view, false, due).is_none());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn contained_art_does_not_shrink_as_copy_becomes_drawable() {
        let copy = OwnedCopy {
            padding_top: 3,
            padding_bottom: 2,
            gap: 2,
            rows: 3,
            minimum_columns: 40,
            sample: Box::new(|_, _, _| None),
        };
        let layout = |width, height| {
            contained_layout(
                CellRegion {
                    column: 4,
                    row: 3,
                    width,
                    height,
                },
                (320, 288),
                (14, 32),
                Some(&copy),
            )
        };
        for width in 22..=80 {
            for height in 8..=40 {
                let Some((hero, text, demand)) = layout(width, height) else {
                    assert!(width == 22 || height == 8);
                    continue;
                };
                assert_eq!(text.is_some(), width >= 40 && height >= 14);
                assert!(hero.footprint.column >= 4 && hero.footprint.row >= 3);
                assert!(hero.footprint.column + hero.footprint.width <= 4 + width);
                assert!(hero.footprint.row + hero.footprint.height <= 3 + height);
                if let Some(text) = text {
                    assert_eq!(
                        hero.footprint.row + hero.footprint.height + copy.gap,
                        text.row
                    );
                    assert!(text.row + text.height <= 3 + height);
                }
                for (_, _, smaller) in [layout(width - 1, height), layout(width, height - 1)]
                    .into_iter()
                    .flatten()
                {
                    assert!(smaller.0 <= demand.0 && smaller.1 <= demand.1);
                }
            }
        }
    }
}
