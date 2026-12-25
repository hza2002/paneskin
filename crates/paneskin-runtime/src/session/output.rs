//! One bounded graphics transaction, owned until its envelope has been sent.
//!
//! The caller supplies authorization and serializes this with application output:
//! once `is_started()` is true, no other output may be interleaved. Syntax ground
//! alone is not authorization. A completed send is not a protocol acknowledgment
//! or evidence that the terminal presented the image.

mod grid;

pub(super) use grid::{GridEdit, GridStamp};
use std::io;

use memchr::memmem;

use super::CHUNK as WRITE_BYTES;
use super::owned_trust::Anchor;
use crate::graphics::{EncodedRequest, pending::RequestToken};

// Bounds one complete graphics request, including base64 and transport
// framing. PTY queues and individual writes have their own, smaller budgets.
pub(super) const MAX_TRANSACTION_BYTES: usize = 1024 * 1024;

// Scheduling target for tmux grid writes, never an atomicity bound.
// A private macOS PTY accepted 768–1024 bytes while writable. The low
// observation kept complete cells together with fewer writes than a
// smaller target. Re-evaluate with both PTY cost and resize replays
// (docs/11-implementation-status.md). Every prefix must be revocable.
pub(super) const ROW_GROUP_BYTES: usize = 768;
pub(super) const MAX_CUP_BYTES: usize = b"\x1b[65536;65536H".len();
pub(super) const MAX_RGB_BYTES: usize = b"\x1b[38;2;255;255;255m".len();

// HVP returns to the app anchor without changing its saved cursor.
// write_slice yields after the complete control. A PTY may still accept
// a shorter prefix, so this does not make an individual group atomic.
pub(super) fn return_to_anchor(output: &mut String, anchor: Anchor) {
    use std::fmt::Write as _;
    write!(
        output,
        "\x1b[{};{}f",
        u32::from(anchor.row) + 1,
        u32::from(anchor.column) + 1
    )
    .expect("String writes succeed");
}

pub(super) fn cup(output: &mut String, row: u16, column: u16) {
    use std::fmt::Write as _;
    write!(
        output,
        "\x1b[{};{}H",
        u32::from(row) + 1,
        u32::from(column) + 1
    )
    .expect("String writes succeed");
}

pub(super) const BEGIN_UPDATE: &str = "\x1b[?2026h";
const END_UPDATE: &str = "\x1b[?2026l";
pub(super) const UPDATE_START: &[u8] = BEGIN_UPDATE.as_bytes();
pub(super) const UPDATE_END: &[u8] = END_UPDATE.as_bytes();

pub(super) fn finish_at_cursor(mut text: String, anchor: Anchor) -> Vec<u8> {
    cup(&mut text, anchor.row, anchor.column);
    text.push_str(END_UPDATE);
    text.into_bytes()
}

/// Start a grid edit on a fresh geometry check, with the full write budget
/// available for the move and restoring CUP. The PTY can still accept a
/// shorter prefix, so revocation remains necessary.
fn write_slice(transaction: &[u8], offset: usize) -> &[u8] {
    let bytes = &transaction[offset..];
    // Include markers that straddle the cut. Search only this write, even
    // when the transaction contains a large inline upload.
    let end = bytes.len().min(WRITE_BYTES + UPDATE_START.len() - 1);
    // Skip byte zero so an edit at the front always makes progress.
    // Lookahead for the longer marker can find a shorter one past the cap.
    let limit = grid::start(&bytes[1..end])
        .map_or(bytes.len(), |offset| offset + 1)
        .min(WRITE_BYTES);
    // A tmux HVP checkpoint precedes the next group's CSI. Check the
    // complete control even when an earlier write ended inside it.
    const CHECKPOINT: &[u8] = b"f\x1b[";
    let scan = &bytes[..bytes.len().min(limit + CHECKPOINT.len() - 1)];
    for end in memmem::find_iter(scan, CHECKPOINT) {
        let final_byte = offset + end;
        let start = final_byte.saturating_sub(MAX_CUP_BYTES - 1);
        let before = &transaction[start..final_byte];
        if let Some(start) = before.iter().rposition(|&b| b == 0x1b)
            && before[start..]
                .strip_prefix(b"\x1b[")
                .is_some_and(|params| params.iter().all(|b| b.is_ascii_digit() || *b == b';'))
        {
            return &bytes[..=end];
        }
    }
    &bytes[..limit]
}

