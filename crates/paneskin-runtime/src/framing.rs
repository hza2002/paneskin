//! Experimental streaming syntax boundaries, backed by vtparse's state machine.
//!
//! `is_ground` describes this parser, not a safe/authorized terminal write point.
//! Actual terminal codec compatibility, synchronized-update transactions, query
//! ownership and region authorization require independent validation. This module
//! makes no terminal-interoperability claim. Session observes received and written
//! application output separately in graphics-lab builds, without authorizing writes.
//!
//! The dependency must use `default-features = false, features = ["no_std"]`.
//! In that configuration vtparse stores at most 1024 OSC bytes internally and
//! discards APC payloads. It does not store a copy of the application byte stream.
//! Enabling vtparse's std/alloc features changes its buffering properties.

use vtparse::{CsiParam, VTActor, VTParser};

const ESC: u8 = 0x1b;

/// In vtparse 0.7 ground, non-ESC ASCII only triggers print/execute and
/// stays in ground. Both framing observers ignore those callbacks.
/// This does not apply to grid prediction or its work preflight.
pub(crate) fn plain_ascii_run(bytes: &[u8]) -> bool {
    let plain = |&byte: &u8| byte.is_ascii() & (byte != ESC);
    // Reject empty input, a leading ESC or a non-ASCII lead byte before scanning.
    // Include the first byte in the fold so vector-sized runs stay whole.
    bytes.first().is_some_and(plain) && bytes.iter().fold(true, |ok, byte| ok & plain(byte))
}

/// Maintains syntax state across arbitrary input slices without producing output.
/// Unknown/incomplete sequences are never forcibly reset to claim ground state.
pub struct StreamBoundary {
    parser: VTParser,
    updates: UpdateObserver,
}

/// Observed DEC mode 2026, not a claim about the terminal's actual display.
/// Unknown and Enabled both block any future decoration admission. Disabled
/// alone does not authorize a write or establish screen/region trust. A later
/// explicit reset can establish Disabled for DEC 2026 without resolving unknown
/// effects of earlier DCS/passthrough; those require separate trust tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SynchronizedUpdate {
    #[default]
    Unknown,
    Enabled,
    Disabled,
}

#[derive(Default)]
struct UpdateObserver {
    state: SynchronizedUpdate,
    alternate: bool,
    alternate_entries: u64,
}

impl StreamBoundary {
    pub fn new() -> Self {
        Self {
            parser: VTParser::new(),
            updates: UpdateObserver::default(),
        }
    }

    /// The controlling pane's synchronized-output flag was checked before
    /// spawning the application. No terminal output is emitted to seed it.
    pub(crate) fn with_sync_disabled() -> Self {
        Self {
            parser: VTParser::new(),
            updates: UpdateObserver {
                state: SynchronizedUpdate::Disabled,
                ..UpdateObserver::default()
            },
        }
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        if self.parser.is_ground() && plain_ascii_run(bytes) {
            return;
        }
        for &byte in bytes {
            if byte == ESC && !self.parser.is_ground() {
                // vtparse 0.7 consumes the first invalid UTF-8 byte, even
                // ESC, returning to Ground or OscString. tmux processes that
                // ESC. Replay it in this observer only. From every other
                // state ESC enters Escape, where another ESC is a no-op.
                self.parser.parse_byte(ESC, &mut self.updates);
            }
            self.parser.parse_byte(byte, &mut self.updates);
        }
    }

    pub fn synchronized_update(&self) -> SynchronizedUpdate {
        self.updates.state
    }

    /// Only a reason to withhold graphics. This counter cannot authorize a
    /// draw, even when the screen predictor agrees about the active screen.
    pub(crate) fn alternate_entries(&self) -> u64 {
        self.updates.alternate_entries
    }

    /// Whether vtparse has no pending UTF-8/control-sequence syntax state.
    /// This alone cannot authorize inserting bytes into a real terminal stream.
    pub fn is_ground(&self) -> bool {
        self.parser.is_ground()
    }
}

