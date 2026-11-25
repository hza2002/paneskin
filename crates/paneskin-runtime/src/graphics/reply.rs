//! Parse one bounded graphics reply without consuming terminal input.

use core::num::NonZeroU32;

use super::{ImageId, PlacementId};

const PREFIX: &[u8] = b"\x1b_G";
const SUFFIX: &[u8] = b"\x1b\\";
pub const MAX_ENVELOPE_BYTES: usize = 512;
const MAX_MESSAGE_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParseError {
    TooLong,
    Envelope,
    Header,
    UnknownField,
    DuplicateField,
    InvalidNumber,
    Message,
}

impl core::fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::TooLong => "graphics reply exceeds the envelope limit",
            Self::Envelope => "graphics reply is not one complete APC envelope",
            Self::Header => "graphics reply has a malformed header",
            Self::UnknownField => "graphics reply contains an unsupported field",
            Self::DuplicateField => "graphics reply repeats an identifier field",
            Self::InvalidNumber => "graphics reply identifier is not a nonzero 32-bit integer",
            Self::Message => "graphics reply message is empty, oversized or non-ASCII",
        })
    }
}

impl std::error::Error for ParseError {}

/// Reported identifiers. Values parsed here carry no ownership authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reply<'a> {
    pub image: Option<NonZeroU32>,
    pub number: Option<NonZeroU32>,
    pub placement: Option<NonZeroU32>,
    pub frame: Option<NonZeroU32>,
    pub message: &'a str,
}

/// The exact identifier shape expected for one outstanding operation.
/// Session code must separately establish ticket, generation, deadline and ID
/// ownership. Neither a match nor an OK result proves presentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expected {
    Query(ImageId),
    Allocation(NonZeroU32),
    Image {
        image: ImageId,
        placement: Option<PlacementId>,
        frame: Option<NonZeroU32>,
    },
}

impl<'a> Reply<'a> {
    pub fn parse(input: &'a [u8]) -> Result<Self, ParseError> {
        if input.len() > MAX_ENVELOPE_BYTES {
            return Err(ParseError::TooLong);
        }
        let payload = input
            .strip_prefix(PREFIX)
            .and_then(|part| part.strip_suffix(SUFFIX))
            .ok_or(ParseError::Envelope)?;
        let separator = payload
            .iter()
            .position(|&byte| byte == b';')
            .ok_or(ParseError::Header)?;
        let message = &payload[separator + 1..];
        if message.is_empty()
            || message.len() > MAX_MESSAGE_BYTES
            || !message.iter().all(|byte| matches!(byte, b' '..=b'~'))
        {
            return Err(ParseError::Message);
        }
        let mut reply = Self {
            image: None,
            number: None,
            placement: None,
            frame: None,
            message: core::str::from_utf8(message).map_err(|_| ParseError::Message)?,
        };
        for field in payload[..separator].split(|&byte| byte == b',') {
            let [key, b'=', digits @ ..] = field else {
                return Err(ParseError::Header);
            };
            let target = match key {
                b'i' => &mut reply.image,
                b'I' => &mut reply.number,
                b'p' => &mut reply.placement,
                b'r' => &mut reply.frame,
                _ => return Err(ParseError::UnknownField),
            };
            if target.is_some() {
                return Err(ParseError::DuplicateField);
            }
            *target = Some(parse_number(digits)?);
        }
        Ok(reply)
    }

    pub fn is_ok(&self) -> bool {
        self.message == "OK"
    }

    pub fn matches(&self, expected: Expected) -> bool {
        let (image, number, placement, frame) = match expected {
            Expected::Query(image) => (Some(image.0), None, None, None),
            Expected::Allocation(number) if self.image.is_some() || !self.is_ok() => {
                (self.image, Some(number), None, None)
            }
            Expected::Allocation(_) => return false,
            Expected::Image {
                image,
                placement,
                frame,
            } => (Some(image.0), None, placement.map(|value| value.0), frame),
        };
        (self.image, self.number, self.placement, self.frame) == (image, number, placement, frame)
    }
}

