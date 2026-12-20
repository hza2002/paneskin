//! Bounded reply framing with exact forwarding of everything not consumed.
//!
//! A caller must correlate the candidate with a current request before
//! returning true from `consume`. The owned session can also register one
//! exact, two-reply sequence for cleanup after a frame timeout. Call `expire`
//! at `deadline()` even when no input arrives, and `flush` on cancellation/EOF.
//! Framing and paste tracking continue while inspection is disabled. A flushed
//! partial envelope cannot be recaptured halfway through its remaining bytes.
//! If inspection is disabled while a request is pending, its caller must
//! retire the request or invalidate its evidence because uninspected input
//! passes through unchanged and may include relevant replies.

use std::time::Duration;

use vtparse::{CsiParam, VTActor, VTParser};

use super::{
    ImageId,
    reply::{Expected, MAX_ENVELOPE_BYTES, ParseError, Reply},
};

const PREFIX: &[u8] = b"\x1b_G";
const PASTE_BEGIN: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
pub const INPUT_BATCH_BYTES: usize = 16 * 1024;
/// Engineering input-hold ceiling, not a measured application latency promise.
pub const HOLD_LIMIT: Duration = Duration::from_millis(2);

/// Which commands had reached the wire when the envelope started.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inspection {
    Off,
    Unrestricted,
    // A cleanup is queued. Only the preceding pair can be recognized.
    Draining(ImageId),
    Action(ImageId),
    Barrier(ImageId),
}

impl Inspection {
    fn can_continue(self, next: Self) -> bool {
        self == next
            || matches!((self, next), (Self::Draining(a) | Self::Action(a), Self::Barrier(b)) if a == b)
    }

    fn premature(self, reply: Reply<'_>) -> bool {
        matches!(self, Self::Draining(_))
            || matches!(self, Self::Action(nonce) if reply.matches(Expected::Query(nonce)))
    }
}

/// Only the next live cleanup can drain an unanswered operation. An
/// upload requires its image/slot ACK followed by its tagged query. Silent
/// selection requires its tagged query followed by the live cleanup fence.
#[derive(Clone, Copy)]
struct ReplyDrain {
    first: Expected,
    tag: ImageId,
}

pub struct ReplyStream {
    drain: Option<ReplyDrain>,
    first_end: usize,
    origin: Inspection,
    parser: VTParser,
    paste: Paste,
    held: [u8; MAX_ENVELOPE_BYTES],
    length: usize,
    deadline: Option<Duration>,
}

impl Default for ReplyStream {
    fn default() -> Self {
        Self {
            drain: None,
            first_end: 0,
            origin: Inspection::Off,
            parser: VTParser::new(),
            paste: Paste::default(),
            held: [0; MAX_ENVELOPE_BYTES],
            length: 0,
            deadline: None,
        }
    }
}

impl ReplyStream {
    pub(crate) fn drain_frame(&mut self, frame: Expected, nonce: ImageId) {
        if self.length == 0 {
            self.drain = Some(ReplyDrain {
                first: frame,
                tag: nonce,
            });
        }
    }

    pub(crate) fn drain_selection(&mut self, tag: ImageId) {
        if self.length == 0 {
            self.drain = Some(ReplyDrain {
                first: Expected::Query(tag),
                tag,
            });
        }
    }

    pub(crate) fn cancel_drain(&mut self) {
        self.drain = None;
    }

    // A reply-free delete cannot supply the live fence for a selection.
    pub(crate) fn quiet_frame(&self, next: u32) -> Inspection {
        match self.drain {
            Some(ReplyDrain {
                first: Expected::Image { frame: Some(_), .. },
                ..
            }) => ImageId::new(next).map_or(Inspection::Off, |id| self.before_write(id)),
            _ => Inspection::Off,
        }
    }

    pub(crate) fn before_write(&self, next: ImageId) -> Inspection {
        if self
            .drain
            .is_some_and(|d| d.tag.get().checked_add(1) == Some(next.get()))
        {
            Inspection::Draining(next)
        } else {
            Inspection::Off
        }
    }

    pub fn buffered_bytes(&self) -> usize {
        self.length
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.deadline
    }

    /// Release held original bytes without resetting parser or paste state.
    pub fn flush(&mut self, mut forward: impl FnMut(&[u8])) {
        if self.length != 0 {
            forward(&self.held[..self.length]);
        }
        if self.first_end != 0 {
            self.drain = None;
        }
        self.length = 0;
        self.first_end = 0;
        self.deadline = None;
    }