impl Default for StreamBoundary {
    fn default() -> Self {
        Self::new()
    }
}

// No screen model, replies, logs or payload collection. The APC callback is
// absent from the no_std VTActor interface; APC framing still updates is_ground.
impl VTActor for UpdateObserver {
    fn print(&mut self, _: char) {}
    fn execute_c0_or_c1(&mut self, _: u8) {}
    fn dcs_hook(&mut self, _: u8, _: &[i64], _: &[u8], _: bool) {
        // Legacy synchronized-output protocols and nested passthrough are not
        // interpreted. Do not infer a known mode from their framing alone.
        self.state = SynchronizedUpdate::Unknown;
    }
    fn dcs_put(&mut self, _: u8) {}
    fn dcs_unhook(&mut self) {}
    fn esc_dispatch(&mut self, _: &[i64], _: &[u8], _: bool, byte: u8) {
        if byte == b'c' {
            self.state = SynchronizedUpdate::Unknown;
        }
    }
    fn csi_dispatch(&mut self, params: &[CsiParam], truncated: bool, byte: u8) {
        // vtparse 0.7.0 keeps MAX_PARAMS private and does not reliably
        // expose parameter-array overflow via `truncated`.
        const VTPARSE_MAX_PARAMS: usize = 32;
        let incomplete = truncated || params.len() >= VTPARSE_MAX_PARAMS;
        let private = params.first() == Some(&CsiParam::P(b'?'));
        // tmux also processes switches in lists with omitted modes. A full
        // array can hide one. Count possible entries conservatively, even
        // if this list cannot establish a trusted synchronization state.
        if private
            && matches!(byte, b'h' | b'l')
            && (incomplete
                || params
                    .iter()
                    .any(|p| matches!(p, CsiParam::Integer(47 | 1047 | 1049))))
        {
            let set = byte == b'h';
            if set && !self.alternate {
                self.alternate_entries += 1;
            }
            self.alternate = set;
        }
        if incomplete {
            self.state = SynchronizedUpdate::Unknown;
            return;
        }
        if !private {
            return;
        }
        if byte == b'r' {
            // Restoring saved private modes may restore 2026; no saved-mode
            // model is maintained here, including an omitted/all-mode list.
            self.state = SynchronizedUpdate::Unknown;
            return;
        }
        if !matches!(byte, b'h' | b'l') {
            return;
        }
        let values = &params[1..];
        let well_formed = !values.is_empty()
            && values.len() % 2 == 1
            && values.iter().enumerate().all(|(index, param)| {
                if index % 2 == 0 {
                    matches!(param, CsiParam::Integer(value) if *value >= 0 && *value < i64::MAX)
                } else {
                    *param == CsiParam::P(b';')
                }
            });
        if !well_formed {
            self.state = SynchronizedUpdate::Unknown;
        } else if values.contains(&CsiParam::Integer(2026)) {
            self.state = if byte == b'h' {
                SynchronizedUpdate::Enabled
            } else {
                SynchronizedUpdate::Disabled
            };
        }
    }
    fn osc_dispatch(&mut self, _: &[&[u8]]) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_sync_reset_cannot_hide_a_tmux_screen_switch() {
        // Both tmux builds accept omitted fields and mode lists longer
        // than vtparse's storage. Keep synchronization evidence separate.
        for mode in [
            ";1049",
            "1049;",
            "47",
            "1047",
            &format!("{}1049", "25;".repeat(16)),
        ] {
            for (exit, enter) in [(mode, "1049"), ("1049", mode)] {
                let mut boundary = StreamBoundary::new();
                let wire = format!("\x1b[?1049h\x1b[?{exit}l\x1b[?{enter}h\x1b[?2026l");
                for byte in wire.as_bytes() {
                    boundary.advance(std::slice::from_ref(byte));
                }
                assert_eq!(boundary.synchronized_update(), SynchronizedUpdate::Disabled);
                assert_eq!(boundary.alternate_entries(), 2, "{wire:?}");
            }
        }
    }