fn parse_number(bytes: &[u8]) -> Result<NonZeroU32, ParseError> {
    if bytes.is_empty() || bytes.len() > 10 {
        return Err(ParseError::InvalidNumber);
    }
    let mut value = 0u32;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return Err(ParseError::InvalidNumber);
        }
        value = value
            .checked_mul(10)
            .and_then(|value| value.checked_add(u32::from(byte - b'0')))
            .ok_or(ParseError::InvalidNumber)?;
    }
    NonZeroU32::new(value).ok_or(ParseError::InvalidNumber)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn id(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).unwrap()
    }

    #[test]
    fn exact_identifiers_and_status_are_independent() {
        let query = Reply::parse(b"\x1b_Gi=4294967295;OK\x1b\\").unwrap();
        assert!(query.matches(Expected::Query(ImageId::new(u32::MAX).unwrap())));
        assert!(query.is_ok());

        let allocation = Reply::parse(b"\x1b_GI=9,i=7;OK\x1b\\").unwrap();
        assert!(allocation.matches(Expected::Allocation(id(9))));
        assert_eq!(allocation.image, Some(id(7)));
        assert!(!allocation.matches(Expected::Query(ImageId::new(7).unwrap())));
        assert!(
            !Reply::parse(b"\x1b_GI=9;OK\x1b\\")
                .unwrap()
                .matches(Expected::Allocation(id(9)))
        );

        assert!(
            Reply::parse(b"\x1b_GI=9;EINVAL\x1b\\")
                .unwrap()
                .matches(Expected::Allocation(id(9)))
        );

        let nack = Reply::parse(b"\x1b_Gi=7,p=2,r=3;ENOENT: frame not found\x1b\\").unwrap();
        assert!(nack.matches(Expected::Image {
            image: ImageId::new(7).unwrap(),
            placement: Some(PlacementId::new(2).unwrap()),
            frame: Some(id(3))
        }));
        assert!(!nack.matches(Expected::Image {
            image: ImageId::new(7).unwrap(),
            placement: Some(PlacementId::new(2).unwrap()),
            frame: None
        }));
        assert!(!nack.is_ok());
    }

    #[test]
    fn rejects_malformed_or_unbounded_input() {
        for (input, error) in [
            (&b"\x1b_Gi=1;OK"[..], ParseError::Envelope),
            (b"\x1b_Gi=1;OK\x1b\\text", ParseError::Envelope),
            (b"\x1b_Gi=1;OK\x1b\\\x1b_Gi=2;OK\x1b\\", ParseError::Message),
            (b"\x1b_Gi=1;\x1b\\", ParseError::Message),
            (b"\x1b_Gi=1;\x7f\x1b\\", ParseError::Message),
            (b"\x1b_Gi=1;\xff\x1b\\", ParseError::Message),
            (b"\x1b_Gi=1;A\nB\x1b\\", ParseError::Message),
            (b"\x1b_G;OK\x1b\\", ParseError::Header),
            (b"\x1b_Gi=1,;OK\x1b\\", ParseError::Header),
            (
                b"\x1b_Gi=1,I=2,p=3,r=4,i=5;OK\x1b\\",
                ParseError::DuplicateField,
            ),
            (b"\x1b_Gi=1,x=2;OK\x1b\\", ParseError::UnknownField),
            (b"\x1b_Gi=+1;OK\x1b\\", ParseError::InvalidNumber),
            (b"\x1b_Gi=;OK\x1b\\", ParseError::InvalidNumber),
            (b"\x1b_Gi=0;OK\x1b\\", ParseError::InvalidNumber),
            (b"\x1b_Gi=4294967296;OK\x1b\\", ParseError::InvalidNumber),
        ] {
            assert_eq!(Reply::parse(input), Err(error), "{input:?}");
        }
        assert_eq!(
            Reply::parse(&[0; MAX_ENVELOPE_BYTES + 1]),
            Err(ParseError::TooLong)
        );

        let mut input = b"\x1b_Gi=1;".to_vec();
        input.extend([b'x'; MAX_MESSAGE_BYTES]);
        input.extend(SUFFIX);
        assert_eq!(
            Reply::parse(&input).unwrap().message.len(),
            MAX_MESSAGE_BYTES
        );
        input.insert(input.len() - SUFFIX.len(), b'x');
        assert_eq!(Reply::parse(&input), Err(ParseError::Message));
    }

    #[test]
    fn recorded_ghostty_replies_match_wire_fields() {
        let capture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../docs/evidence/ghostty-integration-2026-11-25/attempt-1/direct-result.json"
        ))
        .unwrap();
        let mut seen = 0;
        let mut seen_append = false;
        for exchange in capture["exchanges"].as_array().unwrap() {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(exchange["response_base64"].as_str().unwrap())
                .unwrap();
            let mut rest = bytes.as_slice();
            let mut replies = exchange["replies"].as_array().unwrap().iter();
            while let Some(start) = rest.windows(PREFIX.len()).position(|part| part == PREFIX) {
                rest = &rest[start..];
                let end = rest
                    .windows(SUFFIX.len())
                    .position(|part| part == SUFFIX)
                    .unwrap()
                    + SUFFIX.len();
                let reply = Reply::parse(&rest[..end]).unwrap();
                if exchange["name"] == "append_frame" {
                    // The capture retained the raw bytes after its parser
                    // rejected the previously unrecognized frame field.
                    if reply.frame.is_some() {
                        assert!(!seen_append);
                        assert!(reply.matches(Expected::Image {
                            image: ImageId::new(1).unwrap(),
                            placement: None,
                            frame: Some(id(2)),
                        }));
                        seen_append = true;
                    } else {
                        let nonce = exchange["query_id"].as_u64().unwrap() as u32;
                        assert!(reply.matches(Expected::Query(ImageId::new(nonce).unwrap())));
                    }
                    assert!(reply.is_ok());
                    seen += 1;
                    rest = &rest[end..];
                    continue;
                }
                let recorded = replies.next().unwrap();
                for (field, actual) in [
                    ("i", reply.image),
                    ("I", reply.number),
                    ("p", reply.placement),
                    ("r", reply.frame),
                ] {
                    assert_eq!(
                        actual.map(|value| u64::from(value.get())),
                        recorded["ids"][field].as_u64()
                    );
                }
                assert_eq!(reply.message, recorded["message"].as_str().unwrap());
                seen += 1;
                rest = &rest[end..];
            }
            assert!(replies.next().is_none());
        }
        assert!(seen >= 4 && seen_append);
    }
}