/// Drop unsent edits in our own generated grid updates. Preserve surrounding
/// tmux upload/delete envelopes and direct terminal query fences verbatim.
/// Never apply this to bytes from the application.
pub(super) fn discard_grid(bytes: &mut [u8], sent: usize) -> usize {
    let Some(start) = grid::start(bytes) else {
        return bytes.len();
    };
    if !bytes[start..].starts_with(UPDATE_START) {
        return grid::cancel(bytes, start, sent);
    }
    let Some(last) = memmem::rfind(&bytes[start..], UPDATE_END) else {
        return bytes.len();
    };
    let end = start + last + UPDATE_END.len();
    if sent >= end {
        return bytes.len();
    }
    if sent <= start {
        bytes.copy_within(end.., start);
        return start + bytes.len() - end;
    }
    let mut kept = sent;
    // Finish a split UTF-8 scalar. Never begin another glyph at stale coordinates.
    while kept < end && bytes[kept] & 0xc0 == 0x80 {
        kept += 1;
    }
    let mut open = false;
    let mut moved = false;
    let mut last_cup = None;
    let mut styles = None;
    let mut scan = start;
    while let Some(delta) = bytes[scan..end].iter().position(|&b| b == 0x1b) {
        let from = scan + delta;
        if scan < sent && delta > 0 {
            // Printing after a CUP advances the cursor, even at the anchor.
            last_cup = None;
        }
        // All controls in a generated grid update are CSI. Preserve the
        // open update's SGR restoration and synchronized update pair.
        let Some((offset, &command)) = bytes[from..end]
            .iter()
            .enumerate()
            .find(|&(_, &b)| b.is_ascii_alphabetic() || b == 0x18)
        else {
            break;
        };
        scan = from + offset + 1;
        if command == b'h' {
            open = from < sent;
            moved = false;
        }
        if scan <= sent {
            // HVP marks a return to the anchor between row groups.
            // Repeating the old coordinates after resize could clamp them.
            if matches!(command, b'H' | b'f') {
                moved = command == b'H';
                last_cup = Some((from, scan));
            }
            continue;
        }
        let tail = from.max(sent);
        // UTF-8 continuation and CSI cannot overlap in encoded output.
        kept = kept.min(tail);
        // A cell can have several consecutive SGRs. Defer the whole unsent
        // run until we know whether it styles discarded text or ECH, or
        // restores the pen before a cursor return. Finish split SGRs below.
        if delta > 0 || command == b'X' {
            styles = None;
        }
        if open && from >= sent && command == b'm' {
            styles.get_or_insert(from);
            continue;
        }
        if let Some(first) = styles.take() {
            bytes.copy_within(first..from, kept);
            kept += from - first;
        }
        // A dispatched CUP moved the application's cursor. In every
        // generated update the CUP immediately before the closing marker
        // restores its anchor. Finish that CUP even if it was split.
        // Short relayouts return with CUP between edits. If that CUP
        // already restored the anchor, repeating it can clamp the column.
        let restore = moved
            && command == b'H'
            && bytes[scan..end].starts_with(UPDATE_END)
            && last_cup.is_none_or(|(a, b)| bytes[a..b] != bytes[from..scan]);
        if open && (restore || matches!(command, b'h' | b'l' | b'm')) {
            bytes.copy_within(tail..scan, kept);
            kept += scan - tail;
        } else if from < sent {
            // CAN closes a split CUP or ECH without dispatching it.
            bytes[kept] = 0x18;
            kept += 1;
        }
    }
    bytes.copy_within(end.., kept);
    kept + bytes.len() - end
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rejection {
    Busy,
    InvalidSize,
    Poisoned,
}

#[derive(Debug)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "caller retains image ticket and cancels rejected request"
    )
)]
pub(super) struct Rejected {
    pub reason: Rejection,
    pub request: EncodedRequest,
    pub token: RequestToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Operation {
    pub token: RequestToken,
    pub stale: bool,
}

#[derive(Debug)]
pub(super) enum Outcome {
    Idle,
    Pending,
    Sent(Operation),
    Failed {
        #[cfg_attr(
            not(test),
            expect(
                dead_code,
                reason = "ordinary Session has no graphics admission; fixtures consume tokens"
            )
        )]
        operation: Operation,
        error: io::Error,
    },
    Poisoned,
}

