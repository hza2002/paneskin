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
        let Some(anchor) = self.trust.copy_cursor() else {
            return false;
        };
        let Some(draw) = self.sample_copy(committed, true) else {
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
    ) -> Option<(Draw, Vec<u8>)> {
        if !self.trust.tmux_copy_pen() {
            return None;
        }
        let draw = self.sample_copy(committed, false)?;
        let bytes = draw.tmux_bytes(self.copy_drawn.as_ref(), anchor, rendition);
        Some((draw, bytes))
    }

    fn sample_copy(
        &mut self,
        committed: &TerminalObservation,
        restore_repeat_source: bool,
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
        let now = Instant::now();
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
        self.sampled_copy = Some((area, self.copy_wake));
        let draw = if restore_repeat_source {
            Draw::sample(frame, area, self.initial_size.ws_col)
        } else {
            Draw::sample_tmux(frame, area, self.initial_size.ws_col)
        }?;
        if self.copy_drawn.as_ref().is_some_and(|previous| {
            *previous == draw || (restore_repeat_source && previous.footprint != draw.footprint)
        }) {
            return None;
        }
        Some(draw)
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
