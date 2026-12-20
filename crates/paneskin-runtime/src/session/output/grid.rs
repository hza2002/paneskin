//! Optional tmux pane edits. Only a receiver that advertised version 1 may
//! receive these CSI sequences. See contrib/tmux for both sides of the wire.

use std::io::Write as _;
use std::num::NonZeroU32;

use memchr::{memchr2_iter, memchr3, memmem};
use rustix::termios::Winsize;

use super::{Anchor, MAX_TRANSACTION_BYTES, UPDATE_END, UPDATE_START};
use crate::graphics::Error;

const START: &[u8] = b"\x1b[=1;";
// tmux input_ctx.param_buf includes the terminating NUL.
const PARAM_BYTES: usize = 64 - 1;
const HEADER_BYTES: usize = b"\x1b[=+".len() + PARAM_BYTES;
const CANCEL: &[u8] = b"\x1b[=~";

#[derive(Clone, Copy)]
#[repr(u8)]
pub(in crate::session) enum GridEdit {
    Draw = b'g',
    Restore = b'r',
}

pub(super) fn start(bytes: &[u8]) -> Option<usize> {
    const {
        assert!(START.len() <= UPDATE_START.len());
    }
    // Ordinary CUP and SGR controls can be dense. Search the private
    // parameter bytes first. Offset the search by CSI so each candidate
    // index points at the introducer in the original slice.
    let params = bytes.get(b"\x1b[".len()..)?;
    memchr2_iter(b'?', b'=', params)
        .find(|&at| bytes[at..].starts_with(UPDATE_START) || bytes[at..].starts_with(START))
}

/// Complete a private introducer, then terminate it without dispatch. CAN
/// would also clear the application's last character for REP in tmux.
pub(super) fn cancel(bytes: &mut [u8], start: usize, sent: usize) -> usize {
    let Some(offset) = memchr3(
        GridEdit::Draw as u8,
        GridEdit::Restore as u8,
        b'~',
        &bytes[start..],
    ) else {
        return bytes.len();
    };
    let end = start + offset + 1;
    if sent >= end || bytes[end - 1] == b'~' {
        return bytes.len();
    }
    let mut kept = start;
    if sent > start {
        let close = &CANCEL[(sent - start).min(CANCEL.len() - 1)..];
        kept = sent + close.len();
        bytes[sent..kept].copy_from_slice(close);
    }
    bytes.copy_within(end.., kept);
    kept + bytes.len() - end
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session) struct GridStamp {
    pub pane: u32,
    pub epoch: NonZeroU32,
}

impl GridStamp {
    pub fn reserve(raw: usize) -> usize {
        raw.saturating_mul(2).saturating_add(HEADER_BYTES + 1)
    }

