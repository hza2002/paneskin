//! Bounded experimental terminal predictions, never display authorization.
//!
//! The model starts with unknown real cells. Resize, unsupported syntax, Unicode
//! width differences and missing damage callbacks remain explicit limitations.
//! Original application bytes are forwarded independently of this prediction.

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use crate::framing::StreamBoundary;
use crate::framing::SynchronizedUpdate;

// Admission limits for this laboratory, not user-facing resource guarantees.
pub(crate) const MAX_ROWS: u16 = 200;
pub(crate) const MAX_COLUMNS: u16 = 500;
pub(crate) const MAX_CELLS: usize = 20_000;
pub(crate) const MAX_FEED: usize = 16 * 1024;
pub(crate) const PARSE_CHUNK: usize = 16;
pub(crate) const MAX_REPEAT: u64 = 256;
pub(crate) const MAX_ADVANCE_TIME: Duration = Duration::from_millis(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisableReason {
    Geometry,
    FeedLimit,
    WorkLimit,
    TimeLimit,
    CounterOverflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uncertainty(u8);
impl Uncertainty {
    pub const INITIAL_SCREEN: Self = Self(1);
    pub const RESIZED: Self = Self(2);
    pub const UNSUPPORTED: Self = Self(4);
    pub const NON_ASCII: Self = Self(8);
    // Callback coverage omits some APC/DCS and filtered control semantics. A
    // clean callback record is not proof that every screen action was modeled.
    pub const PARSER_GAPS: Self = Self(16);

    fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[derive(Default)]
struct Limitations {
    unsupported: bool,
}
impl vt100::Callbacks for Limitations {
    fn unhandled_char(&mut self, _: &mut vt100::Screen, _: char) {
        self.unsupported = true;
    }
    fn unhandled_control(&mut self, _: &mut vt100::Screen, _: u8) {
        self.unsupported = true;
    }
    fn unhandled_escape(&mut self, _: &mut vt100::Screen, _: Option<u8>, _: Option<u8>, _: u8) {
        self.unsupported = true;
    }
    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        _: Option<u8>,
        _: Option<u8>,
        _: &[&[u16]],
        _: char,
    ) {
        self.unsupported = true;
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, _: &[&[u8]]) {
        self.unsupported = true;
    }
    fn resize(&mut self, _: &mut vt100::Screen, _: (u16, u16)) {
        // A requested outer-window resize is not an observed geometry change.
        self.unsupported = true;
    }
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, _: bool) {
        // Zero retained history cannot recreate discarded content on resize.
        self.unsupported = true;
    }
}

// Use the exact parser version, feature profile and input chunks used inside
// vt100. A different parser's recovery rules cannot safely preflight grid work.
#[derive(Default)]
struct RepeatAdmission {
    max_repeat: u16,
}
impl vte::Perform for RepeatAdmission {
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        _: bool,
        final_char: char,
    ) {
        if intermediates.is_empty() && final_char == 'b' {
            // Match vt100's canonicalize_params_1, including omitted/zero and
            // subparameters. Unknown/malformed input recovers in this same vte.
            let count = params
                .iter()
                .next()
                .and_then(|p| p.first())
                .copied()
                .unwrap_or(0)
                .max(1);
            self.max_repeat = self.max_repeat.max(count);
        }
    }
}

/// An independently owned, bounded screen predictor.
///
/// The owner feeds original application bytes and resize events. Adapters borrow
/// only `PredictionView`; they cannot mutate the owner's model through that view.
/// A prediction, including a complete syntax boundary, never grants display rights.
pub struct TerminalObservation {
    boundary: StreamBoundary,
    model: Option<vt100::Parser<Limitations>>,
    epoch: u64,
    observed_bytes: u64,
    preflight: vte::Parser,
    uncertainty: Uncertainty,
    disabled: Option<DisableReason>,
}
impl TerminalObservation {
    pub fn new(rows: u16, columns: u16) -> Self {
        let model = geometry(rows, columns).map(|(rows, columns)| {
            vt100::Parser::new_with_callbacks(rows, columns, 0, Limitations::default())
        });
        let disabled = model.is_none().then_some(DisableReason::Geometry);
        Self {
            boundary: StreamBoundary::new(),
            model,
            epoch: 0,
            observed_bytes: 0,
            preflight: vte::Parser::new(),
            uncertainty: Uncertainty(Uncertainty::INITIAL_SCREEN.0 | Uncertainty::PARSER_GAPS.0),
            disabled,
        }
    }