    pub fn expire(
        &mut self,
        now: Duration,
        mut malformed: impl FnMut(ParseError),
        forward: impl FnMut(&[u8]),
    ) {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            if self.held[self.first_end..self.length].starts_with(PREFIX) {
                self.drain = None;
                malformed(ParseError::Envelope);
            }
            self.flush(forward);
        }
    }

    /// Process at most INPUT_BATCH_BYTES and return the consumed input count.
    /// The caller retains the unprocessed suffix and applies normal backpressure.
    /// `forward` must accept bytes in order (typically into the application input
    /// queue); it must not perform a potentially blocking write. A matching
    /// callback can consume only one complete parsed envelope, never a prefix.
    /// Reserve output capacity for the processed input plus `buffered_bytes()`.
    /// An Err notifies the caller to invalidate pending evidence. Its return
    /// value is ignored: malformed replies are always forwarded unchanged.
    pub fn advance(
        &mut self,
        input: &[u8],
        now: Duration,
        inspect: bool,
        consume: impl FnMut(Result<Reply<'_>, ParseError>) -> bool,
        forward: impl FnMut(&[u8]),
    ) -> usize {
        let scope = if inspect {
            Inspection::Unrestricted
        } else {
            Inspection::Off
        };
        self.advance_scoped(input, now, scope, consume, forward)
    }

    pub(crate) fn advance_scoped(
        &mut self,
        input: &[u8],
        now: Duration,
        scope: Inspection,
        mut consume: impl FnMut(Result<Reply<'_>, ParseError>) -> bool,
        mut forward: impl FnMut(&[u8]),
    ) -> usize {
        let inspect = scope != Inspection::Off;
        if !input.is_empty()
            && let Some(drain) = self.drain
            && !matches!(scope, Inspection::Draining(next) | Inspection::Barrier(next) if drain.tag.get().checked_add(1) == Some(next.get()))
        {
            // An uninspected interval may already have passed either reply.
            self.drain = None;
        }
        // An action ACK can straddle the final query write. No fragment may
        // migrate to a different request, even if the action ID is reused.
        if self.length != 0
            && self.origin != Inspection::Unrestricted
            && !self.origin.can_continue(scope)
        {
            self.flush(&mut forward);
        }
        self.expire(
            now,
            |error| {
                consume(Err(error));
            },
            &mut forward,
        );
        let input = &input[..input.len().min(INPUT_BATCH_BYTES)];
        if !inspect {
            self.flush(&mut forward);
        }
        // A partial marker or held reply still needs the next byte, even
        // when it looks like ordinary text.
        if self.length == 0
            && self.paste.matched == 0
            && !self.paste.active
            && self.parser.is_ground()
            && crate::framing::plain_ascii_run(input)
        {
            forward(input);
            return input.len();
        }

        let mut ordinary = 0;
        let mut next = 0;
        while next < input.len() {
            // Literal paste bytes never enter the parser. Only ESC can start
            // the end marker. Keep split markers on the byte path.
            if self.paste.active && self.paste.matched == 0 && self.length == 0 {
                let Some(offset) = memchr::memchr(PASTE_END[0], &input[next..]) else {
                    break;
                };
                next += offset;
            }
            let index = next;
            let byte = input[index];
            next += 1;
            if !inspect {
                self.parse_byte(byte);
                continue;
            }
            if self.length == MAX_ENVELOPE_BYTES {
                self.drain = None;
                consume(Err(ParseError::TooLong));
                self.flush(&mut forward);
                ordinary = index;
            }
            if self.length == 0
                && self.parser.is_ground()
                && !self.paste.active
                && byte == 0x1b
                && let Some(deadline) = now.checked_add(HOLD_LIMIT)
            {
                if ordinary < index {
                    forward(&input[ordinary..index]);
                }
                self.origin = scope;
                self.deadline = Some(deadline);
            }
            if self.deadline.is_some() {
                // The second envelope might start after a cleanup write.
                // Keep the original deadline, but use its own write evidence.
                if self.first_end != 0 && self.length == self.first_end {
                    self.origin = scope;
                }
                self.held[self.length] = byte;
                self.length += 1;
                ordinary = index + 1;
            }
            self.parse_byte(byte);
            if self.length != 0 {
                let envelope = &self.held[self.first_end..self.length];
                let prefix_length = envelope.len().min(PREFIX.len());
                let possible = envelope[..prefix_length] == PREFIX[..prefix_length];
                if !possible || self.parser.is_ground() {
                    if possible {
                        self.complete_envelope(&mut consume, &mut forward);
                    } else {
                        self.flush(&mut forward);
                    }
                }
            }
        }
        if ordinary < input.len() {
            forward(&input[ordinary..]);
        }
        input.len()
    }

    fn complete_envelope(
        &mut self,
        consume: &mut impl FnMut(Result<Reply<'_>, ParseError>) -> bool,
        forward: &mut impl FnMut(&[u8]),
    ) {
        let reply = match Reply::parse(&self.held[self.first_end..self.length]) {
            Ok(reply) => reply,
            Err(error) => {
                self.drain = None;
                consume(Err(error));
                self.flush(forward);
                return;
            }
        };
        let mut confirms_selection = false;
        if let Some(drain) = self.drain
            && let Inspection::Draining(cleanup) | Inspection::Barrier(cleanup) = self.origin
        {
            if reply.matches(drain.first) {
                if self.first_end == 0 && reply.is_ok() {
                    // Keep the same buffer and 2 ms deadline.
                    self.first_end = self.length;
                    return;
                }
                self.drain = None;
            } else if reply.matches(Expected::Query(drain.tag)) {
                self.drain = None;
                if self.first_end != 0 && reply.is_ok() {
                    self.first_end = 0;
                    self.length = 0;
                    self.deadline = None;
                    return;
                }
            } else if reply.matches(Expected::Query(cleanup)) {
                self.drain = None;
                confirms_selection = self.first_end != 0
                    && matches!(drain.first, Expected::Query(_))
                    && reply.is_ok();
            } else if reply.image == Some(drain.tag.0)
                || matches!(drain.first, Expected::Image { image, .. } if reply.image == Some(image.0))
            {
                self.drain = None;
            }
        }
        // The live ledger must accept the cleanup query independently.
        // Otherwise the expired selection reply is still application input.
        if !self.origin.premature(reply) && consume(Ok(reply)) {
            self.length = if confirms_selection {
                0
            } else {
                self.first_end
            };
        }
        self.flush(forward);
    }

    fn parse_byte(&mut self, byte: u8) {
        if self.paste.active {
            // Paste is literal input. Its bytes cannot change VT framing or
            // close the paste via a numerically equivalent CSI spelling.
            if self.paste.match_byte(PASTE_END, byte) {
                self.paste.active = false;
            }
        } else {
            self.parser.parse_byte(byte, &mut Ignore);
            // A raw begin marker wins even during uncertain VT framing.
            // A false positive only suppresses inspection. A false negative
            // could consume literal paste bytes as a graphics reply.
            if self.paste.match_byte(PASTE_BEGIN, byte) {
                self.paste.active = true;
            }
        }
    }
}

#[derive(Default)]
struct Paste {
    active: bool,
    matched: usize,
}

impl Paste {
    fn match_byte(&mut self, marker: &[u8], byte: u8) -> bool {
        if byte == marker[self.matched] {
            self.matched += 1;
            if self.matched == marker.len() {
                self.matched = 0;
                return true;
            }
        } else {
            // ESC occurs only at the start of either marker, so a mismatch
            // can retain at most a single-byte prefix.
            self.matched = usize::from(byte == marker[0]);
        }
        false
    }
}

struct Ignore;

impl VTActor for Ignore {
    fn print(&mut self, _: char) {}
    fn execute_c0_or_c1(&mut self, _: u8) {}
    fn dcs_hook(&mut self, _: u8, _: &[i64], _: &[u8], _: bool) {}
    fn dcs_put(&mut self, _: u8) {}
    fn dcs_unhook(&mut self) {}
    fn esc_dispatch(&mut self, _: &[i64], _: &[u8], _: bool, _: u8) {}
    fn osc_dispatch(&mut self, _: &[&[u8]]) {}
    fn csi_dispatch(&mut self, _: &[CsiParam], _: bool, _: u8) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACK: &[u8] = b"\x1b_Gi=7;OK\x1b\\";

    fn feed(stream: &mut ReplyStream, input: &[u8], inspect: bool, output: &mut Vec<u8>) -> usize {
        let mut found = 0;
        assert_eq!(
            stream.advance(
                input,
                Duration::ZERO,
                inspect,
                |reply| {
                    let matches = reply.is_ok_and(|reply| {
                        reply.matches(Expected::Query(ImageId::new(7).unwrap()))
                    });
                    found += usize::from(matches);
                    matches
                },
                |bytes| output.extend_from_slice(bytes),
            ),
            input.len()
        );
        found
    }

    #[test]
    fn a_partial_reply_cannot_acquire_a_new_owner_or_an_unwritten_query() {
        let nonce = ImageId::new(7).unwrap();
        let previous = ImageId::new(6).unwrap();
        for origin in [Inspection::Action(nonce), Inspection::Barrier(previous)] {
            for split in 1..ACK.len() {
                let mut stream = ReplyStream::default();
                let mut output = Vec::new();
                let mut claims = 0;
                for (scope, bytes) in [
                    (origin, &ACK[..split]),
                    (Inspection::Barrier(nonce), &ACK[split..]),
                    (Inspection::Barrier(nonce), ACK),
                ] {
                    stream.advance_scoped(
                        bytes,
                        Duration::ZERO,
                        scope,
                        |reply| {
                            assert!(reply.unwrap().matches(Expected::Query(nonce)));
                            claims += 1;
                            true
                        },
                        |bytes| output.extend_from_slice(bytes),
                    );
                }
                assert_eq!(output, ACK);
                assert_eq!(claims, 1);
            }
        }
    }

    #[test]
    fn lost_or_contradictory_frame_evidence_cannot_claim_a_later_pair() {
        let cleanup = ImageId::new(102).unwrap();
        let live = Inspection::Barrier(cleanup);
        let frame = b"\x1b_Gi=7,r=2;OK\x1b\\";
        let tag = b"\x1b_Gi=101;OK\x1b\\";
        let pair = [frame.as_slice(), tag].concat();
        for (scope, first) in [
            (Inspection::Off, pair.as_slice()),
            (Inspection::Action(cleanup), pair.as_slice()),
            (
                Inspection::Barrier(ImageId::new(103).unwrap()),
                pair.as_slice(),
            ),
            (live, b"\x1b_Gi=7,r=2;EIO\x1b\\"),
            (live, b"\x1b_Gi=7,r=1;OK\x1b\\"),
            (live, b"\x1b_Gi=101,p=3;OK\x1b\\"),
            (live, frame),
        ] {
            let mut stream = ReplyStream::default();
            stream.drain_frame(
                Expected::Image {
                    image: ImageId::new(7).unwrap(),
                    placement: None,
                    frame: std::num::NonZeroU32::new(2),
                },
                ImageId::new(101).unwrap(),
            );
            let mut out = Vec::new();
            for (when, scope, bytes) in [
                (Duration::ZERO, scope, first),
                (HOLD_LIMIT, live, pair.as_slice()),
            ] {
                stream.advance_scoped(bytes, when, scope, |_| false, |b| out.extend_from_slice(b));
            }
            stream.flush(|b| out.extend_from_slice(b));
            assert_eq!(out, [first, &pair].concat());
        }
    }

    #[test]
    fn timed_out_frame_needs_both_replies_before_the_cleanup_barrier() {
        const FRAME: &[u8] = b"\x1b_Gi=7,r=2;OK\x1b\\";
        const TAG: &[u8] = b"\x1b_Gi=101;OK\x1b\\";
        const CLEANUP: &[u8] = b"\x1b_Gi=102;OK\x1b\\";
        let current = ImageId::new(102).unwrap();
        let pair = [FRAME, TAG].concat();
        let pasted = [PASTE_BEGIN, pair.as_slice(), PASTE_END].concat();
        let unrelated = b"\x1b_Gi=31;OK\x1b\\";
        let interleaved = [FRAME, unrelated, TAG].concat();
        let literal = [FRAME, b"x", TAG].concat();
        let wrong = [b"\x1b_Gi=7,r=1;OK\x1b\\".as_slice(), TAG].concat();
        let rejected = [FRAME, b"\x1b_Gi=101;EIO\x1b\\"].concat();
        for (input, expected) in [
            (
                [unrelated.as_slice(), &pair, CLEANUP, b"key"].concat(),
                [unrelated.as_slice(), b"key"].concat(),
            ),
            ([pair.as_slice(), &pair].concat(), pair.clone()),
            ([CLEANUP, &pair].concat(), pair.clone()),
            ([FRAME, CLEANUP].concat(), FRAME.to_vec()),
            (pasted.clone(), pasted),
            (interleaved.clone(), interleaved),
            (literal.clone(), literal),
            (wrong.clone(), wrong),
            (rejected.clone(), rejected),
            (FRAME.to_vec(), FRAME.to_vec()),
            (TAG.to_vec(), TAG.to_vec()),
        ] {
            for split in 0..=input.len() {
                let mut stream = ReplyStream::default();
                stream.drain_frame(
                    Expected::Image {
                        image: ImageId::new(7).unwrap(),
                        placement: None,
                        frame: std::num::NonZeroU32::new(2),
                    },
                    ImageId::new(101).unwrap(),
                );
                let mut output = Vec::new();
                for bytes in [&input[..split], &input[split..]] {
                    stream.advance_scoped(
                        bytes,
                        Duration::ZERO,
                        Inspection::Barrier(current),
                        |r| r.is_ok_and(|r| r.matches(Expected::Query(current))),
                        |b| output.extend_from_slice(b),
                    );
                }
                stream.expire(
                    HOLD_LIMIT,
                    |_| panic!("unexpected malformed reply"),
                    |b| output.extend_from_slice(b),
                );
                assert_eq!(output, expected, "split {split}");
                assert_eq!(stream.buffered_bytes(), 0);
            }
        }
    }

    #[test]
    fn silent_selection_needs_the_next_live_cleanup_query_within_one_hold() {
        const TAG: &[u8] = b"\x1b_Gi=101;OK\x1b\\";
        const NEXT: &[u8] = b"\x1b_Gi=102;OK\x1b\\";
        const REJECT: &[u8] = b"\x1b_Gi=102;EIO\x1b\\";
        const APP: &[u8] = b"\x1b_Gi=31;OK\x1b\\";
        let tag = ImageId::new(101).unwrap();
        let next = ImageId::new(102).unwrap();
        let live = Inspection::Barrier(next);
        let pair = [TAG, NEXT].concat();
        let pasted = [PASTE_BEGIN, &pair, PASTE_END].concat();
        let interrupted = [TAG, APP, NEXT].concat();
        for (wire, expected) in [
            ([APP, &pair, b"key"].concat(), [APP, b"key"].concat()),
            (TAG.to_vec(), TAG.to_vec()),
            ([TAG, REJECT].concat(), TAG.to_vec()),
            ([TAG, b"x", NEXT].concat(), [TAG, b"x"].concat()),
            ([TAG, TAG, NEXT].concat(), [TAG, TAG].concat()),
            (interrupted, [TAG, APP].concat()),
            (pasted.clone(), pasted),
        ] {
            for split in 0..=wire.len() {
                let mut stream = ReplyStream::default();
                stream.drain_selection(tag);
                let mut out = Vec::new();
                for chunk in [&wire[..split], &wire[split..]] {
                    stream.advance_scoped(
                        chunk,
                        Duration::ZERO,
                        live,
                        |r| r.is_ok_and(|r| r.matches(Expected::Query(next))),
                        |b| out.extend_from_slice(b),
                    );
                }
                stream.expire(HOLD_LIMIT, |_| panic!(), |b| out.extend_from_slice(b));
                assert_eq!(out, expected, "split {split}");
            }
        }
        for (scope, accepted, delay, expected) in [
            (live, false, Duration::ZERO, pair.as_slice()),
            (live, true, HOLD_LIMIT, TAG),
            (
                Inspection::Draining(next),
                true,
                Duration::ZERO,
                pair.as_slice(),
            ),
            (Inspection::Off, true, Duration::ZERO, pair.as_slice()),
        ] {
            let mut stream = ReplyStream::default();
            stream.drain_selection(tag);
            let mut out = Vec::new();
            for (bytes, now) in [(TAG, Duration::ZERO), (NEXT, delay)] {
                stream.advance_scoped(
                    bytes,
                    now,
                    scope,
                    |r| accepted && r.is_ok_and(|r| r.matches(Expected::Query(next))),
                    |b| out.extend_from_slice(b),
                );
            }
            stream.flush(|b| out.extend_from_slice(b));
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn queued_cleanup_can_drain_only_old_pairs_until_its_own_write() {
        let current = ImageId::new(102).unwrap();
        let frame = b"\x1b_Gi=7,r=2;OK\x1b\\";
        let tag = b"\x1b_Gi=101;OK\x1b\\";
        let cleanup = b"\x1b_Gi=102;OK\x1b\\";
        for (second, old_pair) in [(tag.as_slice(), true), (cleanup.as_slice(), false)] {
            let bytes = [frame.as_slice(), second].concat();
            for split in 0..=bytes.len() {
                let mut stream = ReplyStream::default();
                stream.drain_frame(
                    Expected::Image {
                        image: ImageId::new(7).unwrap(),
                        placement: None,
                        frame: std::num::NonZeroU32::new(2),
                    },
                    ImageId::new(101).unwrap(),
                );
                let mut out = Vec::new();
                for (scope, chunk) in [
                    (stream.before_write(current), &bytes[..split]),
                    (Inspection::Barrier(current), &bytes[split..]),
                ] {
                    stream.advance_scoped(
                        chunk,
                        Duration::ZERO,
                        scope,
                        |r| r.is_ok_and(|r| r.matches(Expected::Query(current))),
                        |b| out.extend_from_slice(b),
                    );
                }
                stream.flush(|b| out.extend_from_slice(b));
                let expected = if old_pair {
                    &[][..]
                } else if split <= frame.len() {
                    frame.as_slice()
                } else {
                    bytes.as_slice()
                };
                assert_eq!(out, expected, "split {split}");
            }
        }
    }

    #[test]
    fn every_split_preserves_surrounding_input_and_consumes_only_complete_reply() {
        let input = [b"a\x00\xff".as_slice(), ACK, b"b\x1b[1;2R"].concat();
        for split in 0..=input.len() {
            let mut stream = ReplyStream::default();
            let mut output = Vec::new();
            let found = feed(&mut stream, &input[..split], true, &mut output)
                + feed(&mut stream, &input[split..], true, &mut output);
            stream.flush(|bytes| output.extend_from_slice(bytes));
            assert_eq!(found, 1, "split {split}");
            assert_eq!(output, b"a\x00\xffb\x1b[1;2R", "split {split}");
        }
    }

    #[test]
    fn unmatched_malformed_and_uninspected_bytes_are_forwarded_exactly() {
        let input = [
            ACK,
            b"\x1b_Gi=8;OK\x1b\\",
            b"\x1b_Gi=7,i=7;OK\x1b\\",
            b"\x1b_Gi=7;bad\nmessage\x1b\\",
            b"\x1b[A\x1b[?6;2$y",
        ]
        .concat();
        let mut stream = ReplyStream::default();
        let mut output = Vec::new();
        assert_eq!(feed(&mut stream, &input, false, &mut output), 0);
        assert_eq!(output, input);
        output.clear();
        assert_eq!(feed(&mut stream, &input, true, &mut output), 1);
        stream.flush(|bytes| output.extend_from_slice(bytes));
        assert_eq!(output, &input[ACK.len()..]);
    }

    #[test]
    fn batch_framing_matches_bytewise_parsing_for_every_input_byte() {
        for active in [false, true] {
            for byte in 0..=u8::MAX {
                let plain = [byte];
                let paste = [PASTE_BEGIN, &plain, PASTE_END].concat();
                for input in [plain.as_slice(), &paste] {
                    let mut reference = ReplyStream::default();
                    reference.paste.active = active;
                    for &byte in input {
                        reference.parse_byte(byte);
                    }
                    for inspect in [false, true] {
                        let mut stream = ReplyStream::default();
                        stream.paste.active = active;
                        let mut out = Vec::new();
                        assert_eq!(feed(&mut stream, input, inspect, &mut out), 0);
                        stream.flush(|bytes| out.extend_from_slice(bytes));
                        assert_eq!(out, input);
                        assert_eq!(stream.parser.is_ground(), reference.parser.is_ground());
                        assert_eq!(stream.paste.active, reference.paste.active);
                        assert_eq!(stream.paste.matched, reference.paste.matched);
                    }
                }
            }
        }
    }

    #[test]
    fn paste_payload_cannot_interpret_terminal_strings_or_hide_its_end_marker() {
        for payload in [
            b"\x1b]unterminated".as_slice(),
            b"\x1bPunterminated",
            b"\x1b_Gi=7;",
        ] {
            let pasted = [b"\x1b[200~".as_slice(), payload, b"\x1b[201~"].concat();
            let mut stream = ReplyStream::default();
            let mut output = Vec::new();
            for byte in &pasted {
                assert_eq!(
                    feed(&mut stream, std::slice::from_ref(byte), true, &mut output),
                    0
                );
            }
            assert_eq!(output, pasted);
            assert_eq!(feed(&mut stream, ACK, true, &mut output), 1, "{payload:?}");
        }
    }

    #[test]
    fn only_exact_paste_markers_change_inspection_across_every_split() {
        for (start, end) in [
            (&b"\x1b[0200~"[..], &b"\x1b[0201~"[..]),
            (b"\x1b[20\x000~", b"\x1b[20\x001~"),
            (b"\x9b200~", b"\x9b201~"),
        ] {
            let fake_end = [b"\x1b[200~".as_slice(), end, ACK, b"\x1b[201~"].concat();
            let fake_start = [start, ACK].concat();
            for (input, expected, expected_count) in [
                (&fake_end[..], &fake_end[..], 0),
                (&fake_start[..], start, 1),
            ] {
                for split in 0..=input.len() {
                    let mut stream = ReplyStream::default();
                    let mut output = Vec::new();
                    let count = feed(&mut stream, &input[..split], true, &mut output)
                        + feed(&mut stream, &input[split..], true, &mut output);
                    assert_eq!(count, expected_count, "input {input:?}, split {split}");
                    assert_eq!(output, expected, "input {input:?}, split {split}");
                }
            }
        }
    }

    #[test]
    fn exact_paste_begin_after_control_prefix_never_exposes_literal_content() {
        for prefix in [
            b"".as_slice(),
            b"\x1b",
            b"\x1b]unfinished",
            b"\x1bPunfinished",
        ] {
            let pasted = [prefix, PASTE_BEGIN, ACK, PASTE_END].concat();
            for inspect in [false, true] {
                for split in 0..=pasted.len() {
                    let mut stream = ReplyStream::default();
                    let mut output = Vec::new();
                    let count = feed(&mut stream, &pasted[..split], inspect, &mut output)
                        + feed(&mut stream, &pasted[split..], true, &mut output);
                    assert_eq!(count, 0, "prefix {prefix:?}, split {split}");
                    assert_eq!(output, pasted);
                    assert_eq!(feed(&mut stream, ACK, true, &mut output), 1);
                }
            }
        }
    }

    #[test]
    fn cancelled_or_expired_prefix_is_not_recaptured_and_deadline_does_not_slide() {
        for cancel in [true, false] {
            let mut stream = ReplyStream::default();
            let mut output = Vec::new();
            feed(&mut stream, &ACK[..3], true, &mut output);
            assert!(output.is_empty());
            assert_eq!(stream.deadline(), Some(HOLD_LIMIT));
            stream.advance(
                &ACK[3..4],
                HOLD_LIMIT / 2,
                true,
                |_| panic!(),
                |b| output.extend_from_slice(b),
            );
            assert_eq!(stream.deadline(), Some(HOLD_LIMIT));
            if cancel {
                stream.flush(|b| output.extend_from_slice(b));
            } else {
                stream.expire(HOLD_LIMIT, |_| {}, |b| output.extend_from_slice(b));
            }
            assert_eq!(feed(&mut stream, &ACK[4..], true, &mut output), 0);
            assert_eq!(output, ACK);
        }
    }

    #[test]
    fn oversized_envelope_and_batch_limit_preserve_all_bytes() {
        let mut input = b"\x1b_Gi=7;".to_vec();
        input.extend([b'x'; INPUT_BATCH_BYTES * 2]);
        input.extend(b"\x1b\\");
        let mut stream = ReplyStream::default();
        let mut output = Vec::new();
        let mut offset = 0;
        while offset < input.len() {
            let processed = stream.advance(
                &input[offset..],
                Duration::ZERO,
                true,
                |reply| {
                    assert!(reply.is_err());
                    false
                },
                |b| output.extend_from_slice(b),
            );
            assert!(processed <= INPUT_BATCH_BYTES && processed > 0);
            offset += processed;
        }
        stream.flush(|b| output.extend_from_slice(b));
        assert_eq!(output, input);
    }
}
