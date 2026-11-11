//! Experimental streaming syntax boundaries, backed by vtparse's state machine.
//!
//! `is_ground` describes this parser, not a safe/authorized terminal write point.
//! Actual terminal codec compatibility, synchronized-update transactions, query
//! ownership and region authorization require independent validation. This module
//! is not connected to Session and makes no terminal-interoperability claim.
//!
//! The dependency must use `default-features = false, features = ["no_std"]`.
//! In that configuration vtparse stores at most 1024 OSC bytes internally and
//! discards APC payloads. It does not store a copy of the application byte stream.
//! Enabling vtparse's std/alloc features changes its buffering properties.

use vtparse::{CsiParam, VTActor, VTParser};

/// Maintains syntax state across arbitrary input slices without producing output.
/// Unknown/incomplete sequences are never forcibly reset to claim ground state.
pub struct StreamBoundary {
    parser: VTParser,
}

impl StreamBoundary {
    pub fn new() -> Self {
        Self {
            parser: VTParser::new(),
        }
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        self.parser.parse(bytes, &mut IgnoreActions);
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
struct IgnoreActions;
impl VTActor for IgnoreActions {
    fn print(&mut self, _: char) {}
    fn execute_c0_or_c1(&mut self, _: u8) {}
    fn dcs_hook(&mut self, _: u8, _: &[i64], _: &[u8], _: bool) {}
    fn dcs_put(&mut self, _: u8) {}
    fn dcs_unhook(&mut self) {}
    fn esc_dispatch(&mut self, _: &[i64], _: &[u8], _: bool, _: u8) {}
    fn csi_dispatch(&mut self, _: &[CsiParam], _: bool, _: u8) {}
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