    /// Encode only the contiguous grid edits in place. Leave the image
    /// transfer and deletion alone, even on error. A deletion may have no
    /// accompanying edit when the anchor has already been lost.
    pub fn protect(
        self,
        bytes: &mut Vec<u8>,
        size: Winsize,
        anchor: Option<Anchor>,
        edit: GridEdit,
    ) -> Result<(), Error> {
        let Some(start) = memmem::find(bytes, UPDATE_START) else {
            return match edit {
                GridEdit::Restore => Ok(()),
                GridEdit::Draw => Err(Error::InvalidState),
            };
        };
        let end = memmem::rfind(&bytes[start..], UPDATE_END).ok_or(Error::InvalidState)?
            + start
            + UPDATE_END.len();
        let anchor = anchor
            .filter(|point| point.column < size.ws_col && point.row < size.ws_row)
            .ok_or(Error::InvalidGeometry)?;
        let len = end - start;
        let mut header = [0; HEADER_BYTES];
        let mut rest = header.as_mut_slice();
        write!(
            rest,
            "\x1b[=1;{};{};{};{};{};{};{len}+",
            self.pane, self.epoch, size.ws_col, size.ws_row, anchor.column, anchor.row
        )
        .map_err(|_| Error::TransactionTooLarge)?;
        let used = HEADER_BYTES - rest.len();
        let growth = used + len + 1;
        let old_len = bytes.len();
        if old_len.saturating_add(growth) > MAX_TRANSACTION_BYTES {
            return Err(Error::TransactionTooLarge);
        }
        bytes
            .try_reserve_exact(growth)
            .map_err(|_| Error::TransactionTooLarge)?;
        bytes.resize(old_len + growth, 0);
        bytes.copy_within(end..old_len, end + growth);
        // Two CSI intermediates per byte. Work backwards so the unread
        // payload needs no second allocation.
        for i in (0..len).rev() {
            let byte = bytes[start + i];
            let pos = start + used + 2 * i;
            bytes[pos] = 0x20 | (byte >> 4);
            bytes[pos + 1] = 0x20 | (byte & 15);
        }
        bytes[start..start + used].copy_from_slice(&header[..used]);
        bytes[end + growth - 1] = edit as u8;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: GridStamp = GridStamp {
        pane: 7,
        epoch: NonZeroU32::new(23).unwrap(),
    };
    const SIZE: Winsize = Winsize {
        ws_col: 80,
        ws_row: 24,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    const POINT: Anchor = Anchor { row: 9, column: 2 };

    #[test]
    fn protect_only_the_contiguous_edits_and_keep_the_delete_after_cancellation() {
        let edit = b"\x1b[?2026h\x1b[1;1H\x1b[10X\x1b[10;3H\x1b[?2026l";
        let upload = b"\x1bPtmux;upload\x1b\\";
        let deletion = b"\x1bPtmux;delete\x1b\\";
        let raw = edit.repeat(2);
        let mut bytes = [upload.as_slice(), &raw, deletion].concat();
        STAMP
            .protect(&mut bytes, SIZE, Some(POINT), GridEdit::Restore)
            .unwrap();
        let header = format!("\x1b[=1;7;23;80;24;2;9;{}+", raw.len());
        let encoded = bytes
            .strip_prefix(upload)
            .unwrap()
            .strip_prefix(header.as_bytes())
            .unwrap()
            .strip_suffix(deletion)
            .unwrap()
            .strip_suffix(b"r")
            .unwrap();
        assert!(encoded.iter().all(|b| (0x20..=0x2f).contains(b)));
        let (pairs, remainder) = encoded.as_chunks::<2>();
        assert!(remainder.is_empty());
        let decoded: Vec<u8> = pairs.iter().map(|[hi, lo]| (hi << 4) | (lo & 15)).collect();
        assert_eq!(decoded, raw);
        let sent = bytes.len() - deletion.len() - 1;
        let end = super::super::discard_grid(&mut bytes, sent);
        assert_eq!(&bytes[sent..end], [b"~".as_slice(), deletion].concat());
    }

    #[test]
    fn budget_includes_the_surrounding_transport_and_exact_header() {
        let stamp = GridStamp {
            pane: u32::MAX,
            epoch: NonZeroU32::MAX,
        };
        let size = Winsize {
            ws_col: u16::MAX,
            ws_row: u16::MAX,
            ..SIZE
        };
        let edge = Anchor {
            row: size.ws_row - 1,
            column: size.ws_col - 1,
        };
        let raw = [
            UPDATE_START,
            &vec![b'x'; MAX_TRANSACTION_BYTES / 4],
            UPDATE_END,
        ]
        .concat();
        let mut encoded = raw.clone();
        stamp
            .protect(&mut encoded, size, Some(edge), GridEdit::Draw)
            .unwrap();
        assert!(encoded.len() <= GridStamp::reserve(raw.len()));
        assert!(encoded.starts_with(b"\x1b[=1;4294967295;4294967295;65535;65535;65534;65534;"));
        let prefix = vec![b'x'; MAX_TRANSACTION_BYTES - encoded.len()];
        let mut exact = [prefix.as_slice(), &raw].concat();
        let mut over = exact.clone();
        over.push(b'!');
        let before = over.clone();
        assert!(matches!(
            stamp.protect(&mut over, size, Some(edge), GridEdit::Draw),
            Err(Error::TransactionTooLarge)
        ));
        assert_eq!(over, before);
        stamp
            .protect(&mut exact, size, Some(edge), GridEdit::Draw)
            .unwrap();
        assert_eq!(exact.len(), MAX_TRANSACTION_BYTES);
        assert!(exact.starts_with(&prefix) && exact.ends_with(&encoded));
        assert_eq!(GridStamp::reserve(usize::MAX), usize::MAX);
    }

    #[test]
    fn missing_authority_never_leaks_a_raw_grid_or_loses_id_only_cleanup() {
        let edit = [UPDATE_START, UPDATE_END].concat();
        for anchor in [
            None,
            Some(Anchor {
                column: SIZE.ws_col,
                ..POINT
            }),
            Some(Anchor {
                row: SIZE.ws_row,
                ..POINT
            }),
        ] {
            let mut bytes = edit.clone();
            assert!(matches!(
                STAMP.protect(&mut bytes, SIZE, anchor, GridEdit::Restore),
                Err(Error::InvalidGeometry)
            ));
            assert_eq!(bytes, edit);
            let mut deletion = b"\x1bPtmux;delete\x1b\\".to_vec();
            STAMP
                .protect(&mut deletion, SIZE, anchor, GridEdit::Restore)
                .unwrap();
            assert_eq!(deletion, b"\x1bPtmux;delete\x1b\\");
        }
    }
}
