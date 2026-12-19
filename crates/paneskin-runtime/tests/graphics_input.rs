#![cfg(feature = "graphics-lab")]

use std::{num::NonZeroU32, time::Duration};

use paneskin_runtime::graphics::{
    ImageId,
    input::{HOLD_LIMIT, ReplyStream},
    pending::{Completion, Ledger, Observation, Outcome, Request, RequestToken},
    reply::Expected,
};

const ZERO: Duration = Duration::ZERO;
const TOKEN: RequestToken = RequestToken {
    generation: 2,
    sequence: 1,
};
const ACTION: &[u8] = b"\x1b_Gi=5,r=2;OK\x1b\\";
const QUERY: &[u8] = b"\x1b_Gi=7;OK\x1b\\";
const UNRELATED: &[u8] = b"\x1b_Gi=11;ENOENT\x1b\\";

struct Harness {
    stream: ReplyStream,
    ledger: Ledger,
    application_input: Vec<u8>,
    completions: Vec<Completion>,
}

impl Harness {
    fn new(required: bool) -> Self {
        let mut ledger = Ledger::default();
        ledger
            .begin(
                Request {
                    token: TOKEN,
                    action: Some(Expected::Image {
                        image: ImageId::new(5).unwrap(),
                        placement: None,
                        frame: NonZeroU32::new(2),
                    }),
                    requires_positive_ack: required,
                    nonce: ImageId::new(7).unwrap(),
                    deadline: Duration::from_secs(1),
                },
                ZERO,
            )
            .unwrap();
        Self {
            stream: ReplyStream::default(),
            ledger,
            application_input: Vec::new(),
            completions: Vec::new(),
        }
    }

    fn feed(&mut self, bytes: &[u8], now: Duration) {
        let Self {
            stream,
            ledger,
            application_input,
            completions,
        } = self;
        assert_eq!(
            stream.advance(
                bytes,
                now,
                ledger.is_pending(),
                |result| {
                    let Ok(reply) = result else {
                        ledger.invalidate_evidence();
                        return false;
                    };
                    match ledger.observe(reply, now) {
                        Observation::Forward => false,
                        Observation::Consumed { completion, .. } => {
                            completions.extend(completion);
                            true
                        }
                    }
                },
                |bytes| application_input.extend_from_slice(bytes),
            ),
            bytes.len()
        );
        if !ledger.is_pending() {
            stream.flush(|bytes| application_input.extend_from_slice(bytes));
        }
    }

    fn assert_outcome(&self, outcome: Outcome) {
        assert_eq!(
            self.completions,
            [Completion {
                token: TOKEN,
                outcome,
                assigned: None,
            }]
        );
    }
}

#[test]
fn only_matching_nonpaste_envelopes_are_consumed_across_input_chunks() {
    let paste = [b"\x1b[200~", ACTION, QUERY, b"\x1b[201~"].concat();
    let ordered_input = [
        &b"typed "[..],
        &paste,
        UNRELATED,
        ACTION,
        b"q",
        QUERY,
        b"tail",
    ]
    .concat();
    let expected = [&b"typed "[..], &paste, UNRELATED, b"q", b"tail"].concat();

    for chunk_size in [1, 2, 7, ordered_input.len()] {
        let mut harness = Harness::new(true);
        for chunk in ordered_input.chunks(chunk_size) {
            harness.feed(chunk, ZERO);
        }
        assert_eq!(harness.application_input, expected, "chunk {chunk_size}");
        harness.assert_outcome(Outcome::PositiveAction);
    }
}

#[test]
fn invalid_action_evidence_cannot_promote_an_optional_request() {
    for invalid in [
        &b"\x1b_Gi=5;EINVAL\x1b\\"[..],
        b"\x1b_Gi=5,r=3;OK\x1b\\",
        b"\x1b_Gi=5,r=2,r=2;OK\x1b\\",
    ] {
        let mut harness = Harness::new(false);
        harness.feed(&[invalid, QUERY].concat(), ZERO);
        assert_eq!(harness.application_input, invalid);
        harness.assert_outcome(Outcome::UnexpectedReply);
    }
}