    #[test]
    fn an_interrupted_utf8_sequence_cannot_swallow_a_screen_or_sync_change() {
        for context in [b"".as_slice(), b"\x1b]2;title"] {
            for character in ["é", "中", "🙂"] {
                for end in 1..character.len() {
                    let prefix = &character.as_bytes()[..end];
                    let wire = [
                        b"\x1b[?1049h".as_slice(),
                        context,
                        prefix,
                        b"\x1b[?1049l",
                        context,
                        prefix,
                        b"\x1b[?1049h",
                        context,
                        prefix,
                        b"\x1b[?2026h",
                    ]
                    .concat();
                    for split in 0..=wire.len() {
                        let mut boundary = StreamBoundary::with_sync_disabled();
                        boundary.advance(&wire[..split]);
                        if wire[..split].ends_with(b"\x1b") {
                            assert!(!boundary.is_ground(), "lost ESC at {split}");
                        }
                        boundary.advance(&wire[split..]);
                        assert_eq!(boundary.alternate_entries(), 2);
                        assert_eq!(boundary.synchronized_update(), SynchronizedUpdate::Enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn alternate_entries_survive_chunking_and_ignore_nested_entry_and_ordinary_redraw() {
        let initial = b"\x1b[?1049l\x1b[?1049h\x1b[2J\x1b[?1049h\x1b]2;[?1049l\x07\x1b[?1049h";
        let reenter = b"\x1b[?1049l\x1b[?25;1049;2026h\x1b[?2026l";
        for split in 0..=reenter.len() {
            let mut boundary = StreamBoundary::new();
            boundary.advance(initial);
            assert_eq!(boundary.alternate_entries(), 1);
            boundary.advance(&reenter[..split]);
            boundary.advance(&reenter[split..]);
            assert_eq!(boundary.alternate_entries(), 2, "split {split}");
            assert_eq!(boundary.synchronized_update(), SynchronizedUpdate::Disabled);
        }
    }

    fn states(input: &[u8]) -> Vec<bool> {
        let mut tracker = StreamBoundary::default();
        let mut states = Vec::with_capacity(input.len());
        for byte in input {
            tracker.advance(std::slice::from_ref(byte));
            states.push(tracker.is_ground());
        }
        states
    }

    #[test]
    fn complete_sequences_accept_every_chunk_split() {
        for input in [
            "A中🙂e\u{301}Z".as_bytes(),
            b"A\x1b[2;3H\x1b[31mB",
            b"A\x1b]2;title\x07B",
            b"A\x1b]2;title\x1b\\B",
            b"A\x1b_Ga=t;QUJD\x1b\\B",
            b"A\x1bP1;2qABC\x1b\\B",
        ] {
            let prefixes = states(input);
            for split in 0..=input.len() {
                let mut tracker = StreamBoundary::new();
                tracker.advance(&input[..split]);
                assert_eq!(
                    tracker.is_ground(),
                    if split == 0 {
                        true
                    } else {
                        prefixes[split - 1]
                    }
                );
                tracker.advance(&input[split..]);
                assert!(tracker.is_ground(), "split={split}, input={input:?}");
            }
        }
    }

    #[test]
    fn utf8_and_control_prefixes_are_not_ground() {
        for prefix in [
            b"\xe4".as_slice(),
            b"\xe4\xb8",
            b"\xf0\x9f\x99",
            b"\x1b",
            b"\x1b[",
            b"\x1b[12;",
            b"\x1b]2;title",
            b"\x1b_Ga=t;ABC",
            b"\x1bP1;2qABC",
            b"\x1b^private",
            b"\x1bXsos",
        ] {
            for split in 0..=prefix.len() {
                let mut tracker = StreamBoundary::new();
                tracker.advance(&prefix[..split]);
                tracker.advance(&prefix[split..]);
                assert!(!tracker.is_ground(), "split={split}, prefix={prefix:?}");
            }
        }
        let input = b"A\x1b[31mB";
        assert_eq!(
            states(input),
            [true, false, false, false, false, true, true]
        );
        let input = "中".as_bytes();
        assert_eq!(states(input), [false, false, true]);
    }

    #[test]
    fn cancellation_and_escape_interruption_follow_parser_state() {
        for prefix in [
            b"\x1b[12;".as_slice(),
            b"\x1b]2;x",
            b"\x1b_Gx",
            b"\x1bPqx",
            b"\x1b^x",
        ] {
            for cancel in [0x18, 0x1a] {
                let mut tracker = StreamBoundary::new();
                tracker.advance(prefix);
                assert!(!tracker.is_ground());
                tracker.advance(&[cancel]);
                assert!(tracker.is_ground(), "prefix={prefix:?}, cancel={cancel}");
                tracker.advance(b"text");
                assert!(tracker.is_ground());
            }
            let mut tracker = StreamBoundary::new();
            tracker.advance(prefix);
            tracker.advance(b"\x1b");
            assert!(!tracker.is_ground());
            tracker.advance(b"[2");
            assert!(!tracker.is_ground());
            tracker.advance(b"J");
            assert!(tracker.is_ground());
        }
    }

    #[test]
    fn long_strings_keep_framing_after_osc_storage_is_full() {
        let chunk = [b'x'; 16 * 1024];
        for prefix in [b"\x1b]2;".as_slice(), b"\x1b_", b"\x1bPq"] {
            let mut tracker = StreamBoundary::new();
            tracker.advance(prefix);
            for _ in 0..64 {
                tracker.advance(&chunk);
                assert!(!tracker.is_ground());
            }
            tracker.advance(b"\x1b");
            assert!(!tracker.is_ground());
            tracker.advance(b"\\");
            assert!(tracker.is_ground());
        }
    }

    #[test]
    fn synchronized_updates_track_each_split_and_do_not_nest() {
        for input in [b"\x1b[?2026h".as_slice(), b"\x1b[?25;2026;7h"] {
            for split in 0..=input.len() {
                let mut tracker = StreamBoundary::new();
                assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Unknown);
                tracker.advance(&input[..split]);
                tracker.advance(&input[split..]);
                assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Enabled);
                tracker.advance(input);
                tracker.advance(b"\x1b[?2026l");
                assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Disabled);
            }
        }
    }

    #[test]
    fn uncertain_modes_do_not_claim_synchronized_output_is_disabled() {
        let oversized = format!("\x1b[?2026;{}25l", "1;".repeat(40));
        for input in [
            b"\x1b[?2026:1l".as_slice(),
            b"\x1b[?2026;99999999999999999999999999999l",
            b"\x1b[?2026r",
            b"\x1b[?r",
            b"\x1bc",
            b"\x1bP=1s\x1b\\",
            oversized.as_bytes(),
        ] {
            let mut tracker = StreamBoundary::new();
            tracker.advance(b"\x1b[?2026l");
            assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Disabled);
            tracker.advance(input);
            assert_eq!(
                tracker.synchronized_update(),
                SynchronizedUpdate::Unknown,
                "{input:?}"
            );
            tracker.advance(b"\x1b[?2026l");
            assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Disabled);
        }
    }

    #[test]
    fn mode_queries_text_and_incomplete_resets_do_not_end_an_update() {
        let mut tracker = StreamBoundary::new();
        tracker.advance(b"\x1b[?2026h");
        tracker.advance(b"text 2026l \x1b[?25l\x1b[?2026$p\x1b[2026l");
        assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Enabled);
        tracker.advance(b"\x1b[?2026");
        assert!(!tracker.is_ground());
        assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Enabled);
        tracker.advance(b"l");
        assert_eq!(tracker.synchronized_update(), SynchronizedUpdate::Disabled);
    }

    #[test]
    fn ground_does_not_mean_synchronized_update_has_finished() {
        let mut tracker = StreamBoundary::default();
        tracker.advance(b"\x1b[?2026h");
        assert!(tracker.is_ground());
        tracker.advance(b"inside update");
        assert!(tracker.is_ground());
        tracker.advance(b"\x1b[?2026l");
        assert!(tracker.is_ground());
    }
}