#[derive(Debug)]
pub(super) enum Revocation {
    Unchanged,
    Cancelled {
        #[cfg_attr(
            not(test),
            expect(dead_code, reason = "fixture consumes the returned encoder allocation")
        )]
        request: EncodedRequest,
        token: RequestToken,
    },
    Finishing,
}

struct Pending {
    request: EncodedRequest,
    token: RequestToken,
    offset: usize,
    stale: bool,
}
impl Pending {
    fn operation(&self) -> Operation {
        Operation {
            token: self.token,
            stale: self.stale,
        }
    }
}

#[derive(Default)]
pub(super) struct TransactionWriter {
    pending: Option<Pending>,
    poisoned: bool,
}
impl TransactionWriter {
    /// Takes the existing encoder allocation without copying its bytes. Rejected
    /// ownership is returned with its request token. The caller retains any
    /// physical image ticket separately.
    pub fn submit(&mut self, request: EncodedRequest, token: RequestToken) -> Result<(), Rejected> {
        let reason = if self.poisoned {
            Some(Rejection::Poisoned)
        } else if self.pending.is_some() {
            Some(Rejection::Busy)
        } else if request.transaction().bytes().is_empty()
            || request.transaction().bytes().len() > MAX_TRANSACTION_BYTES
        {
            Some(Rejection::InvalidSize)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(Rejected {
                reason,
                request,
                token,
            });
        }
        // KGP and its tmux envelope contain no CSI. Check every encoder
        // exercised by the test suite without scanning production uploads.
        #[cfg(test)]
        if request.transaction().is_image_only() {
            assert!(memmem::find(request.transaction().bytes(), b"\x1b[").is_none());
        }
        self.pending = Some(Pending {
            request,
            token,
            offset: 0,
            stale: false,
        });
        Ok(())
    }

    /// Unstarted work can be cancelled, then explicitly replaced by submit.
    /// Started work must finish its exact envelope, even after authorization is
    /// revoked. The stale send must not authorize a later select/place action.
    pub fn revoke(&mut self, generation: u64) -> Revocation {
        match self.pending.as_mut() {
            Some(pending) if pending.token.generation == generation => {
                if pending.offset == 0 {
                    let pending = self.pending.take().unwrap();
                    Revocation::Cancelled {
                        request: pending.request,
                        token: pending.token,
                    }
                } else {
                    pending.stale = true;
                    Revocation::Finishing
                }
            }
            _ => Revocation::Unchanged,
        }
    }

    /// An upload and the following grid edit have separate authorization.
    /// Once the edit starts its cleanup also needs the original coordinates.
    pub fn discard_unstarted_grid(&mut self) -> bool {
        let Some(pending) = self
            .pending
            .as_mut()
            .filter(|p| p.stale && !p.request.transaction().is_image_only())
        else {
            return false;
        };
        let bytes = pending.request.transaction().bytes();
        if !grid::start(bytes).is_some_and(|start| pending.offset <= start) {
            return false;
        }
        let len = bytes.len();
        pending.request.compact(pending.offset, discard_grid);
        pending.request.transaction().bytes().len() < len
    }

    /// When geometry is lost, revoke even a partially written cell edit.
    pub fn discard_revoked_grid(&mut self) {
        if let Some(pending) = &mut self.pending
            && pending.stale
            && !pending.request.transaction().is_image_only()
        {
            pending.request.compact(pending.offset, discard_grid);
        }
    }