    pub(crate) fn new_tmux(rows: u16, columns: u16) -> Self {
        let mut observation = Self::new(rows, columns);
        observation.boundary = StreamBoundary::with_sync_disabled();
        observation
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        let started = Instant::now();
        self.advance_with_clock(bytes, || started.elapsed());
    }

    /// Feed bytes with a caller-supplied elapsed clock for controlled replay.
    ///
    /// The trusted clock must report monotonically increasing (or equal)
    /// durations since this call began. Live callers should use [Self::advance]
    /// for the real elapsed budget. Each chunk is non-preemptible.
    pub fn advance_with_clock(&mut self, bytes: &[u8], mut elapsed: impl FnMut() -> Duration) {
        let Some(position) = self.observed_bytes.checked_add(bytes.len() as u64) else {
            self.disable(DisableReason::CounterOverflow);
            self.boundary.advance(bytes);
            return;
        };
        self.observed_bytes = position;
        if bytes.len() > MAX_FEED {
            self.disable(DisableReason::FeedLimit);
        }
        if !bytes.is_ascii() {
            // This includes UTF-8/combining/ZWJ/C1 ambiguity, without pretending
            // to implement a second width/Unicode model or lossless graphemes.
            self.uncertainty.insert(Uncertainty::NON_ASCII);
        }
        let mut remaining = bytes;
        while !remaining.is_empty() {
            if self.model.is_none() {
                self.boundary.advance(remaining);
                break;
            }
            if elapsed() >= MAX_ADVANCE_TIME {
                self.disable(DisableReason::TimeLimit);
                self.boundary.advance(remaining);
                break;
            }
            let length = remaining.len().min(PARSE_CHUNK);
            let (chunk, tail) = remaining.split_at(length);
            self.boundary.advance(chunk);
            let mut admission = RepeatAdmission::default();
            self.preflight.advance(&mut admission, chunk);
            if u64::from(admission.max_repeat) > MAX_REPEAT {
                self.disable(DisableReason::WorkLimit);
            }
            if let Some(model) = &mut self.model {
                model.process(chunk);
                if model.callbacks().unsupported {
                    self.uncertainty.insert(Uncertainty::UNSUPPORTED);
                }
            }
            remaining = tail;
            if self.model.is_some() && elapsed() >= MAX_ADVANCE_TIME {
                self.disable(DisableReason::TimeLimit);
            }
        }
    }

    pub fn resize(&mut self, rows: u16, columns: u16) {
        self.uncertainty.insert(Uncertainty::RESIZED);
        let Some(epoch) = self.epoch.checked_add(1) else {
            self.disable(DisableReason::CounterOverflow);
            return;
        };
        self.epoch = epoch;
        let Some((rows, columns)) = geometry(rows, columns) else {
            self.disable(DisableReason::Geometry);
            return;
        };
        if let Some(model) = &mut self.model {
            model.set_size(rows, columns);
        }
    }

    fn disable(&mut self, reason: DisableReason) {
        self.model = None;
        self.uncertainty.insert(Uncertainty::UNSUPPORTED);
        // A valid later resize does not reconstruct lost stream state.
        self.disabled.get_or_insert(reason);
    }

    pub(crate) fn is_ground(&self) -> bool {
        self.boundary.is_ground()
    }

    pub(crate) fn synchronized_update(&self) -> SynchronizedUpdate {
        self.boundary.synchronized_update()
    }

    pub fn status(&self) -> PredictionStatus {
        PredictionStatus {
            epoch: self.epoch,
            observed_bytes: self.observed_bytes,
            uncertainty: self.uncertainty,
            disabled: self.disabled,
        }
    }

    pub fn view(&self) -> Option<PredictionView<'_>> {
        self.model.as_ref().map(|model| PredictionView {
            screen: model.screen(),
            status: self.status(),
            syntax_complete: self.boundary.is_ground(),
            synchronized_update: self.boundary.synchronized_update(),
        })
    }
}

