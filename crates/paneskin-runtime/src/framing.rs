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

/// In vtparse 0.7 ground, non-ESC ASCII only triggers print/execute and
/// stays in ground. Both framing observers ignore those callbacks. Scan
/// the whole slice with a bitwise fold so LLVM can vectorize both checks.
/// This does not apply to grid prediction or its work preflight.
pub(crate) fn plain_ascii(bytes: &[u8]) -> bool {
    bytes.iter().fold(true, |plain, &byte| {
        plain & byte.is_ascii() & (byte != 0x1b)
    })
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
            },
        }
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        if bytes.len() >= 16 && self.parser.is_ground() && plain_ascii(bytes) {
            return;
        }
        self.parser.parse(bytes, &mut self.updates);
    }

    pub fn synchronized_update(&self) -> SynchronizedUpdate {
        self.updates.state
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
        // vtparse 0.7.0 stores 32 CSI parameters but does not reliably expose
        // parameter-array overflow via `truncated`. Reject a full array too.
        if truncated || params.len() >= 32 {
            self.state = SynchronizedUpdate::Unknown;
            return;
        }
        if params.first() != Some(&CsiParam::P(b'?')) {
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
