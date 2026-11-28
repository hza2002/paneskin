use std::time::{Duration, Instant};

use super::Placement;

// The PTY does not report display refresh. A 60 Hz reference gives static
// art a pacing interval and bounds animation pacing used for stabilization.
const REFERENCE_FRAME: Duration = Duration::from_nanos(1_000_000_000_u64.div_ceil(60));
const QUIET_FRAMES: u32 = 2;
const MAX_QUIET_FRAMES: u32 = 4;
const MAX_STABILIZATION_FRAMES: u32 = 8;

#[derive(Default)]
pub(super) struct Startup {
    last_output: Option<Instant>,
    output_gap: Duration,
    candidate: Option<(Placement, Instant)>,
    pub(super) wake: Option<Instant>,
}

impl Startup {
    pub(super) fn output(&mut self, now: Instant) {
        if let Some(previous) = self.last_output.replace(now) {
            self.output_gap = now.saturating_duration_since(previous);
        }
    }

    pub(super) fn candidate_absent(&mut self) {
        self.candidate = None;
    }

    pub(super) fn pending(
        &mut self,
        now: Instant,
        placement: Placement,
        sample_interval: Option<Duration>,
    ) -> bool {
        let Some(last_output) = self.last_output else {
            return false;
        };
        let stable_since = match self.candidate {
            Some((candidate, since)) if candidate == placement => since,
            _ => {
                self.candidate = Some((placement, now));
                now
            }
        };
        let frame = sample_interval
            .unwrap_or(REFERENCE_FRAME)
            .clamp(REFERENCE_FRAME, REFERENCE_FRAME * QUIET_FRAMES);
        let quiet = (frame * QUIET_FRAMES)
            .max(self.output_gap.saturating_mul(2))
            .min(frame * MAX_QUIET_FRAMES);
        let ready_at = (last_output + quiet).min(stable_since + frame * MAX_STABILIZATION_FRAMES);
        self.wake = (now < ready_at).then_some(ready_at);
        self.wake.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{graphics::PlacementScale, session::owned::CellRegion};

    #[test]
    fn waits_for_delayed_repaint_but_bounds_continuous_output() {
        let now = Instant::now();
        let placement = Placement {
            footprint: CellRegion {
                row: 2,
                column: 2,
                width: 1,
                height: 1,
            },
            scale: PlacementScale::Native,
        };
        let mut startup = Startup::default();
        startup.output(now);
        assert!(startup.pending(now, placement, None));

        let late_repaint = now + REFERENCE_FRAME;
        startup.output(late_repaint);
        assert!(startup.pending(late_repaint, placement, None));
        assert_eq!(startup.wake, Some(late_repaint + 2 * REFERENCE_FRAME));

        for frame in 2..MAX_STABILIZATION_FRAMES {
            let tick = now + REFERENCE_FRAME * frame;
            startup.output(tick);
            assert!(startup.pending(tick, placement, None));
        }
        let budget_end = now + REFERENCE_FRAME * MAX_STABILIZATION_FRAMES;
        startup.output(budget_end);
        assert!(!startup.pending(budget_end, placement, None));

        startup.candidate_absent();
        assert!(startup.pending(budget_end, placement, None));
    }
}
