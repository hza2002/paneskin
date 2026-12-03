//! Deterministic logical playback; no terminal resources or wall-clock ownership.
//!
//! One instance belongs to one binding. Composition members share this instance's
//! elapsed time; unrelated bindings use separate instances. `presented` acknowledges
//! a completed host commit, not proof that a terminal displayed a frame.

use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

const MAX_COMPONENTS: usize = 8;
const MAX_SAMPLES: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackError {
    EmptyClip,
    TooManySamples,
    ZeroDuration,
    DurationOverflow,
    NoContent,
    InvalidComponentCount,
    NonMonotonicClock,
    PerformancePauseLatched,
    InvalidRate,
}

impl fmt::Display for PlaybackError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyClip => "a clip must contain at least one sample",
            Self::TooManySamples => "a clip exceeds the sample limit",
            Self::ZeroDuration => "sample durations must be positive",
            Self::DurationOverflow => "playback duration overflow",
            Self::NoContent => "a component needs an intro or idle clip",
            Self::InvalidComponentCount => "a binding must contain one to eight components",
            Self::NonMonotonicClock => "playback time moved backwards",
            Self::PerformancePauseLatched => "performance pauses last for this session",
            Self::InvalidRate => "frame-rate numerator and denominator must be positive",
        })
    }
}

impl std::error::Error for PlaybackError {}

/// Positive sample durations are the authoritative clip timeline. Resolution
/// variants refer to this same timeline rather than carrying separate clocks.
#[derive(Debug, Clone)]
pub struct Clip {
    ends: Vec<Duration>,
}

impl Clip {
    pub fn new(mut durations: Vec<Duration>) -> Result<Self, PlaybackError> {
        if durations.is_empty() {
            return Err(PlaybackError::EmptyClip);
        }
        if durations.len() > MAX_SAMPLES {
            return Err(PlaybackError::TooManySamples);
        }
        let mut total = Duration::ZERO;
        for duration in &mut durations {
            if duration.is_zero() {
                return Err(PlaybackError::ZeroDuration);
            }
            total = total
                .checked_add(*duration)
                .ok_or(PlaybackError::DurationOverflow)?;
            *duration = total;
        }
        Ok(Self { ends: durations })
    }

    pub fn duration(&self) -> Duration {
        self.ends[self.ends.len() - 1]
    }

    fn at(&self, elapsed: Duration) -> usize {
        self.ends
            .partition_point(|end| *end <= elapsed)
            .min(self.ends.len() - 1)
    }

    fn last(&self) -> usize {
        self.ends.len() - 1
    }
}

#[derive(Debug, Clone)]
pub struct Component {
    intro: Option<Clip>,
    idle: Option<Clip>,
    idle_actions: Vec<Clip>,
    idle_seed: RandomState,
}

impl Component {
    pub fn new(intro: Option<Clip>, idle: Option<Clip>) -> Result<Self, PlaybackError> {
        if intro.is_none() && idle.is_none() {
            return Err(PlaybackError::NoContent);
        }
        Ok(Self {
            intro,
            idle,
            idle_actions: Vec::new(),
            idle_seed: RandomState::new(),
        })
    }

    pub(crate) fn add_idle_action(&mut self, action: Clip) {
        self.idle_actions.push(action);
    }

