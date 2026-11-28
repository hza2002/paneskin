//! Native copy orchestration on the owned artwork clock.

use super::{
    Authority, CellRegion, Draw, Encoder, HeaderCheckedPng, Owned, OwnedCopy, Placement, Step,
    TerminalObservation, TerminalWriter,
};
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
        if self.copy_failed {
            return false;
        }
        let Some(copy) = &self.copy else { return false };
        let Ok(Authority {
            copy_area: Some(area),
            ..
        }) = self.authority(committed)
        else {
            return false;
        };
        let Some(anchor) = self.trust.copy_cursor() else {
            return false;
        };
        let now = Instant::now();
        // The authored copy shares the hero clock, but hero frame replies and
        // unrelated terminal reads do not advance the copy to a new sample.
        if let Some((previous_area, wake)) = self.sampled_copy
            && area == previous_area
            && wake.is_none_or(|at| at > now)
        {
            self.copy_wake = wake;
            return false;
        }
        let animated = self.animation.is_some();
        let elapsed = if let Some(animation) = &mut self.animation {
            let Ok(sample) = animation.playback.sample(now - self.began) else {
                return false;
            };
            sample.elapsed.as_micros().try_into().unwrap_or(u64::MAX)
        } else {
            return false;
        };
        let Some(frame) = (copy.sample)(elapsed, animated, area) else {
            return false;
        };
        self.copy_wake = frame
            .next_change_us
            .filter(|&when| when > elapsed)
            .and_then(|when| now.checked_add(Duration::from_micros(when - elapsed)));
        self.sampled_copy = Some((area, self.copy_wake));
        let Some(draw) = Draw::sample(frame, area, self.initial_size.ws_col) else {
            return false;
        };
        if self
            .copy_drawn
            .as_ref()
            .is_some_and(|previous| *previous == draw || previous.footprint != draw.footprint)
        {
            return false;
        }
        let bytes = draw.bytes(anchor, false);
        if self.start_copy(writer, encoder, probe, bytes, Step::Copy) {
            self.copy_staged = Some(draw);
            return true;
        }
        self.copy_failed = true;
        false
    }
}

pub(super) fn copy_layout(
    region: CellRegion,
    mut hero: Placement,
    copy: &OwnedCopy,
) -> Option<(Placement, Option<CellRegion>)> {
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