impl Default for TerminalObservation {
    fn default() -> Self {
        Self::new(24, 80)
    }
}

fn geometry(rows: u16, columns: u16) -> Option<(NonZeroU16, NonZeroU16)> {
    if rows > MAX_ROWS
        || columns > MAX_COLUMNS
        || usize::from(rows) * usize::from(columns) > MAX_CELLS
    {
        return None;
    }
    Some((NonZeroU16::new(rows)?, NonZeroU16::new(columns)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PredictionStatus {
    pub epoch: u64,
    pub observed_bytes: u64,
    pub uncertainty: Uncertainty,
    pub disabled: Option<DisableReason>,
}

/// A model view with unknown damage; no field certifies real cells or safe space.
pub struct PredictionView<'a> {
    screen: &'a vt100::Screen,
    status: PredictionStatus,
    syntax_complete: bool,
    synchronized_update: SynchronizedUpdate,
}
impl<'a> PredictionView<'a> {
    /// Metadata accompanies this borrowed prediction, never terminal truth.
    pub fn status(&self) -> PredictionStatus {
        self.status
    }
    /// A syntax boundary alone does not authorize rendering or replacement.
    pub fn syntax_complete(&self) -> bool {
        self.syntax_complete
    }
    pub fn synchronized_update(&self) -> SynchronizedUpdate {
        self.synchronized_update
    }

    pub fn rows(&self) -> u16 {
        self.screen.size().0.get()
    }
    pub fn columns(&self) -> u16 {
        self.screen.size().1.get()
    }
    pub fn cursor(&self) -> (u16, u16) {
        self.screen.cursor_position()
    }
    /// Whether printing wrapped this row onto the following row.
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.screen.row_wrapped(row)
    }
    pub fn alternate(&self) -> bool {
        self.screen.alternate_screen()
    }
    /// Ordinary single-column whitespace with default modeled attributes.
    /// Unsupported effects, inherited modes and real-cell trust remain unknown;
    /// this predicate is a candidate filter, never display authorization.
    pub fn plain_blank(&self, row: u16, column: u16) -> bool {
        self.screen.cell(row, column).is_some_and(|cell| {
            !cell.is_wide()
                && !cell.is_wide_continuation()
                && matches!(cell.contents(), "" | " ")
                && cell.fgcolor() == vt100::Color::Default
                && cell.bgcolor() == vt100::Color::Default
                && !cell.bold()
                && !cell.dim()
                && !cell.italic()
                && !cell.underline()
                && !cell.inverse()
        })
    }
    pub fn cell(&self, row: u16, column: u16) -> Option<PredictedCell<'a>> {
        self.screen.cell(row, column).map(|cell| PredictedCell {
            text: if cell.is_wide_continuation() {
                ""
            } else if cell.contents().is_empty() {
                " "
            } else {
                cell.contents()
            },
            width: if cell.is_wide_continuation() {
                0
            } else if cell.is_wide() {
                2
            } else {
                1
            },
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct PredictedCell<'a> {
    pub text: &'a str,
    pub width: u8,
}

#[cfg(test)]
#[path = "observation_fixtures.rs"]
mod fixtures;

#[cfg(test)]
mod tests {
    use super::*;

    impl TerminalObservation {
        fn advance_unlimited(&mut self, bytes: &[u8]) {
            self.advance_with_clock(bytes, || Duration::ZERO);
        }
    }

    fn cells(model: &TerminalObservation) -> Vec<(String, u8)> {
        let view = model.view().unwrap();
        (0..view.rows())
            .flat_map(|row| {
                let view = &view;
                (0..view.columns()).map(move |column| {
                    let cell = view.cell(row, column).unwrap();
                    (cell.text.to_string(), cell.width)
                })
            })
            .collect()
    }

    #[test]
    fn plain_blank_uses_modeled_width_and_attributes_without_clearing_uncertainty() {
        let mut model = TerminalObservation::new(12, 40);
        assert!(model.view().unwrap().plain_blank(0, 0));
        for input in [
            "X",
            "中",
            " \u{301}",
            "\x1b[31m ",
            "\x1b[41m ",
            "\x1b[1m ",
            "\x1b[2m ",
            "\x1b[3m ",
            "\x1b[4m ",
            "\x1b[7m ",
        ] {
            model.advance_unlimited(b"\x1b[0m\x1b[2J\x1b[H");
            model.advance_unlimited(input.as_bytes());
            assert!(!model.view().unwrap().plain_blank(0, 0), "{input:?}");
        }
        model.advance_unlimited(b"\x1b[0m\x1b[2J\x1b[H ");
        let view = model.view().unwrap();
        assert!(view.plain_blank(0, 0));
        assert!(!view.plain_blank(12, 0));
        assert!(
            view.status()
                .uncertainty
                .contains(Uncertainty::INITIAL_SCREEN)
        );
    }

    #[test]
    fn predictions_are_fragmentation_invariant_but_never_initially_known() {
        let input = "A中🙂e\u{301}\x1b[2;3H\x1b[?1049hALT\x1b[?2026hX\x1b[?2026l".as_bytes();
        let mut whole = TerminalObservation::new(12, 40);
        whole.advance_unlimited(input);
        for chunk in [1, 7] {
            let mut split = TerminalObservation::new(12, 40);
            for bytes in input.chunks(chunk) {
                split.advance_unlimited(bytes);
            }
            assert_eq!(cells(&split), cells(&whole));
            assert_eq!(
                split.view().unwrap().cursor(),
                whole.view().unwrap().cursor()
            );
            assert_eq!(
                split.view().unwrap().alternate(),
                whole.view().unwrap().alternate()
            );
            assert_eq!(split.status(), whole.status());
        }
        assert!(
            whole
                .status()
                .uncertainty
                .contains(Uncertainty::INITIAL_SCREEN)
        );
        assert!(whole.status().uncertainty.contains(Uncertainty::NON_ASCII));
        assert!(
            whole
                .status()
                .uncertainty
                .contains(Uncertainty::UNSUPPORTED)
        );
    }

    #[test]
    fn geometry_and_feed_limits_latch_model_loss_without_losing_framing() {
        for (rows, columns) in [(0, 80), (24, 0), (201, 80), (24, 501), (200, 101)] {
            let mut model = TerminalObservation::new(rows, columns);
            assert!(model.view().is_none());
            assert_eq!(model.status().disabled, Some(DisableReason::Geometry));
            model.resize(24, 80);
            model.advance_unlimited(b"\x1b[?2026h");
            assert!(model.view().is_none());
            assert_eq!(model.synchronized_update(), SynchronizedUpdate::Enabled);
        }
        let mut model = TerminalObservation::default();
        model.advance_unlimited(&vec![b'A'; MAX_FEED + 1]);
        assert!(model.view().is_none());
        assert_eq!(model.status().disabled, Some(DisableReason::FeedLimit));
        assert_eq!(model.status().observed_bytes, (MAX_FEED + 1) as u64);
    }

    #[test]
    fn resize_invalidates_predictions_before_retaining_model_state() {
        let mut model = TerminalObservation::new(30, 100);
        model.advance_unlimited(b"text");
        model.resize(24, 70);
        let view = model.view().unwrap();
        assert_eq!((view.rows(), view.columns()), (24, 70));
        assert_eq!(model.status().epoch, 1);
        assert!(model.status().uncertainty.contains(Uncertainty::RESIZED));
        assert!(
            model
                .status()
                .uncertainty
                .contains(Uncertainty::INITIAL_SCREEN)
        );
        model.resize(200, 200);
        assert!(model.view().is_none());
        assert_eq!(model.status().epoch, 2);
        assert_eq!(model.status().disabled, Some(DisableReason::Geometry));
    }

    #[test]
    fn long_control_strings_keep_bounded_parsers_and_complete_framing() {
        for prefix in [
            b"\x1b]2;".as_slice(),
            b"\x1bPq",
            b"\x1b_",
            b"\x1b^",
            b"\x1bX",
        ] {
            let mut model = TerminalObservation::default();
            model.advance_unlimited(prefix);
            for _ in 0..64 {
                model.advance_unlimited(&[b'x'; MAX_FEED]);
                assert!(!model.is_ground());
            }
            model.advance_unlimited(b"\x1b\\");
            assert!(model.is_ground());
            assert!(model.view().is_some());
            assert!(
                model
                    .status()
                    .uncertainty
                    .contains(Uncertainty::INITIAL_SCREEN)
            );
        }
    }

    #[test]
    fn repeat_admission_precedes_grid_work_at_every_fragmentation() {
        for input in [
            b"A\x1b[65535b".as_slice(),
            b"A\x1b[999999999999999999999999999999b",
        ] {
            for chunk_size in [1, 7, input.len()] {
                let mut model = TerminalObservation::new(40, 500);
                for bytes in input.chunks(chunk_size) {
                    model.advance_unlimited(bytes);
                }
                assert!(model.view().is_none());
                assert_eq!(model.status().disabled, Some(DisableReason::WorkLimit));
                assert!(model.is_ground());
                assert_eq!(model.status().observed_bytes, input.len() as u64);
            }
        }
        let input = b"A\x1b[200b\x1b[200b";
        let mut whole = TerminalObservation::new(40, 500);
        whole.advance_unlimited(input);
        let mut split = TerminalObservation::new(40, 500);
        for byte in input {
            split.advance_unlimited(std::slice::from_ref(byte));
        }
        assert_eq!(cells(&whole), cells(&split));
        assert_eq!(whole.status(), split.status());
        assert!(whole.view().is_some());

        // Preflight may reject a whole batch before earlier callbacks run.
        // Once the model is lost, callback coverage is unknown for every split.
        let input = b"\x1b[999zA\x1b[65535b";
        let mut whole = TerminalObservation::default();
        whole.advance_unlimited(input);
        let mut split = TerminalObservation::default();
        for byte in input {
            split.advance_unlimited(std::slice::from_ref(byte));
        }
        assert_eq!(whole.status(), split.status());
    }

    #[test]
    fn malformed_utf8_cannot_hide_repeat_work_from_admission() {
        let mut model = TerminalObservation::new(40, 500);
        model.advance_unlimited(b"A\xc2\x1b[65535b");
        assert_eq!(model.status().disabled, Some(DisableReason::WorkLimit));
        assert!(model.view().is_none());
    }

    #[test]
    fn elapsed_budget_stops_grid_work_but_keeps_stream_framing() {
        let input = [
            b"A".as_slice(),
            b"\x1b[2J".repeat(200).as_slice(),
            b"\x1b[?2026h",
        ]
        .concat();
        let mut model = TerminalObservation::new(40, 500);
        let mut calls = 0;
        model.advance_with_clock(&input, || {
            calls += 1;
            if calls == 1 {
                Duration::ZERO
            } else {
                MAX_ADVANCE_TIME
            }
        });
        assert_eq!(calls, 2, "no next grid chunk after the deadline");
        assert_eq!(model.status().disabled, Some(DisableReason::TimeLimit));
        assert_eq!(model.status().observed_bytes, input.len() as u64);
        assert!(model.view().is_none());
        assert!(model.is_ground());
        assert_eq!(model.synchronized_update(), SynchronizedUpdate::Enabled);
        model.resize(24, 80);
        model.advance_unlimited(b"\x1b[?2026l");
        assert!(model.view().is_none());
        assert_eq!(model.status().disabled, Some(DisableReason::TimeLimit));
        assert_eq!(model.synchronized_update(), SynchronizedUpdate::Disabled);

        let mut model = TerminalObservation::default();
        model.advance_with_clock(b"before work", || MAX_ADVANCE_TIME);
        assert!(model.view().is_none());
        assert_eq!(model.status().disabled, Some(DisableReason::TimeLimit));
    }

    #[test]
    fn repeat_subparameters_use_the_same_canonical_count_as_vt100() {
        for bytes in [b"A\x1b[1:65535b".as_slice(), b"A\x1b[0b", b"A\x1b[b"] {
            let mut model = TerminalObservation::default();
            model.advance_unlimited(bytes);
            let view = model.view().unwrap();
            assert_eq!(view.cursor(), (0, 2));
            assert_eq!(view.cell(0, 0).unwrap().text, "A");
            assert_eq!(view.cell(0, 1).unwrap().text, "A");
        }
    }
}