    /// Revocation can drop the entire unwritten tail at an upload boundary.
    /// Completing that operation needs no terminal readiness.
    pub fn take_completed(&mut self) -> Option<Operation> {
        let pending = self.pending.as_ref()?;
        if pending.offset != pending.request.transaction().bytes().len() {
            return None;
        }
        self.pending.take().map(|pending| pending.operation())
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn is_removal(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.request.is_removal())
    }

    pub fn is_started(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.offset != 0)
    }

    pub fn unstarted(&self) -> Option<(RequestToken, usize)> {
        let pending = self.pending.as_ref()?;
        (pending.offset == 0).then(|| (pending.token, pending.request.transaction().bytes().len()))
    }

    pub fn action_sent(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| {
            pending
                .request
                .action_end
                .is_some_and(|end| pending.offset >= end)
        })
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Makes at most one bounded write attempt. Only the accepted prefix reaches
    /// observe; Interrupted/WouldBlock neither advance nor cancel the operation.
    /// A hard error poisons this writer permanently. In particular, a partially
    /// failed envelope does not establish a legal boundary for application output.
    pub fn write_once(
        &mut self,
        write: impl FnOnce(&[u8]) -> io::Result<usize>,
        observe: impl FnMut(&[u8]),
    ) -> Outcome {
        if self.poisoned {
            return Outcome::Poisoned;
        }
        if let Some(operation) = self.take_completed() {
            return Outcome::Sent(operation);
        }
        let Some(pending) = self.pending.as_mut() else {
            return Outcome::Idle;
        };
        let transaction = pending.request.transaction();
        let bytes = transaction.bytes();
        // write_chunk still caps each attempt. A pure image transfer has no
        // grid boundaries to rediscover after every short write.
        let part = if transaction.is_image_only() {
            &bytes[pending.offset..]
        } else {
            write_slice(bytes, pending.offset)
        };
        match super::write_chunk(part, write, observe) {
            Ok(count) => {
                pending.offset += count;
                if pending.offset < bytes.len() {
                    return Outcome::Pending;
                }
                let operation = pending.operation();
                self.pending = None;
                Outcome::Sent(operation)
            }
            Err(error) => {
                let operation = pending.operation();
                self.pending = None;
                self.poisoned = true;
                Outcome::Failed { operation, error }
            }
        }
    }
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::{Encoder, HeaderCheckedPng, ImageId, Transport};
    use crate::session::tests::{backpressured_socket, graphics_fixture};
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    fn make_request(transport: Transport, png_length: usize) -> EncodedRequest {
        let (_, prepared) = graphics_fixture(transport, png_length);
        prepared.into_request().1
    }

    fn token(generation: u64) -> RequestToken {
        RequestToken {
            generation,
            sequence: 1,
        }
    }

    #[test]
    fn owns_encoder_allocation_and_returns_busy_or_cancelled_requests() {
        let png = HeaderCheckedPng::new(include_bytes!(
            "../../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap();
        let first = Encoder::new(Transport::Direct, MAX_TRANSACTION_BYTES)
            .unwrap()
            .query(ImageId::new(3).unwrap(), png)
            .unwrap();
        let first_pointer = first.transaction().bytes().as_ptr();
        let second = make_request(Transport::Tmux, 0);
        let second_pointer = second.transaction().bytes().as_ptr();
        let mut writer = TransactionWriter::default();
        writer.submit(first, token(1)).unwrap();
        assert_eq!(
            writer
                .pending
                .as_ref()
                .unwrap()
                .request
                .transaction()
                .bytes()
                .as_ptr(),
            first_pointer
        );
        let rejected = writer.submit(second, token(2)).unwrap_err();
        assert_eq!(rejected.reason, Rejection::Busy);
        assert_eq!(
            rejected.request.transaction().bytes().as_ptr(),
            second_pointer
        );
        assert_eq!(writer.pending.as_ref().unwrap().token, token(1));
        assert!(matches!(writer.revoke(2), Revocation::Unchanged));
        match writer.revoke(1) {
            Revocation::Cancelled {
                request,
                token: cancelled,
            } => {
                assert_eq!(cancelled, token(1));
                assert_eq!(request.transaction().bytes().as_ptr(), first_pointer);
            }
            _ => panic!("unstarted transaction must return ownership"),
        }
        writer.submit(rejected.request, token(2)).unwrap();
        assert!(!writer.is_started());
    }

    #[test]
    fn rejects_oversized_encoded_envelopes_without_retaining_them() {
        let request = make_request(Transport::Tmux, MAX_TRANSACTION_BYTES);
        assert!(request.transaction().bytes().len() > MAX_TRANSACTION_BYTES);
        let pointer = request.transaction().bytes().as_ptr();
        let mut writer = TransactionWriter::default();
        let rejected = writer.submit(request, token(1)).unwrap_err();
        assert_eq!(rejected.reason, Rejection::InvalidSize);
        assert_eq!(rejected.request.transaction().bytes().as_ptr(), pointer);
        assert!(matches!(
            writer.write_once(|_| panic!("empty writer"), |_| {}),
            Outcome::Idle
        ));
    }

    #[test]
    fn adding_owned_text_to_a_query_restores_cursor_checkpoints() {
        let encoder = Encoder::new(Transport::Direct, MAX_TRANSACTION_BYTES).unwrap();
        let png = HeaderCheckedPng::new(include_bytes!(
            "../../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap();
        let query = encoder.query(ImageId::new(3).unwrap(), png).unwrap();
        assert!(query.transaction().is_image_only());
        let first = b"\x1b[2;2HA\x1b[1;1f";
        let text = [first.as_slice(), b"\x1b[3;2HB\x1b[1;1f"].concat();
        let mixed = query.with_owned_text(&encoder, text, false).unwrap();
        assert!(!mixed.transaction().is_image_only());
        let mut writer = TransactionWriter::default();
        writer.submit(mixed, token(1)).unwrap();
        let result = writer.write_once(|bytes| Ok(bytes.len()), |bytes| assert_eq!(bytes, first));
        assert!(matches!(result, Outcome::Pending));
    }

    #[test]
    fn every_partial_split_finishes_the_same_direct_or_tmux_envelope() {
        for transport in [Transport::Direct, Transport::Tmux] {
            let expected = make_request(transport, 0).transaction().bytes().to_vec();
            for split in 0..expected.len() {
                let mut writer = TransactionWriter::default();
                let request = make_request(transport, 0);
                assert!(request.transaction().is_image_only());
                writer.submit(request, token(7)).unwrap();
                let mut sent = Vec::new();
                let mut observed = Vec::new();
                if split != 0 {
                    let outcome = writer.write_once(
                        |bytes| {
                            assert_eq!(bytes, write_slice(&expected, 0));
                            sent.extend_from_slice(&bytes[..split]);
                            Ok(split)
                        },
                        |bytes| observed.extend_from_slice(bytes),
                    );
                    assert!(matches!(outcome, Outcome::Pending));
                }
                for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted] {
                    let outcome =
                        writer.write_once(|_| Err(kind.into()), |_| panic!("failed write"));
                    assert!(matches!(outcome, Outcome::Pending));
                    assert_eq!(writer.pending.as_ref().unwrap().offset, split);
                }
                assert_eq!(writer.is_started(), split != 0);
                assert!(matches!(writer.revoke(8), Revocation::Unchanged));
                if split == 0 {
                    let Revocation::Cancelled {
                        request,
                        token: cancelled,
                    } = writer.revoke(7)
                    else {
                        panic!("retryable errors must not make unstarted work uncancellable");
                    };
                    assert_eq!(cancelled, token(7));
                    writer.submit(request, token(8)).unwrap();
                    continue;
                }
                assert!(matches!(writer.revoke(7), Revocation::Finishing));
                assert!(matches!(writer.revoke(7), Revocation::Finishing));
                let outcome = writer.write_once(
                    |bytes| {
                        assert_eq!(bytes, write_slice(&expected, split));
                        sent.extend_from_slice(bytes);
                        Ok(bytes.len())
                    },
                    |bytes| observed.extend_from_slice(bytes),
                );
                assert!(
                    matches!(outcome, Outcome::Sent(operation) if operation == Operation { token: token(7), stale: true })
                );
                assert_eq!(sent, expected);
                assert_eq!(observed, sent);
                assert!(!writer.is_started());
                assert!(!writer.is_poisoned());
                assert!(matches!(
                    writer.write_once(|_| panic!("finished writer"), |_| {}),
                    Outcome::Idle
                ));
            }
        }
    }

    #[test]
    fn hard_errors_and_zero_writes_poison_without_reusing_the_writer() {
        for prefix in 0..make_request(Transport::Direct, 0)
            .transaction()
            .bytes()
            .len()
        {
            for failure in [
                io::ErrorKind::BrokenPipe,
                io::ErrorKind::WriteZero,
                io::ErrorKind::InvalidData,
            ] {
                let mut writer = TransactionWriter::default();
                let request = make_request(Transport::Direct, 0);
                writer.submit(request, token(1)).unwrap();
                if prefix != 0 {
                    assert!(matches!(
                        writer.write_once(|_| Ok(prefix), |_| {}),
                        Outcome::Pending
                    ));
                    assert!(matches!(writer.revoke(1), Revocation::Finishing));
                }
                let outcome = writer.write_once(
                    |bytes| match failure {
                        io::ErrorKind::WriteZero => Ok(0),
                        io::ErrorKind::InvalidData => Ok(bytes.len() + 1),
                        _ => Err(failure.into()),
                    },
                    |_| panic!("failed prefix"),
                );
                assert!(
                    matches!(outcome, Outcome::Failed { operation, error } if operation.token == token(1) && operation.stale == (prefix != 0) && error.kind() == failure)
                );
                assert!(writer.is_poisoned());
                assert!(matches!(writer.revoke(1), Revocation::Unchanged));
                assert!(matches!(
                    writer.write_once(|_| panic!("poisoned writer"), |_| {}),
                    Outcome::Poisoned
                ));
                let rejected = writer
                    .submit(make_request(Transport::Direct, 0), token(2))
                    .unwrap_err();
                assert_eq!(rejected.reason, Rejection::Poisoned);
            }
        }
    }

    #[test]
    fn real_socket_backpressure_preserves_bounded_attempts_and_exact_bytes() {
        let request = make_request(Transport::Tmux, 128 * 1024);
        let expected = request.transaction().bytes().to_vec();
        let mut writer = TransactionWriter::default();
        writer.submit(request, token(9)).unwrap();
        let (mut socket, mut terminal) = backpressured_socket();
        let mut observed = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline);
            let before = observed.len();
            let outcome = writer.write_once(
                |bytes| {
                    assert!(bytes.len() <= crate::session::CHUNK);
                    socket.write(bytes)
                },
                |bytes| observed.extend_from_slice(bytes),
            );
            assert!(matches!(outcome, Outcome::Pending));
            if observed.len() == before {
                break;
            }
        }
        assert!(writer.is_started());
        assert!(observed.len() < expected.len());
        assert!(matches!(writer.revoke(9), Revocation::Finishing));
        let mut actual = Vec::new();
        let mut bytes = [0; 8192];
        let mut sent = false;
        while actual.len() < expected.len() {
            assert!(Instant::now() < deadline);
            if !sent {
                match writer.write_once(
                    |bytes| {
                        assert!(bytes.len() <= crate::session::CHUNK);
                        socket.write(bytes)
                    },
                    |bytes| observed.extend_from_slice(bytes),
                ) {
                    Outcome::Pending => {}
                    Outcome::Sent(operation) => {
                        assert!(operation.stale);
                        sent = true;
                    }
                    outcome => panic!("unexpected {outcome:?}"),
                }
            }
            match terminal.read(&mut bytes) {
                Ok(0) => panic!("unexpected EOF"),
                Ok(count) => actual.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("{error}"),
            }
        }
        assert!(sent);
        assert_eq!(actual, expected);
        assert_eq!(observed, actual);
    }
}