    fn idle_at(&self, idle: &Clip, elapsed: Duration) -> (usize, Option<Duration>) {
        let mut nanos = elapsed.as_nanos();
        let period = idle.duration().as_nanos();
        let count = self.idle_actions.len();
        if count != 0 {
            // Each group plays every action once in a randomly rotated order.
            // Each action is assigned four full idle loops, with its position
            // chosen after loop 1, 2, or 3. Group duration stays constant even
            // with unequal action lengths, so overdue work can seek directly.
            let loops_time = 4 * period;
            let group_time = self
                .idle_actions
                .iter()
                .map(|action| loops_time + action.duration().as_nanos())
                .sum::<u128>();
            let group = nanos / group_time;
            nanos %= group_time;
            let first = (self.idle_seed.hash_one(group) % count as u64) as usize;
            for slot in 0..count {
                let action_index = (first + slot) % count;
                let action = &self.idle_actions[action_index];
                let action_time = action.duration().as_nanos();
                let block_time = loops_time + action_time;
                if nanos >= block_time {
                    nanos -= block_time;
                    continue;
                }
                let start = (1 + u128::from(self.idle_seed.hash_one((group, slot)) % 3)) * period;
                if nanos >= start && nanos < start + action_time {
                    let offset = duration_from_nanos(nanos - start);
                    let sample = action.at(offset);
                    let preceding_samples = self.idle_actions[..action_index]
                        .iter()
                        .map(|clip| clip.ends.len())
                        .sum::<usize>();
                    return (
                        idle.ends.len() + preceding_samples + sample,
                        Some(action.ends[sample] - offset),
                    );
                }
                if nanos >= start + action_time {
                    nanos -= action_time;
                }
                break;
            }
        }
        let offset = duration_from_nanos(nanos % period);
        let index = idle.at(offset);
        let next = (idle.ends.len() > 1 || count != 0).then(|| idle.ends[index] - offset);
        (index, next)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseReason {
    Hidden,
    TargetAbsent,
    Resize,
    Performance,
}

impl PauseReason {
    fn bit(self) -> u8 {
        match self {
            Self::Hidden => 1,
            Self::TargetAbsent => 2,
            Self::Resize => 4,
            Self::Performance => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Intro,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub component: usize,
    pub phase: Phase,
    pub sample: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Selection {
    pub elapsed: Duration,
    pub frames: Vec<Frame>,
    /// Delay until a sample can change. None while paused/awaiting commit, or
    /// when all remaining content is static. Caller applies its admitted rate.
    pub next_change: Option<Duration>,
}

/// Logical state only: physical frame slots and asynchronous asset requests
/// belong to Session. Sampling overdue work selects current time directly.
#[derive(Debug)]
pub struct Playback {
    components: Vec<Component>,
    intro_duration: Duration,
    elapsed: Duration,
    last_now: Duration,
    pauses: u8,
    awaiting_commit: bool,
}

impl Playback {
    pub fn new(components: Vec<Component>, now: Duration) -> Result<Self, PlaybackError> {
        if components.is_empty() || components.len() > MAX_COMPONENTS {
            return Err(PlaybackError::InvalidComponentCount);
        }
        let intro_duration = components
            .iter()
            .filter_map(|component| component.intro.as_ref())
            .map(Clip::duration)
            .max()
            .unwrap_or_default();
        Ok(Self {
            components,
            intro_duration,
            elapsed: Duration::ZERO,
            last_now: now,
            pauses: 0,
            awaiting_commit: true,
        })
    }

    pub fn is_paused(&self) -> bool {
        self.pauses != 0
    }

    pub fn is_paused_for(&self, reason: PauseReason) -> bool {
        self.pauses & reason.bit() != 0
    }

    pub fn awaiting_commit(&self) -> bool {
        self.awaiting_commit
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub(crate) fn truncate_idle_actions(&mut self, component: usize, count: usize) {
        self.components[component].idle_actions.truncate(count);
    }

    pub fn pause(&mut self, reason: PauseReason, now: Duration) -> Result<(), PlaybackError> {
        self.advance(now)?;
        self.pauses |= reason.bit();
        // Resources may be released while hidden; logical time is retained.
        self.awaiting_commit = true;
        Ok(())
    }

    pub fn resume(&mut self, reason: PauseReason, now: Duration) -> Result<(), PlaybackError> {
        if reason == PauseReason::Performance {
            return Err(PlaybackError::PerformancePauseLatched);
        }
        self.advance(now)?;
        self.pauses &= !reason.bit();
        Ok(())
    }

    /// Release the initial/resume hold only when all pause reasons are absent.
    /// Repeated acknowledgment during ordinary playback does not reset its time.
    pub fn presented(&mut self, now: Duration) -> Result<(), PlaybackError> {
        self.advance(now)?;
        if !self.is_paused() {
            self.awaiting_commit = false;
        }
        Ok(())
    }

    pub fn sample(&mut self, now: Duration) -> Result<Selection, PlaybackError> {
        self.advance(now)?;
        let mut frames = Vec::with_capacity(self.components.len());
        let mut next_change = None;
        for (index, component) in self.components.iter().enumerate() {
            let (phase, sample, next) = self.component_at(component, self.elapsed);
            frames.push(Frame {
                component: index,
                phase,
                sample,
            });
            if let Some(next) = next {
                next_change = Some(next_change.map_or(next, |old: Duration| old.min(next)));
            }
        }
        if self.is_paused() || self.awaiting_commit {
            next_change = None;
        }
        Ok(Selection {
            elapsed: self.elapsed,
            frames,
            next_change,
        })
    }

    fn advance(&mut self, now: Duration) -> Result<(), PlaybackError> {
        let delta = now
            .checked_sub(self.last_now)
            .ok_or(PlaybackError::NonMonotonicClock)?;
        if !self.is_paused() && !self.awaiting_commit {
            self.elapsed = self
                .elapsed
                .checked_add(delta)
                .ok_or(PlaybackError::DurationOverflow)?;
        }
        self.last_now = now;
        Ok(())
    }

    /// Read a future sample without advancing time or releasing a presentation hold.
    pub(crate) fn upcoming(&self, index: usize, after: Duration) -> Option<(Phase, usize)> {
        if self.is_paused() || self.awaiting_commit {
            return None;
        }
        let elapsed = self.elapsed.checked_add(after)?;
        let (phase, sample, _) = self.component_at(self.components.get(index)?, elapsed);
        Some((phase, sample))
    }

    fn component_at(
        &self,
        component: &Component,
        elapsed: Duration,
    ) -> (Phase, usize, Option<Duration>) {
        if elapsed < self.intro_duration {
            let until_idle = self.intro_duration - elapsed;
            if let Some(intro) = &component.intro {
                let index = intro.at(elapsed);
                let until_next = if index == intro.last() {
                    until_idle
                } else {
                    intro.ends[index] - elapsed
                };
                return (Phase::Intro, index, Some(until_next));
            }
            // An idle-only member waits at its first sample until the whole
            // composition enters idle; it does not run ahead of the intro.
            return (Phase::Idle, 0, Some(until_idle));
        }
        if let Some(idle) = &component.idle {
            let elapsed = elapsed - self.intro_duration;
            let (sample, next) = component.idle_at(idle, elapsed);
            (Phase::Idle, sample, next)
        } else {
            let intro = component
                .intro
                .as_ref()
                .expect("validated component has content");
            (Phase::Intro, intro.last(), None)
        }
    }
}

fn duration_from_nanos(nanos: u128) -> Duration {
    // Modulo a valid Duration cannot exceed that Duration's representable range.
    Duration::new(
        (nanos / 1_000_000_000) as u64,
        (nanos % 1_000_000_000) as u32,
    )
}

/// Positive rational fps. Comparing rates uses exact integer cross-products.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    numerator: u32,
    denominator: u32,
}

impl FrameRate {
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, PlaybackError> {
        if numerator == 0 || denominator == 0 {
            return Err(PlaybackError::InvalidRate);
        }
        let mut a = numerator;
        let mut b = denominator;
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self {
            numerator: numerator / a,
            denominator: denominator / a,
        })
    }

    /// Rounded up so a scheduler never requests more than the declared rate.
    pub fn minimum_interval(self) -> Duration {
        let nanos =
            (u64::from(self.denominator) * 1_000_000_000).div_ceil(u64::from(self.numerator));
        Duration::from_nanos(nanos)
    }

    pub(crate) fn min(self, other: Self) -> Self {
        if u64::from(self.numerator) * u64::from(other.denominator)
            <= u64::from(other.numerator) * u64::from(self.denominator)
        {
            self
        } else {
            other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateDecision {
    Ready(FrameRate),
    /// Unknown capability has no verified ceiling. A known lower ceiling is
    /// diagnostic information, not permission to silently lower the request.
    Pause {
        ceiling: Option<FrameRate>,
    },
}

/// Local admission policy. Remote conservative profiles are selected upstream
/// with notice; this function never silently reduces a local requested rate.
pub fn local_rate(
    requested: FrameRate,
    native: FrameRate,
    terminal: Option<FrameRate>,
    host_transport: Option<FrameRate>,
) -> RateDecision {
    let (Some(terminal), Some(host_transport)) = (terminal, host_transport) else {
        return RateDecision::Pause { ceiling: None };
    };
    let ceiling = native.min(terminal).min(host_transport);
    if ceiling.min(requested) == requested {
        RateDecision::Ready(requested)
    } else {
        RateDecision::Pause {
            ceiling: Some(ceiling),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }
    fn clip(durations: &[u64]) -> Clip {
        Clip::new(durations.iter().copied().map(ms).collect()).unwrap()
    }
    fn member(intro: &[u64], idle: &[u64]) -> Component {
        Component::new(
            (!intro.is_empty()).then(|| clip(intro)),
            (!idle.is_empty()).then(|| clip(idle)),
        )
        .unwrap()
    }
    fn running(components: Vec<Component>) -> Playback {
        let mut playback = Playback::new(components, Duration::ZERO).unwrap();
        playback.presented(Duration::ZERO).unwrap();
        playback
    }

    #[test]
    fn idle_action_runs_once_per_block_between_complete_loops() {
        let mut member = member(&[], &[1, 1]);
        member.add_idle_action(clip(&[1, 1, 1]));
        let mut playback = running(vec![member]);
        for block in 0..32 {
            let samples: Vec<_> = (0..11)
                .map(|step| {
                    let now = ms(block * 11 + step);
                    let expected = playback.upcoming(0, now - playback.elapsed);
                    let sample = playback.sample(now).unwrap().frames[0].sample;
                    assert_eq!(expected, Some((Phase::Idle, sample)));
                    sample
                })
                .collect();
            let start = samples.iter().position(|&sample| sample == 2).unwrap();
            assert!(matches!(start, 2 | 4 | 6));
            assert_eq!(samples[start..start + 3], [2, 3, 4]);
            for (i, sample) in samples[..start]
                .iter()
                .chain(&samples[start + 3..])
                .enumerate()
            {
                assert_eq!(*sample, i % 2);
            }
        }
    }

    #[test]
    fn unequal_idle_actions_each_play_once_per_group_with_stable_prediction() {
        let mut member = member(&[], &[1, 1]);
        member.add_idle_action(clip(&[1, 1, 1]));
        member.add_idle_action(clip(&[2, 2]));
        let seed = member.idle_seed.clone();
        let mut playback = running(vec![member]);
        // Four two-millisecond idle cycles per action plus three- and
        // four-millisecond actions. Start far into the session to test seeking.
        let group_duration = 23;
        let mut previous_end = None;
        for group in 1_000_000..1_000_032 {
            let samples: Vec<_> = (0..group_duration)
                .map(|step| {
                    let now = ms(group * group_duration + step);
                    let expected = playback.upcoming(0, now - playback.elapsed());
                    let actual = playback.sample(now).unwrap().frames[0].sample;
                    assert_eq!(expected, Some((Phase::Idle, actual)));
                    actual
                })
                .collect();
            for (sample, appearances) in [8, 8, 1, 1, 1, 2, 2].into_iter().enumerate() {
                assert_eq!(
                    samples.iter().filter(|&&index| index == sample).count(),
                    appearances
                );
            }
            let sequences = [[2, 3, 4].as_slice(), &[5, 5, 6, 6]];
            let first_action = (seed.hash_one(u128::from(group)) % 2) as usize;
            let mut cursor = 0;
            let mut first = None;
            for action in [first_action, 1 - first_action] {
                let sequence = sequences[action];
                let start = samples.iter().position(|id| id == &sequence[0]).unwrap();
                let idle_head = &samples[cursor..start];
                assert_eq!(idle_head, &[0, 1].repeat(idle_head.len() / 2));
                assert!(idle_head.len() >= if cursor == 0 { 2 } else { 4 });
                assert_eq!(&samples[start..start + sequence.len()], sequence);
                first.get_or_insert(start);
                cursor = start + sequence.len();
            }
            let idle_tail = &samples[cursor..];
            assert_eq!(idle_tail, &[0, 1].repeat(idle_tail.len() / 2));
            assert!(idle_tail.len() >= 2);
            if let Some(previous_end) = previous_end {
                assert!(group * group_duration + first.unwrap() as u64 - previous_end >= 4);
            }
            previous_end = Some(group * group_duration + cursor as u64);
        }
    }

    #[test]
    fn resumes_paused_sample_before_advancing_after_host_commit() {
        let mut playback = running(vec![member(&[100, 100, 100], &[50, 50])]);
        playback.pause(PauseReason::Hidden, ms(150)).unwrap();
        playback.resume(PauseReason::Hidden, ms(800)).unwrap();
        let frozen = playback.sample(ms(900)).unwrap();
        assert_eq!(frozen.elapsed, ms(150));
        assert_eq!(frozen.frames[0].sample, 1);
        assert_eq!(frozen.next_change, None);
        playback.presented(ms(950)).unwrap();
        assert_eq!(playback.sample(ms(999)).unwrap().frames[0].sample, 1);
        assert_eq!(playback.sample(ms(1000)).unwrap().frames[0].sample, 2);
    }

    #[test]
    fn overlapping_pause_reasons_do_not_clear_performance_failure() {
        let mut playback = running(vec![member(&[100, 100], &[50, 50])]);
        playback.pause(PauseReason::Performance, ms(70)).unwrap();
        playback.pause(PauseReason::Hidden, ms(100)).unwrap();
        playback.pause(PauseReason::Resize, ms(150)).unwrap();
        playback.pause(PauseReason::TargetAbsent, ms(200)).unwrap();
        for (reason, time) in [
            (PauseReason::Hidden, 300),
            (PauseReason::Resize, 400),
            (PauseReason::TargetAbsent, 500),
        ] {
            playback.resume(reason, ms(time)).unwrap();
        }
        playback.presented(ms(600)).unwrap();
        assert!(playback.is_paused_for(PauseReason::Performance));
        assert_eq!(playback.sample(ms(1000)).unwrap().elapsed, ms(70));
        assert_eq!(
            playback.resume(PauseReason::Performance, ms(1001)),
            Err(PlaybackError::PerformancePauseLatched)
        );
    }

    #[test]
    fn independent_bindings_keep_independent_progress() {
        let members = vec![member(&[100, 100, 100], &[50, 50])];
        let mut first = running(members.clone());
        let mut second = running(members);
        first.pause(PauseReason::TargetAbsent, ms(80)).unwrap();
        assert_eq!(first.sample(ms(250)).unwrap().frames[0].sample, 0);
        assert_eq!(second.sample(ms(250)).unwrap().frames[0].sample, 2);
    }

    #[test]
    fn composition_waits_for_longest_intro_then_loops_each_idle_period() {
        let mut playback = running(vec![
            member(&[50, 50], &[20, 20]),
            member(&[100, 100], &[30, 30]),
        ]);
        let during = playback.sample(ms(150)).unwrap();
        assert_eq!(
            during.frames,
            vec![
                Frame {
                    component: 0,
                    phase: Phase::Intro,
                    sample: 1
                },
                Frame {
                    component: 1,
                    phase: Phase::Intro,
                    sample: 1
                }
            ]
        );
        assert_eq!(during.next_change, Some(ms(50)));
        let idle = playback.sample(ms(225)).unwrap();
        assert_eq!(
            idle.frames[0],
            Frame {
                component: 0,
                phase: Phase::Idle,
                sample: 1
            }
        );
        assert_eq!(
            idle.frames[1],
            Frame {
                component: 1,
                phase: Phase::Idle,
                sample: 0
            }
        );
        let wrapped = playback.sample(ms(245)).unwrap();
        assert_eq!(wrapped.frames[0].sample, 0);
        assert_eq!(wrapped.frames[1].sample, 1);
    }

    #[test]
    fn upload_prediction_never_advances_or_unpauses_playback() {
        let mut playback = running(vec![member(&[10, 10], &[5, 5])]);
        assert_eq!(playback.sample(ms(8)).unwrap().frames[0].sample, 0);
        assert_eq!(playback.upcoming(0, ms(2)), Some((Phase::Intro, 1)));
        assert_eq!(playback.upcoming(0, ms(12)), Some((Phase::Idle, 0)));
        assert_eq!(playback.sample(ms(9)).unwrap().frames[0].sample, 0);
        playback.pause(PauseReason::TargetAbsent, ms(9)).unwrap();
        assert_eq!(playback.upcoming(0, ms(2)), None);
        playback.resume(PauseReason::TargetAbsent, ms(100)).unwrap();
        assert_eq!(playback.upcoming(0, ms(2)), None);
        playback.presented(ms(110)).unwrap();
        assert_eq!(playback.upcoming(0, ms(1)), Some((Phase::Intro, 1)));
    }

    #[test]
    fn overdue_deadlines_select_current_sample_without_catchup() {
        let mut playback = running(vec![member(&[10, 10], &[5, 5, 5])]);
        let current = playback.sample(ms(1_000_012)).unwrap();
        assert_eq!(
            current.frames[0],
            Frame {
                component: 0,
                phase: Phase::Idle,
                sample: 0
            }
        );
        assert_eq!(current.next_change, Some(ms(3)));
    }

    #[test]
    fn long_static_sample_sleeps_until_content_changes_and_single_sample_idles_sleep_forever() {
        let mut playback = running(vec![member(&[], &[5_000, 20])]);
        assert_eq!(playback.sample(ms(1)).unwrap().next_change, Some(ms(4_999)));
        let mut still = running(vec![member(&[], &[10])]);
        assert_eq!(still.sample(ms(1_000_000)).unwrap().next_change, None);
    }

    #[test]
    fn initial_upload_and_pause_do_not_consume_intro_time() {
        let mut playback = Playback::new(vec![member(&[100, 100], &[])], Duration::ZERO).unwrap();
        assert!(playback.awaiting_commit());
        assert_eq!(playback.sample(ms(500)).unwrap().elapsed, Duration::ZERO);
        playback.pause(PauseReason::Resize, ms(600)).unwrap();
        playback.presented(ms(700)).unwrap();
        playback.resume(PauseReason::Resize, ms(800)).unwrap();
        assert_eq!(playback.sample(ms(900)).unwrap().elapsed, Duration::ZERO);
        playback.presented(ms(1000)).unwrap();
        assert_eq!(playback.sample(ms(1050)).unwrap().elapsed, ms(50));
        assert_eq!(playback.sample(ms(1250)).unwrap().next_change, None);
    }

    #[test]
    fn completed_intro_holds_last_frame_across_hide_and_resume() {
        let mut playback = running(vec![member(&[50, 50], &[])]);
        assert_eq!(playback.sample(ms(99)).unwrap().next_change, Some(ms(1)));
        let finished = playback.sample(ms(100)).unwrap();
        assert_eq!(finished.frames[0].phase, Phase::Intro);
        assert_eq!(finished.frames[0].sample, 1);
        assert_eq!(finished.next_change, None);
        assert_eq!(playback.sample(ms(500)).unwrap().frames, finished.frames);

        playback.pause(PauseReason::TargetAbsent, ms(500)).unwrap();
        let hidden = playback.sample(ms(1000)).unwrap();
        assert_eq!(hidden.frames, finished.frames);
        assert_eq!(hidden.elapsed, ms(500));
        assert!(playback.is_paused());
        assert!(playback.awaiting_commit());
        playback
            .resume(PauseReason::TargetAbsent, ms(1500))
            .unwrap();
        assert!(playback.awaiting_commit());
        assert_eq!(playback.sample(ms(2000)).unwrap(), hidden);
        // Only the timeline's presentation acknowledgment is simulated here;
        // retaining the last sample does not authorize any terminal output.
        playback.presented(ms(2000)).unwrap();
        let resumed = playback.sample(ms(2500)).unwrap();
        assert_eq!(resumed.frames, finished.frames);
        assert_eq!(resumed.next_change, None);
        assert!(!playback.awaiting_commit());
    }

    #[test]
    fn validates_empty_zero_overflow_and_component_limits() {
        assert!(matches!(Clip::new(vec![]), Err(PlaybackError::EmptyClip)));
        assert!(matches!(
            Clip::new(vec![Duration::ZERO]),
            Err(PlaybackError::ZeroDuration)
        ));
        assert!(matches!(
            Clip::new(vec![Duration::MAX, ms(1)]),
            Err(PlaybackError::DurationOverflow)
        ));
        assert!(matches!(
            Clip::new(vec![ms(1); MAX_SAMPLES + 1]),
            Err(PlaybackError::TooManySamples)
        ));
        assert!(matches!(
            Component::new(None, None),
            Err(PlaybackError::NoContent)
        ));
        assert!(matches!(
            Playback::new(vec![], ms(0)),
            Err(PlaybackError::InvalidComponentCount)
        ));
        assert!(matches!(
            Playback::new(vec![member(&[], &[1]); 9], ms(0)),
            Err(PlaybackError::InvalidComponentCount)
        ));
    }

    #[test]
    fn backwards_time_rejected_without_modifying_progress() {
        let mut playback = running(vec![member(&[100, 100], &[50, 50])]);
        let before = playback.sample(ms(80)).unwrap();
        assert_eq!(
            playback.sample(ms(79)),
            Err(PlaybackError::NonMonotonicClock)
        );
        assert_eq!(playback.sample(ms(80)).unwrap(), before);
    }

    #[test]
    fn rational_rate_limits_are_exact_and_do_not_silently_reduce_requests() {
        let rate = |n, d| FrameRate::new(n, d).unwrap();
        assert_eq!(rate(240, 2), rate(120, 1));
        assert_eq!(
            rate(120, 1).minimum_interval(),
            Duration::from_nanos(8_333_334)
        );
        assert_eq!(
            local_rate(
                rate(60, 1),
                rate(120, 1),
                Some(rate(120, 1)),
                Some(rate(60, 1))
            ),
            RateDecision::Ready(rate(60, 1))
        );
        assert_eq!(
            local_rate(
                rate(120, 1),
                rate(60, 1),
                Some(rate(120, 1)),
                Some(rate(120, 1))
            ),
            RateDecision::Pause {
                ceiling: Some(rate(60, 1))
            }
        );
        assert_eq!(
            local_rate(rate(60, 1), rate(120, 1), None, Some(rate(120, 1))),
            RateDecision::Pause { ceiling: None }
        );
        assert_eq!(FrameRate::new(0, 1), Err(PlaybackError::InvalidRate));
        assert_eq!(FrameRate::new(1, 0), Err(PlaybackError::InvalidRate));
    }
}