#[test]
fn expired_input_fragment_is_forwarded_and_invalidates_owned_evidence() {
    let mut harness = Harness::new(false);
    let prefix = &ACTION[..ACTION.len() - 2];
    let suffix = &ACTION[ACTION.len() - 2..];
    harness.feed(prefix, ZERO);
    assert_eq!(harness.stream.deadline(), Some(HOLD_LIMIT));
    harness.stream.expire(
        HOLD_LIMIT,
        |_| harness.ledger.invalidate_evidence(),
        |bytes| harness.application_input.extend_from_slice(bytes),
    );
    assert_eq!(harness.application_input, prefix);
    harness.feed(&[suffix, QUERY].concat(), HOLD_LIMIT);
    assert_eq!(harness.application_input, ACTION);
    harness.assert_outcome(Outcome::UnexpectedReply);
}

#[test]
fn cancellation_flushes_partial_bytes_and_late_replies_are_forwarded() {
    let mut harness = Harness::new(true);
    let cut = ACTION.len() - 1;
    harness.feed(&ACTION[..cut], ZERO);
    assert!(harness.application_input.is_empty());
    harness.completions.extend(harness.ledger.cancel(TOKEN));
    harness
        .stream
        .flush(|bytes| harness.application_input.extend_from_slice(bytes));
    harness.feed(&[&ACTION[cut..], QUERY, ACTION, b"\0\xff"].concat(), ZERO);
    assert_eq!(
        harness.application_input,
        [ACTION, QUERY, ACTION, b"\0\xff"].concat()
    );
    harness.assert_outcome(Outcome::Cancelled);
}

#[test]
fn unclaimed_mixed_input_keeps_every_byte_across_modes_and_expiry() {
    let mut seed = 0x9ae3_761bu32;
    let mut next_byte = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as u8
    };
    let mut input = Vec::new();
    for marker in [
        &b"\x1b]0;title\x07"[..],
        b"\x1bPignored\x1b\\",
        b"\x1b[200~\x1b_Gi=7;OK\x1b\\\x1b[201~",
        ACTION,
        b"\x1b_G",
        b"\x1b",
    ]
    .into_iter()
    .cycle()
    .take(256)
    {
        input.extend_from_slice(marker);
        input.extend((0..11).map(|_| next_byte()));
    }

    for chunk_size in [1, 3, 9, 31] {
        let mut stream = ReplyStream::default();
        let mut forwarded = Vec::new();
        let mut now = ZERO;
        for (index, chunk) in input.chunks(chunk_size).enumerate() {
            if index % 13 == 0 {
                now += HOLD_LIMIT;
                stream.expire(now, |_| {}, |bytes| forwarded.extend_from_slice(bytes));
            }
            assert_eq!(
                stream.advance(
                    chunk,
                    now,
                    index % 7 != 0,
                    |_| false,
                    |bytes| forwarded.extend_from_slice(bytes),
                ),
                chunk.len()
            );
        }
        stream.flush(|bytes| forwarded.extend_from_slice(bytes));
        assert_eq!(forwarded, input, "chunk size {chunk_size}");
        assert_eq!(stream.buffered_bytes(), 0);
    }
}

#[test]
fn every_virtual_transfer_stays_in_one_tmux_envelope() {
    use paneskin_runtime::graphics::{Encoder, HeaderCheckedPng, Transport};
    let image = ImageId::new(0xaabbccdd).unwrap();
    let encoder = Encoder::new(Transport::Tmux, 1024 * 1024).unwrap();
    for side in [16, 32, 64, 128] {
        let mut bytes = Vec::new();
        let mut png = png::Encoder::new(&mut bytes, side, side);
        png.set_color(png::ColorType::Rgba);
        png.set_compression(png::Compression::NoCompression);
        let pixels = vec![0xa5; (side * side * 4) as usize];
        png.write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let upload = encoder.virtual_upload(image, 52, 21, png).unwrap();
        let wire = upload.bytes();
        let prefix = b"\x1bPtmux;";
        assert!(wire.starts_with(prefix) && wire.ends_with(b"\x1b\\"));
        assert_eq!(
            wire.windows(prefix.len()).filter(|w| *w == prefix).count(),
            1,
            "side={side}"
        );
        assert_eq!(
            wire.windows(4).filter(|w| *w == b"_Gm=").count() + 1,
            bytes.len().div_ceil(3072)
        );
    }
}
