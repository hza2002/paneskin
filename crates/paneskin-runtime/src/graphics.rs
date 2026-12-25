//! Bounded KGP transactions and physical image ownership for controlled fixtures.
//!
//! This module performs no I/O. The session owns ID reservation, capability and
//! region authorization, protocol serialization, and correlated acknowledgments.
//! `C=1` does not establish general cursor-state safety; placement here is only
//! at an already authorized current cursor, without positioning escape sequences.
//!
//! Protocol reference: <https://sw.kovidgoyal.net/kitty/graphics-protocol/>.

pub mod id_lease;
pub mod input;
pub mod pending;
pub mod placeholder;
pub mod reply;

use std::num::NonZeroU32;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;
const MAX_RGBA_BYTES: u64 = 16 * 1024 * 1024;
const RAW_CHUNK: usize = 3072;
const ENCODED_CHUNK: usize = 4096;
const MAX_FILE_PATH_BYTES: usize = 1024;
const TMUX_PREFIX: &[u8] = b"\x1bPtmux;";
const ST: &[u8] = b"\x1b\\";

static_error! {
    Error {
        InvalidId => "graphics IDs must be nonzero",
        InvalidGeometry => "invalid graphics geometry",
        InvalidPngHeader => "invalid PNG header",
        PayloadTooLarge => "PNG exceeds graphics resource budget",
        TransactionTooLarge => "graphics transaction exceeds transport budget",
        WrongDimensions => "frame dimensions differ from the image canvas",
        InvalidState => "graphics operation is invalid in the current state",
        StaleCompletion => "graphics completion does not match the pending operation",
        SequenceExhausted => "graphics operation sequence exhausted",
    }
}

/// An ID already reserved or assigned to this session. Nonzero is a protocol
/// check, not a proof of uniqueness among applications sharing the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageId(NonZeroU32);
impl ImageId {
    pub fn new(value: u32) -> Result<Self, Error> {
        NonZeroU32::new(value).map(Self).ok_or(Error::InvalidId)
    }
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementId(NonZeroU32);
impl PlacementId {
    pub fn new(value: u32) -> Result<Self, Error> {
        NonZeroU32::new(value).map(Self).ok_or(Error::InvalidId)
    }
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

pub(crate) use crate::presentation::PlacementScale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    width: u32,
    height: u32,
}
impl PixelSize {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::InvalidGeometry);
        }
        if u64::from(width) * u64::from(height) > MAX_RGBA_BYTES / 4 {
            return Err(Error::PayloadTooLarge);
        }
        Ok(Self { width, height })
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
}

/// Only a header/budget check. Full PNG validity, content hash and cache trust
/// must be established by the asset boundary before real-terminal submission.
#[derive(Debug, Clone, Copy)]
pub struct HeaderCheckedPng<'a> {
    bytes: &'a [u8],
    size: PixelSize,
}
impl<'a> HeaderCheckedPng<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PNG_BYTES {
            return Err(Error::PayloadTooLarge);
        }
        if bytes.len() < 33
            || !bytes.starts_with(PNG_SIGNATURE)
            || bytes[8..12] != 13u32.to_be_bytes()
            || &bytes[12..16] != b"IHDR"
        {
            return Err(Error::InvalidPngHeader);
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        Ok(Self {
            bytes,
            size: PixelSize::new(width, height)?,
        })
    }
    pub fn size(self) -> PixelSize {
        self.size
    }
}

/// A verified PNG's byte range in an immutable cache pack. The caller owns
/// the pack lease and authenticates all receiving clients as local.
#[derive(Clone, Copy)]
pub(crate) struct FilePng<'a> {
    path: &'a Path,
    offset: u32,
    length: u32,
}

impl<'a> FilePng<'a> {
    pub(crate) fn new(path: &'a Path, offset: u64, length: u64) -> Result<Self, Error> {
        let bytes = path.as_os_str().as_bytes();
        if !path.is_absolute() || bytes.len() > MAX_FILE_PATH_BYTES || bytes.contains(&0) {
            return Err(Error::InvalidState);
        }
        let offset = u32::try_from(offset).map_err(|_| Error::PayloadTooLarge)?;
        if !(33..=MAX_PNG_BYTES as u64).contains(&length) {
            return Err(Error::PayloadTooLarge);
        }
        Ok(Self {
            path,
            offset,
            length: length as u32,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Direct,
    Tmux,
}

impl Transport {
    fn inline_length(self, data: usize, controls: usize, frame: bool) -> Option<usize> {
        if data == 0 {
            return None;
        }
        // The inline chunk size is divisible by three, so padding occurs only
        // in the last chunk and the total is the length of the full encoding.
        let chunks = data.div_ceil(RAW_CHUNK);
        let encoded = data.div_ceil(3).checked_mul(4)?;
        let (escape, envelope) = match self {
            Transport::Direct => (0, 0),
            Transport::Tmux => (2, TMUX_PREFIX.len() + ST.len()),
        };
        // Each command has ESC_G, a separator, ESC\ and optionally two
        // doubled escape bytes. Continuation headers are "a=f,m=0" or "m=0".
        let markers = 6 + escape;
        let continuation = if frame { 7 } else { 3 };
        encoded
            .checked_add(envelope + markers + 4)?
            .checked_add(controls)?
            .checked_add((chunks - 1).checked_mul(markers + continuation)?)
    }
}

/// Encodes bounded KGP transactions for a selected transport.
/// This is a byte bound, not proof that a particular tmux build accepts it.
#[derive(Debug, Clone, Copy)]
pub struct Encoder {
    transport: Transport,
    max_transaction_bytes: usize,
    barrier_reserve: usize,
}
impl Encoder {
    pub fn new(transport: Transport, max_transaction_bytes: usize) -> Result<Self, Error> {
        if max_transaction_bytes == 0 {
            return Err(Error::TransactionTooLarge);
        }
        Ok(Self {
            transport,
            max_transaction_bytes,
            barrier_reserve: 0,
        })
    }

    /// Leave room for the direct query appended after an upload. Admission
    /// still checks the actual combined length in with_barrier.
    pub(crate) fn with_barrier_reserve(mut self, bytes: usize) -> Self {
        self.barrier_reserve = bytes;
        self
    }

    /// Encode a tagged PNG support query. No terminal image is adopted here.
    pub fn query(
        &self,
        nonce: ImageId,
        png: HeaderCheckedPng<'_>,
    ) -> Result<EncodedRequest, Error> {
        Ok(EncodedRequest {
            action_end: None,
            transaction: self.transfer(
                &format!("a=q,t=d,f=100,i={},q=0", nonce.get()),
                false,
                png,
            )?,
            expected_reply: reply::Expected::Query(nonce),
            requires_positive_ack: true,
            is_removal: false,
        })
    }

    /// Request a terminal-assigned image ID. The caller must correlate the
    /// response and check the assigned ID before adopting the upload.
    pub fn allocate(
        &self,
        number: NonZeroU32,
        png: HeaderCheckedPng<'_>,
    ) -> Result<EncodedRequest, Error> {
        let transaction = self.transfer(&format!("a=t,t=d,f=100,I={number},q=0"), false, png)?;
        Ok(Self::allocation(number, transaction))
    }

    pub(crate) fn allocate_file(
        &self,
        number: NonZeroU32,
        png: FilePng<'_>,
    ) -> Result<EncodedRequest, Error> {
        let transaction = self.transfer_file(&format!("a=t,I={number},q=0"), png)?;
        Ok(Self::allocation(number, transaction))
    }

    fn allocation(number: NonZeroU32, transaction: Transaction) -> EncodedRequest {
        EncodedRequest {
            action_end: None,
            transaction,
            expected_reply: reply::Expected::Allocation(number),
            requires_positive_ack: true,
            is_removal: false,
        }
    }

    /// Upload a virtual placement without asking the terminal to send input.
    /// The caller owns the image ID and emits pane-local placeholder cells
    /// separately. One bounded tmux envelope keeps multipart uploads from
    /// different panes out of the terminal's single pending transfer.
    pub fn virtual_upload(
        &self,
        image: ImageId,
        columns: u16,
        rows: u16,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Transaction, Error> {
        if columns == 0 || rows == 0 {
            return Err(Error::InvalidGeometry);
        }
        let controls = format!(
            "a=T,U=1,i={},p=1,c={columns},r={rows},f=100,t=d,q=2",
            image.get()
        );
        self.transfer(&controls, false, png)
    }

    pub(crate) fn virtual_upload_file(
        &self,
        image: ImageId,
        columns: u16,
        rows: u16,
        png: FilePng<'_>,
    ) -> Result<Transaction, Error> {
        if columns == 0 || rows == 0 {
            return Err(Error::InvalidGeometry);
        }
        self.transfer_file(
            &format!("a=T,U=1,i={},p=1,c={columns},r={rows},q=2", image.get()),
            png,
        )
    }

    pub(crate) fn transfer_file(
        &self,
        controls: &str,
        png: FilePng<'_>,
    ) -> Result<Transaction, Error> {
        self.control(&format!(
            "{controls},f=100,t=f,O={},S={};{}",
            png.offset,
            png.length,
            STANDARD.encode(png.path.as_os_str().as_bytes()),
        ))
    }

    pub(crate) fn transfer(
        &self,
        controls: &str,
        frame: bool,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Transaction, Error> {
        let chunks = png.bytes.len().div_ceil(RAW_CHUNK);
        let length = self
            .transport
            .inline_length(png.bytes.len(), controls.len(), frame)
            .ok_or(Error::TransactionTooLarge)?;
        if length > self.max_transaction_bytes {
            return Err(Error::TransactionTooLarge);
        }
        let reserve = self
            .barrier_reserve
            .min(self.max_transaction_bytes - length);
        let mut bytes = Vec::with_capacity(length + reserve);
        self.begin(&mut bytes);
        let mut encoded = [0; ENCODED_CHUNK];
        for (index, chunk) in png.bytes.chunks(RAW_CHUNK).enumerate() {
            let more = index + 1 != chunks;
            self.append(&mut bytes, b"\x1b_G");
            // Only caller controls can need escaping. All continuation
            // fields are fixed ASCII and fit the preflighted allocation.
            if index == 0 {
                self.append(&mut bytes, controls.as_bytes());
                bytes.push(b',');
            } else if frame {
                bytes.extend_from_slice(b"a=f,");
            }
            bytes.extend_from_slice(if more { b"m=1;" } else { b"m=0;" });
            let encoded_len = STANDARD
                .encode_slice(chunk, &mut encoded)
                .expect("3072 bytes fit a 4096-byte base64 buffer");
            // Base64 never contains ESC, including inside tmux passthrough.
            bytes.extend_from_slice(&encoded[..encoded_len]);
            self.append(&mut bytes, ST);
        }
        self.end(&mut bytes);
        debug_assert_eq!(bytes.len(), length);
        Ok(Transaction::kgp(bytes, controls))
    }

    /// Admit a cached frame size before reading its PNG. Use the widest of the
    /// upload/edit headers, then reserve room for the caller's other commands.
    pub(crate) fn inline_frame_fits(
        length: u64,
        transport: Transport,
        transaction_limit: usize,
        reserve: usize,
    ) -> bool {
        const WIDEST_INITIAL: &str = "a=T,U=1,i=4294967295,p=1,c=65535,r=65535,f=100,t=d,q=2";
        let Ok(length) = usize::try_from(length) else {
            return false;
        };
        if !(33..=MAX_PNG_BYTES).contains(&length) {
            return false;
        }
        transport
            .inline_length(length, WIDEST_INITIAL.len(), true)
            .and_then(|len| len.checked_add(reserve))
            .is_some_and(|total| total <= transaction_limit)
    }

    pub(crate) fn control(&self, controls: &str) -> Result<Transaction, Error> {
        let raw_len = controls
            .len()
            .checked_add(5)
            .ok_or(Error::TransactionTooLarge)?;
        let length = raw_len
            .checked_add(if self.transport == Transport::Tmux {
                TMUX_PREFIX.len() + ST.len() + 2
            } else {
                0
            })
            .ok_or(Error::TransactionTooLarge)?;
        if length > self.max_transaction_bytes {
            return Err(Error::TransactionTooLarge);
        }
        let mut bytes = Vec::with_capacity(length);
        self.begin(&mut bytes);
        self.append(&mut bytes, b"\x1b_G");
        self.append(&mut bytes, controls.as_bytes());
        self.append(&mut bytes, ST);
        self.end(&mut bytes);
        debug_assert_eq!(bytes.len(), length);
        Ok(Transaction::kgp(bytes, controls))
    }
    fn begin(&self, bytes: &mut Vec<u8>) {
        if self.transport == Transport::Tmux {
            bytes.extend_from_slice(TMUX_PREFIX);
        }
    }
    fn end(&self, bytes: &mut Vec<u8>) {
        if self.transport == Transport::Tmux {
            bytes.extend_from_slice(ST);
        }
    }
    fn append(&self, bytes: &mut Vec<u8>, part: &[u8]) {
        if self.transport == Transport::Direct {
            bytes.extend_from_slice(part);
            return;
        }
        for byte in part {
            bytes.push(*byte);
            if *byte == 0x1b {
                bytes.push(0x1b);
            }
        }
    }
}

#[derive(Debug)]
pub struct Transaction {
    bytes: Vec<u8>,
    image_only: bool,
}
impl Transaction {
    // Only the encoder knows the envelope. Payloads (including file names)
    // are base64. Reject the shortcut if a control could introduce a CSI.
    fn kgp(bytes: Vec<u8>, controls: &str) -> Self {
        Self {
            bytes,
            image_only: controls.as_bytes().iter().all(u8::is_ascii_graphic),
        }
    }

    pub(crate) fn raw(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            image_only: false,
        }
    }

    pub(crate) fn is_image_only(&self) -> bool {
        self.image_only
    }

    fn append(&mut self, other: Self) {
        self.image_only &= other.image_only;
        self.bytes.extend(other.bytes);
    }

    pub(crate) fn bytes_mut(&mut self) -> &mut Vec<u8> {
        self.image_only = false;
        &mut self.bytes
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    First,
    Second,
}
impl Slot {
    fn number(self) -> u32 {
        match self {
            Self::First => 1,
            Self::Second => 2,
        }
    }
    fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Static,
    Animated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    image: ImageId,
    sequence: u64,
}
#[derive(Debug)]
pub struct EncodedRequest {
    // End of the final action APC before a direct query barrier. A placement
    // may produce a reply before its trailing cursor restoration is written.
    pub(crate) action_end: Option<usize>,
    transaction: Transaction,
    expected_reply: reply::Expected,
    requires_positive_ack: bool,
    is_removal: bool,
}
impl EncodedRequest {
    pub(crate) fn quiet(transaction: Transaction, image: ImageId, removal: bool) -> Self {
        Self {
            transaction,
            action_end: None,
            expected_reply: reply::Expected::Query(image),
            requires_positive_ack: false,
            is_removal: removal,
        }
    }

    pub(crate) fn is_removal(&self) -> bool {
        self.is_removal
    }

    /// Drop revoked work from a grid transaction without allocating a second
    /// buffer. The already written prefix and any open envelope must survive.
    pub(crate) fn compact(&mut self, sent: usize, compact: fn(&mut [u8], usize) -> usize) {
        debug_assert!(matches!(self.expected_reply, reply::Expected::Query(_)));
        let bytes = self.transaction.bytes_mut();
        let end = compact(bytes, sent);
        debug_assert!((sent..=bytes.len()).contains(&end));
        bytes.truncate(end);
    }

    /// Prefix an owned-surface operation to its direct query fence.
    pub(crate) fn with_owned_text(
        mut self,
        encoder: &Encoder,
        mut text: Vec<u8>,
        removal: bool,
    ) -> Result<Self, Error> {
        if encoder.transport != Transport::Direct {
            return Err(Error::InvalidState);
        }
        if text.len().saturating_add(self.transaction.bytes.len()) > encoder.max_transaction_bytes {
            return Err(Error::TransactionTooLarge);
        }
        text.extend(self.transaction.into_bytes());
        self.transaction = Transaction::raw(text);
        self.is_removal = removal;
        Ok(self)
    }

    /// Append a direct query barrier to the same serialized write transaction.
    pub(crate) fn with_barrier(
        mut self,
        encoder: &Encoder,
        nonce: ImageId,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Self, Error> {
        if encoder.transport != Transport::Direct {
            return Err(Error::InvalidState);
        }
        let query = encoder.query(nonce, png)?;
        if self
            .transaction
            .bytes
            .len()
            .saturating_add(query.transaction.bytes.len())
            > encoder.max_transaction_bytes
        {
            return Err(Error::TransactionTooLarge);
        }
        let end = self
            .transaction
            .bytes
            .windows(ST.len())
            .rposition(|pair| pair == ST)
            .ok_or(Error::InvalidState)?;
        self.action_end = Some(end + ST.len());
        self.transaction.append(query.transaction);
        Ok(self)
    }

    pub fn transaction(&self) -> &Transaction {
        &self.transaction
    }

    /// Expected response fields, derived from the same operation as the bytes.
    /// Matching these fields alone is not reply ownership or completion proof.
    pub fn expected_reply(&self) -> reply::Expected {
        self.expected_reply
    }

    /// A false value still requires verified action support and a correlated
    /// completion barrier. The caller owns query lifetime and input routing.
    /// For Query this describes the query's own ACK. A query-only pending
    /// ledger request has no separate action, so its action-ACK flag is false.
    pub fn requires_positive_ack(&self) -> bool {
        self.requires_positive_ack
    }
}

#[derive(Debug)]
pub struct Prepared {
    ticket: Ticket,
    request: EncodedRequest,
}
impl Prepared {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }
    pub fn transaction(&self) -> &Transaction {
        self.request.transaction()
    }
    pub fn expected_reply(&self) -> reply::Expected {
        self.request.expected_reply()
    }
    pub fn requires_positive_ack(&self) -> bool {
        self.request.requires_positive_ack()
    }
    pub fn into_request(self) -> (Ticket, EncodedRequest) {
        (self.ticket, self.request)
    }
}

#[derive(Debug, Clone, Copy)]
enum Operation {
    Initial,
    Frame(Slot),
    Select(Slot),
    Place,
    Withdraw,
    Delete,
}

/// Physical resource state, independent of logical playback time. Any uncertain
/// completion poisons the handle; only deletion remains legal. Retrying an
/// uncertain append could otherwise allocate a third terminal frame.
#[derive(Debug)]
pub struct Image {
    id: ImageId,
    placement: PlacementId,
    size: PixelSize,
    kind: ImageKind,
    current: Option<Slot>,
    // Reservations surviving completion, including uncertain uploads.
    reserved_frames: usize,
    ready: Option<Slot>,
    placed: bool,
    pending: Option<(Ticket, Operation)>,
    sequence: u64,
    poisoned: bool,
    deleted: bool,
}
impl Image {
    pub fn new(id: ImageId, placement: PlacementId, size: PixelSize, kind: ImageKind) -> Self {
        Self {
            id,
            placement,
            size,
            kind,
            current: None,
            reserved_frames: 0,
            ready: None,
            placed: false,
            pending: None,
            sequence: 0,
            poisoned: false,
            deleted: false,
        }
    }
    pub(crate) fn id(&self) -> ImageId {
        self.id
    }

    /// Adopt a successful initial upload after the caller has correlated its
    /// reply and checked the assigned ID against its registry. This models one
    /// existing frame and grants no display or deletion authority on its own.
    pub fn from_uploaded(
        id: ImageId,
        placement: PlacementId,
        size: PixelSize,
        kind: ImageKind,
    ) -> Self {
        Self {
            current: Some(Slot::First),
            reserved_frames: 1,
            ..Self::new(id, placement, size, kind)
        }
    }

    pub fn current_slot(&self) -> Option<Slot> {
        self.current
    }
    /// Conservative reservation count, including uploads whose result is uncertain.
    /// After deletion this is released ownership, not proof that the terminal's
    /// allocator, GPU or scrollback references have returned memory to the OS.
    pub fn allocated_frames(&self) -> usize {
        match self.pending {
            Some((_, Operation::Initial)) => 1,
            Some((_, Operation::Frame(_))) => 2,
            _ => self.reserved_frames,
        }
    }
    pub fn is_placed(&self) -> bool {
        self.placed
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub fn stage_initial(
        &mut self,
        encoder: &Encoder,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Prepared, Error> {
        self.available()?;
        if self.current.is_some() {
            return Err(Error::InvalidState);
        }
        self.dimensions(png)?;
        let tx = encoder.transfer(
            &format!("a=t,t=d,f=100,i={},q=0", self.id.get()),
            false,
            png,
        )?;
        self.stage(Operation::Initial, tx)
    }
    pub fn stage_frame(
        &mut self,
        encoder: &Encoder,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Prepared, Error> {
        self.stage_frame_with(png, ",t=d,f=100", |controls| {
            encoder.transfer(controls, true, png)
        })
    }

    pub(crate) fn stage_file_frame(
        &mut self,
        encoder: &Encoder,
        png: HeaderCheckedPng<'_>,
        file: FilePng<'_>,
    ) -> Result<Prepared, Error> {
        self.stage_frame_with(png, "", |controls| encoder.transfer_file(controls, file))
    }

    fn stage_frame_with(
        &mut self,
        png: HeaderCheckedPng<'_>,
        medium: &str,
        transfer: impl FnOnce(&str) -> Result<Transaction, Error>,
    ) -> Result<Prepared, Error> {
        self.available()?;
        if self.kind != ImageKind::Animated || self.ready.is_some() {
            return Err(Error::InvalidState);
        }
        let target = self.current.ok_or(Error::InvalidState)?.other();
        self.dimensions(png)?;
        let controls = if self.reserved_frames == 1 {
            format!("a=f{medium},i={},X=1,q=0", self.id.get())
        } else {
            format!(
                "a=f{medium},i={},r={},X=1,q=0",
                self.id.get(),
                target.number()
            )
        };
        let tx = transfer(&controls)?;
        self.stage(Operation::Frame(target), tx)
    }
    /// Forget an acknowledged noncurrent update without freeing its slot.
    pub(crate) fn discard_ready(&mut self) -> Result<(), Error> {
        self.available()?;
        self.ready.take().ok_or(Error::InvalidState)?;
        Ok(())
    }

    pub fn stage_select(&mut self, encoder: &Encoder) -> Result<Prepared, Error> {
        self.available()?;
        let target = self.ready.ok_or(Error::InvalidState)?;
        let tx = encoder.control(&format!(
            "a=a,i={},s=1,c={},q=0",
            self.id.get(),
            target.number()
        ))?;
        self.stage(Operation::Select(target), tx)
    }
    /// The cursor is already at the authorized origin. This emits no positioning,
    /// saving, restoring, wrapping-mode changes or screen-state resets.
    pub fn stage_place_at_cursor(
        &mut self,
        encoder: &Encoder,
        columns: u32,
        rows: u32,
        z: u32,
    ) -> Result<Prepared, Error> {
        self.available()?;
        if self.current.is_none() || columns == 0 || rows == 0 || z > i32::MAX as u32 {
            return Err(Error::InvalidGeometry);
        }
        let tx = encoder.control(&format!(
            "a=p,i={},p={},c={columns},r={rows},z={z},C=1,q=0",
            self.id.get(),
            self.placement.get()
        ))?;
        self.stage(Operation::Place, tx)
    }

    /// Place an image and restore a caller-verified CUP anchor.
    /// Only the owned direct experiment may call this. The caller proves both
    /// positions, current origin/margin state, and no pending wrap.
    pub(crate) fn stage_owned_place(
        &mut self,
        encoder: &Encoder,
        destination: (u16, u16),
        anchor: (u16, u16),
        scale: PlacementScale,
    ) -> Result<Prepared, Error> {
        self.stage_owned_placement(encoder, destination, anchor, scale, None)
    }

    pub(crate) fn stage_owned_overlay(
        &mut self,
        encoder: &Encoder,
        destination: (u16, u16),
        anchor: (u16, u16),
        size: (u16, u16),
    ) -> Result<Prepared, Error> {
        self.stage_owned_placement(
            encoder,
            destination,
            anchor,
            PlacementScale::Native,
            Some(size),
        )
    }

    fn stage_owned_placement(
        &mut self,
        encoder: &Encoder,
        destination: (u16, u16),
        anchor: (u16, u16),
        scale: PlacementScale,
        overlay: Option<(u16, u16)>,
    ) -> Result<Prepared, Error> {
        self.available()?;
        if encoder.transport != Transport::Direct || self.current.is_none() {
            return Err(Error::InvalidState);
        }
        let cup = |(row, column)| format!("\x1b[{};{}H", u32::from(row) + 1, u32::from(column) + 1);
        let mut controls = format!("a=p,i={},p={},C=1,q=0", self.id.get(), self.placement.get());
        match scale {
            PlacementScale::Native => {}
            PlacementScale::Columns(0) | PlacementScale::Rows(0) => {
                return Err(Error::InvalidGeometry);
            }
            PlacementScale::Columns(columns) => controls.push_str(&format!(",c={columns}")),
            PlacementScale::Rows(rows) => controls.push_str(&format!(",r={rows}")),
        }
        if let Some((columns, rows)) = overlay {
            if columns == 0 || rows == 0 {
                return Err(Error::InvalidGeometry);
            }
            controls.push_str(&format!(",c={columns},r={rows},z=1"));
        }
        let place = encoder.control(&controls)?;
        let begin = cup(destination);
        let end = cup(anchor);
        let length = begin.len() + place.bytes.len() + end.len();
        if length > encoder.max_transaction_bytes {
            return Err(Error::TransactionTooLarge);
        }
        let mut bytes = Vec::with_capacity(length);
        bytes.extend_from_slice(begin.as_bytes());
        bytes.extend(place.bytes);
        bytes.extend_from_slice(end.as_bytes());
        self.stage(Operation::Place, Transaction::raw(bytes))
    }
    pub fn stage_withdraw(&mut self, encoder: &Encoder) -> Result<Prepared, Error> {
        self.available()?;
        if !self.placed {
            return Err(Error::InvalidState);
        }
        let tx = encoder.control(&format!(
            "a=d,d=i,i={},p={},q=0",
            self.id.get(),
            self.placement.get()
        ))?;
        self.stage(Operation::Withdraw, tx)
    }
    pub fn stage_delete(&mut self, encoder: &Encoder) -> Result<Prepared, Error> {
        if self.pending.is_some() || self.deleted {
            return Err(Error::InvalidState);
        }
        let tx = encoder.control(&format!("a=d,d=I,i={},q=0", self.id.get()))?;
        self.stage(Operation::Delete, tx)
    }
    /// Cancel a prepared operation only when the writer proves that none of its
    /// bytes were sent. This rolls back reservations, not terminal effects.
    /// A partial or uncertain send must use complete(ticket, false) instead.
    pub fn cancel_unsent(&mut self, ticket: Ticket) -> Result<(), Error> {
        if !matches!(self.pending, Some((pending, _)) if pending == ticket) {
            return Err(Error::StaleCompletion);
        }
        self.pending = None;
        Ok(())
    }

    /// `accepted` requires the caller's correlated protocol/transport completion
    /// evidence, not merely queueing bytes. It never means screen-present.
    pub fn complete(&mut self, ticket: Ticket, accepted: bool) -> Result<(), Error> {
        let Some((pending_ticket, operation)) = self.pending else {
            return Err(Error::StaleCompletion);
        };
        if pending_ticket != ticket {
            return Err(Error::StaleCompletion);
        }
        self.reserved_frames = self.allocated_frames();
        self.pending = None;
        if !accepted {
            self.poisoned = true;
            self.ready = None;
            return Ok(());
        }
        match operation {
            Operation::Initial => self.current = Some(Slot::First),
            Operation::Frame(slot) => self.ready = Some(slot),
            Operation::Select(slot) => {
                self.current = Some(slot);
                self.ready = None;
            }
            Operation::Place => self.placed = true,
            Operation::Withdraw => self.placed = false,
            Operation::Delete => {
                self.deleted = true;
                self.current = None;
                self.reserved_frames = 0;
                self.ready = None;
                self.placed = false;
            }
        }
        Ok(())
    }
    fn available(&self) -> Result<(), Error> {
        if self.pending.is_some() || self.poisoned || self.deleted {
            Err(Error::InvalidState)
        } else {
            Ok(())
        }
    }
    fn dimensions(&self, png: HeaderCheckedPng<'_>) -> Result<(), Error> {
        if png.size != self.size {
            Err(Error::WrongDimensions)
        } else {
            Ok(())
        }
    }
    fn stage(&mut self, operation: Operation, transaction: Transaction) -> Result<Prepared, Error> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(Error::SequenceExhausted)?;
        let ticket = Ticket {
            image: self.id,
            sequence: self.sequence,
        };
        self.pending = Some((ticket, operation));
        Ok(Prepared {
            ticket,
            request: EncodedRequest {
                action_end: None,
                transaction,
                expected_reply: reply::Expected::Image {
                    image: self.id,
                    placement: matches!(operation, Operation::Place | Operation::Withdraw)
                        .then_some(self.placement),
                    frame: match operation {
                        Operation::Frame(slot) => NonZeroU32::new(slot.number()),
                        _ => None,
                    },
                },
                requires_positive_ack: matches!(
                    operation,
                    Operation::Initial | Operation::Frame(_) | Operation::Place
                ),
                is_removal: matches!(operation, Operation::Withdraw | Operation::Delete),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn virtual_upload_bounds_all_chunks_in_one_passthrough() {
        let data = png_bytes(RAW_CHUNK + 5);
        let png = HeaderCheckedPng::new(&data).unwrap();
        let id = ImageId::new(66051).unwrap();
        let upload = |limit| {
            Encoder::new(Transport::Tmux, limit)
                .unwrap()
                .virtual_upload(id, 52, 21, png)
        };
        let tx = upload(8192).unwrap();
        let bytes = tx.bytes();
        let expected = format!(
            "\x1bPtmux;\x1b\x1b_Ga=T,U=1,i=66051,p=1,c=52,r=21,f=100,t=d,q=2,m=1;{}\x1b\x1b\\\x1b\x1b_Gm=0;{}\x1b\x1b\\\x1b\\",
            STANDARD.encode(&data[..RAW_CHUNK]),
            STANDARD.encode(&data[RAW_CHUNK..])
        );
        assert_eq!(bytes, expected.as_bytes());
        assert_eq!(upload(bytes.len()).unwrap().bytes(), bytes);
        assert_eq!(
            upload(bytes.len() - 1).unwrap_err(),
            Error::TransactionTooLarge
        );
    }

    #[test]
    fn local_upload_announces_a_bounded_pack_range_and_no_png_bytes() {
        let id = ImageId::new(66051).unwrap();
        let pack = Path::new("/private/cache path/frames.bin");
        let frame = FilePng::new(pack, 61_234, 1_234_567).unwrap();
        let upload = |limit| {
            Encoder::new(Transport::Tmux, limit)
                .unwrap()
                .virtual_upload_file(id, 52, 21, frame)
        };
        let expected = format!(
            "\x1bPtmux;\x1b\x1b_Ga=T,U=1,i=66051,p=1,c=52,r=21,q=2,f=100,t=f,O=61234,S=1234567;{}\x1b\x1b\\\x1b\\",
            STANDARD.encode(pack.as_os_str().as_bytes())
        );
        assert_eq!(upload(expected.len()).unwrap().bytes(), expected.as_bytes());
        assert_eq!(
            upload(expected.len() - 1).unwrap_err(),
            Error::TransactionTooLarge
        );
        assert!(FilePng::new(pack, u64::from(u32::MAX) + 1, 40).is_err());
        assert!(FilePng::new(pack, 0, MAX_PNG_BYTES as u64 + 1).is_err());
        assert!(FilePng::new(Path::new("relative/frames.bin"), 0, 40).is_err());
    }

    #[test]
    fn reserved_barrier_reuses_the_upload_buffer_and_preserves_wire_bytes() {
        let encoder = encoder(Transport::Direct);
        let large = png_bytes(128 * 1024);
        let small = png_bytes(82);
        let probe = HeaderCheckedPng::new(&small).unwrap();
        let nonce = ImageId::new(u32::MAX).unwrap();
        let barrier = encoder.query(nonce, probe).unwrap();
        let upload = |enc: &Encoder| {
            enc.allocate(
                NonZeroU32::new(7).unwrap(),
                HeaderCheckedPng::new(&large).unwrap(),
            )
            .unwrap()
        };
        let expected = upload(&encoder)
            .with_barrier(&encoder, nonce, probe)
            .unwrap();
        let reserved = encoder.with_barrier_reserve(barrier.transaction().bytes().len());
        let request = upload(&reserved);
        let buffer = request.transaction().bytes.as_ptr();
        let capacity = request.transaction().bytes.capacity();
        let actual = request.with_barrier(&reserved, nonce, probe).unwrap();
        assert_eq!(actual.transaction().bytes().as_ptr(), buffer);
        assert_eq!(actual.transaction().bytes.capacity(), capacity);
        assert_eq!(actual.transaction().bytes(), expected.transaction().bytes());
        assert_eq!(actual.action_end, expected.action_end);
    }

    #[test]
    fn direct_file_playback_requests_the_same_allocation_and_frame_acknowledgments() {
        let encoder = encoder(Transport::Direct);
        let path = Path::new("/private/tmp/ps-local-test/frames");
        let file = FilePng::new(path, 20_480, 1_090_000).unwrap();
        let number = NonZeroU32::new(31).unwrap();
        let allocation = encoder.allocate_file(number, file).unwrap();
        assert_eq!(
            allocation.expected_reply(),
            reply::Expected::Allocation(number)
        );
        assert!(allocation.requires_positive_ack());
        assert!(allocation.transaction().is_image_only());
        assert!(
            allocation
                .transaction()
                .bytes()
                .starts_with(b"\x1b_Ga=t,I=31,q=0,f=100,t=f,O=20480,S=1090000;")
        );

        let raw = png_bytes(128);
        let png = HeaderCheckedPng::new(&raw).unwrap();
        let id = ImageId::new(42).unwrap();
        let mut image = Image::from_uploaded(
            id,
            PlacementId::new(7).unwrap(),
            png.size(),
            ImageKind::Animated,
        );
        let frame = image.stage_file_frame(&encoder, png, file).unwrap();
        assert_eq!(
            frame.expected_reply(),
            reply::Expected::Image {
                image: id,
                placement: None,
                frame: NonZeroU32::new(2),
            }
        );
        assert!(frame.requires_positive_ack());
        assert!(
            frame
                .transaction()
                .bytes()
                .starts_with(b"\x1b_Ga=f,i=42,X=1,q=0,f=100,t=f,O=20480,S=1090000;")
        );
        let (ticket, _) = frame.into_request();
        image.complete(ticket, true).unwrap();
        let select = image.stage_select(&encoder).unwrap();
        assert!(select.transaction().is_image_only());
        assert_eq!(
            select.transaction().bytes(),
            b"\x1b_Ga=a,i=42,s=1,c=2,q=0\x1b\\"
        );
        image.complete(select.ticket(), true).unwrap();
        let place = image
            .stage_owned_place(&encoder, (3, 4), (7, 8), PlacementScale::Native)
            .unwrap();
        let fenced = place
            .into_request()
            .1
            .with_barrier(&encoder, id, png)
            .unwrap();
        assert!(!fenced.transaction().is_image_only());
    }

    fn png_bytes(length: usize) -> Vec<u8> {
        // Header-only synthetic wire payload, deliberately not a full PNG decoder
        // fixture. Terminal acceptance of PNG bodies belongs to the asset/probe tests.
        let mut bytes = vec![0; length.max(33)];
        bytes[..8].copy_from_slice(PNG_SIGNATURE);
        bytes[8..12].copy_from_slice(&13u32.to_be_bytes());
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&1u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_be_bytes());
        bytes[24] = 8;
        bytes[25] = 6;
        for (index, byte) in bytes[33..].iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        bytes
    }
    fn image(kind: ImageKind) -> Image {
        Image::new(
            ImageId::new(123).unwrap(),
            PlacementId::new(7).unwrap(),
            PixelSize::new(1, 1).unwrap(),
            kind,
        )
    }
    fn encoder(transport: Transport) -> Encoder {
        Encoder::new(transport, 256 * 1024).unwrap()
    }
    fn finish(image: &mut Image, prepared: &Prepared) {
        image.complete(prepared.ticket(), true).unwrap();
    }
    #[test]
    fn unsent_cancellation_restores_reservations_and_rejects_old_tickets() {
        let encoder = encoder(Transport::Direct);
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let mut image = image(ImageKind::Animated);
        let first = image.stage_initial(&encoder, png).unwrap();
        assert_eq!(image.allocated_frames(), 1);
        image.cancel_unsent(first.ticket()).unwrap();
        assert_eq!(image.allocated_frames(), 0);
        assert!(!image.is_poisoned());
        let initial = image.stage_initial(&encoder, png).unwrap();
        assert_eq!(
            image.cancel_unsent(first.ticket()),
            Err(Error::StaleCompletion)
        );
        finish(&mut image, &initial);
        let append = image.stage_frame(&encoder, png).unwrap();
        assert_eq!(image.allocated_frames(), 2);
        image.cancel_unsent(append.ticket()).unwrap();
        assert_eq!(image.allocated_frames(), 1);
        let append = image.stage_frame(&encoder, png).unwrap();
        finish(&mut image, &append);
        let select = image.stage_select(&encoder).unwrap();
        image.cancel_unsent(select.ticket()).unwrap();
        assert_eq!(image.current_slot(), Some(Slot::First));
        assert_eq!(image.allocated_frames(), 2);
        let select = image.stage_select(&encoder).unwrap();
        finish(&mut image, &select);
        assert_eq!(image.current_slot(), Some(Slot::Second));
        let place = image.stage_place_at_cursor(&encoder, 1, 1, 0).unwrap();
        image.cancel_unsent(place.ticket()).unwrap();
        assert!(!image.is_placed());
        let place = image.stage_place_at_cursor(&encoder, 1, 1, 0).unwrap();
        finish(&mut image, &place);
        let withdraw = image.stage_withdraw(&encoder).unwrap();
        image.cancel_unsent(withdraw.ticket()).unwrap();
        assert!(image.is_placed());
        let delete = image.stage_delete(&encoder).unwrap();
        image.cancel_unsent(delete.ticket()).unwrap();
        assert_eq!(image.allocated_frames(), 2);
        assert!(image.is_placed());
        let frame = image.stage_frame(&encoder, png).unwrap();
        image.complete(frame.ticket(), false).unwrap();
        let delete = image.stage_delete(&encoder).unwrap();
        image.cancel_unsent(delete.ticket()).unwrap();
        assert!(
            image.is_poisoned(),
            "cancellation must not clear an earlier failure"
        );
        assert_eq!(image.allocated_frames(), 2);
    }

    fn raw(transport: Transport, bytes: &[u8]) -> Vec<u8> {
        if transport == Transport::Direct {
            return bytes.to_vec();
        }
        assert!(bytes.starts_with(TMUX_PREFIX));
        assert!(bytes.ends_with(ST));
        let mut result = Vec::new();
        let middle = &bytes[TMUX_PREFIX.len()..bytes.len() - ST.len()];
        let mut index = 0;
        while index < middle.len() {
            result.push(middle[index]);
            if middle[index] == 0x1b {
                assert_eq!(middle.get(index + 1), Some(&0x1b));
                index += 1;
            }
            index += 1;
        }
        result
    }
    fn commands(bytes: &[u8]) -> Vec<(BTreeMap<String, String>, Vec<u8>)> {
        let mut commands = Vec::new();
        let mut remaining = bytes;
        while !remaining.is_empty() {
            assert!(remaining.starts_with(b"\x1b_G"));
            let end = remaining.windows(2).position(|w| w == ST).unwrap();
            let command = &remaining[3..end];
            let separator = command
                .iter()
                .position(|b| *b == b';')
                .unwrap_or(command.len());
            let header = std::str::from_utf8(&command[..separator])
                .unwrap()
                .split(',')
                .map(|pair| {
                    let (key, value) = pair.split_once('=').unwrap();
                    (key.to_owned(), value.to_owned())
                })
                .collect();
            let payload = if separator < command.len() {
                command[separator + 1..].to_vec()
            } else {
                Vec::new()
            };
            commands.push((header, payload));
            remaining = &remaining[end + 2..];
        }
        commands
    }

    #[test]
    fn multipart_uploads_round_trip_in_one_exactly_budgeted_transaction() {
        // Exercise both sides of each chunk boundary and all base64 paddings.
        let boundaries = (1..=4).flat_map(|n| n * RAW_CHUNK - 2..=n * RAW_CHUNK + 2);
        for length in boundaries.chain([33, 34, 35, 10_001]) {
            let bytes = png_bytes(length);
            let png = HeaderCheckedPng::new(&bytes).unwrap();
            for transport in [Transport::Direct, Transport::Tmux] {
                let enc = encoder(transport);
                let mut animated = image(ImageKind::Animated);
                let initial = animated.stage_initial(&enc, png).unwrap();
                assert_eq!(animated.allocated_frames(), 1);
                assert!(animated.current_slot().is_none());
                finish(&mut animated, &initial);
                let frame = animated.stage_frame(&enc, png).unwrap();
                let upload = enc.virtual_upload(animated.id(), 52, 21, png).unwrap();
                // Encode the complete image first, then split the base64
                // independently of the encoder's raw-byte chunking.
                let base64 = STANDARD.encode(&bytes);
                let check = |tx: &Transaction, first: &str, continuation: &str| {
                    let chunks = base64.as_bytes().chunks(4096);
                    let count = chunks.len();
                    let mut expected = Vec::new();
                    for (index, payload) in chunks.enumerate() {
                        let fields = if index == 0 { first } else { continuation };
                        let more = usize::from(index + 1 != count);
                        expected.extend_from_slice(format!("\x1b_G{fields}m={more};").as_bytes());
                        expected.extend_from_slice(payload);
                        expected.extend_from_slice(ST);
                    }
                    assert_eq!(raw(transport, tx.bytes()), expected);
                };
                check(initial.transaction(), "a=t,t=d,f=100,i=123,q=0,", "");
                check(frame.transaction(), "a=f,t=d,f=100,i=123,X=1,q=0,", "a=f,");
                check(&upload, "a=T,U=1,i=123,p=1,c=52,r=21,f=100,t=d,q=2,", "");
                let limit = initial.transaction().bytes().len();
                let mut retry = image(ImageKind::Animated);
                let stage = |image: &mut Image, limit| {
                    image.stage_initial(&Encoder::new(transport, limit).unwrap(), png)
                };
                assert!(matches!(
                    stage(&mut retry, limit - 1),
                    Err(Error::TransactionTooLarge)
                ));
                assert_eq!(retry.allocated_frames(), 0);
                assert!(retry.pending.is_none());
                let exact = stage(&mut retry, limit).unwrap();
                assert_eq!(exact.transaction().bytes(), initial.transaction().bytes());
            }
        }
    }

    #[test]
    fn inline_headers_preserve_the_exact_upload_and_edit_stream() {
        for transport in [Transport::Direct, Transport::Tmux] {
            for (controls, frame) in [("a=t,i=42", false), ("a=f,i=42,r=2", true)] {
                let bytes = png_bytes(RAW_CHUNK * 2 + 1);
                let png = HeaderCheckedPng::new(&bytes).unwrap();
                let encoded = STANDARD.encode(&bytes);
                let (first, rest) = encoded.split_at(ENCODED_CHUNK);
                let (middle, last) = rest.split_at(ENCODED_CHUNK);
                let continuation = if frame { "a=f," } else { "" };
                let expected = format!(
                    "\x1b_G{controls},m=1;{first}\x1b\\\
                     \x1b_G{continuation}m=1;{middle}\x1b\\\
                     \x1b_G{continuation}m=0;{last}\x1b\\"
                );
                let tx = encoder(transport).transfer(controls, frame, png).unwrap();
                assert_eq!(raw(transport, tx.bytes()), expected.as_bytes());
            }
        }
    }

    #[test]
    fn animation_continuations_include_frame_action() {
        let bytes = png_bytes(10001);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Tmux);
        let mut image = image(ImageKind::Animated);
        let initial = image.stage_initial(&enc, png).unwrap();
        finish(&mut image, &initial);
        let frame = image.stage_frame(&enc, png).unwrap();
        let decoded = raw(Transport::Tmux, frame.transaction().bytes());
        let packets = commands(&decoded);
        assert!(!packets[0].0.contains_key("r"));
        for (header, payload) in &packets {
            assert_eq!(header["a"], "f");
            assert!(payload.len() <= ENCODED_CHUNK);
        }
        for (header, _) in &packets[1..] {
            assert_eq!(header.len(), 2);
        }
    }

    #[test]
    fn query_and_allocation_encode_exact_budgeted_requests() {
        let bytes = png_bytes(RAW_CHUNK + 1);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let nonce = ImageId::new(123).unwrap();
        let number = NonZeroU32::new(456).unwrap();
        for transport in [Transport::Direct, Transport::Tmux] {
            for allocation in [false, true] {
                let encode = |encoder: &Encoder| {
                    if allocation {
                        encoder.allocate(number, png)
                    } else {
                        encoder.query(nonce, png)
                    }
                };
                let request = encode(&encoder(transport)).unwrap();
                assert!(request.requires_positive_ack());
                let (action, field, id, expected) = if allocation {
                    ("t", "I", "456", reply::Expected::Allocation(number))
                } else {
                    ("q", "i", "123", reply::Expected::Query(nonce))
                };
                assert_eq!(request.expected_reply(), expected);
                let wire = request.transaction().bytes();
                let decoded = raw(transport, wire);
                let packets = commands(&decoded);
                assert_eq!(packets.len(), 2);
                let (first, _) = &packets[0];
                assert_eq!(first["a"], action);
                assert_eq!(first[field], id);
                assert_eq!(first["t"], "d");
                assert_eq!(first["f"], "100");
                assert_eq!(first["q"], "0");
                assert_eq!(first["m"], "1");
                assert_eq!(first.len(), 6);
                assert_eq!(packets[1].0, BTreeMap::from([("m".into(), "0".into())]));
                let payload: Vec<u8> = packets
                    .iter()
                    .flat_map(|(_, payload)| STANDARD.decode(payload).unwrap())
                    .collect();
                assert_eq!(payload, bytes);
                assert_eq!(
                    encode(&Encoder::new(transport, wire.len()).unwrap())
                        .unwrap()
                        .transaction()
                        .bytes(),
                    wire
                );
                assert!(matches!(
                    encode(&Encoder::new(transport, wire.len() - 1).unwrap()),
                    Err(Error::TransactionTooLarge)
                ));
            }
        }
    }

    #[test]
    fn adopting_an_upload_starts_with_one_frame_and_keeps_the_two_slot_cap() {
        let encoder = encoder(Transport::Direct);
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let mut image = Image::from_uploaded(
            ImageId::new(123).unwrap(),
            PlacementId::new(7).unwrap(),
            PixelSize::new(1, 1).unwrap(),
            ImageKind::Animated,
        );
        assert_eq!(image.current_slot(), Some(Slot::First));
        assert_eq!(image.allocated_frames(), 1);
        assert!(!image.is_placed());
        assert!(matches!(
            image.stage_initial(&encoder, png),
            Err(Error::InvalidState)
        ));

        let append = image.stage_frame(&encoder, png).unwrap();
        assert!(
            !commands(append.transaction().bytes())[0]
                .0
                .contains_key("r")
        );
        let byte_address = append.transaction().bytes().as_ptr();
        let expected_response = append.expected_reply();
        let (ticket, encoded) = append.into_request();
        assert_eq!(encoded.transaction().bytes().as_ptr(), byte_address);
        assert_eq!(encoded.expected_reply(), expected_response);
        image.complete(ticket, true).unwrap();
        assert_eq!(image.allocated_frames(), 2);
        let select = image.stage_select(&encoder).unwrap();
        finish(&mut image, &select);
        assert_eq!(image.current_slot(), Some(Slot::Second));

        let replacement = image.stage_frame(&encoder, png).unwrap();
        assert_eq!(commands(replacement.transaction().bytes())[0].0["r"], "1");
        finish(&mut image, &replacement);
        assert_eq!(image.allocated_frames(), 2);
        let delete = image.stage_delete(&encoder).unwrap();
        assert_eq!(commands(delete.transaction().bytes())[0].0["i"], "123");
        finish(&mut image, &delete);
        assert_eq!(image.current_slot(), None);
        assert_eq!(image.allocated_frames(), 0);
    }

    #[test]
    fn repeated_updates_never_allocate_third_frame_or_write_current_slot() {
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Direct);
        // Repeat each four-step trace of cancel, discard and select over
        // 100 updates, including re-edits of both physical slots.
        for trace in 0..3_u32.pow(4) {
            let mut image = image(ImageKind::Animated);
            let initial = image.stage_initial(&enc, png).unwrap();
            finish(&mut image, &initial);
            let (mut frames, mut current) = (1, 1);
            let mut stale = initial.ticket();
            for round in 0..100 {
                let action = trace / 3_u32.pow(round % 4) % 3;
                let frame = image.stage_frame(&enc, png).unwrap();
                let header = &commands(frame.transaction().bytes())[0].0;
                let target = 3 - current;
                assert_eq!(header["X"], "1");
                let edit = header.get("r").map(|slot| slot.parse::<u32>().unwrap());
                assert_eq!(edit, (frames == 2).then_some(target));
                assert_eq!(image.allocated_frames(), 2);
                assert_eq!(image.complete(stale, true), Err(Error::StaleCompletion));
                stale = frame.ticket();
                assert!(image.discard_ready().is_err());
                assert!(matches!(image.stage_select(&enc), Err(Error::InvalidState)));
                if action == 0 {
                    image.cancel_unsent(frame.ticket()).unwrap();
                } else {
                    finish(&mut image, &frame);
                    frames = 2;
                    assert_eq!(image.current_slot().unwrap().number(), current);
                    if action == 1 {
                        image.discard_ready().unwrap();
                        assert!(image.stage_select(&enc).is_err());
                    } else {
                        let select = image.stage_select(&enc).unwrap();
                        let header = &commands(select.transaction().bytes())[0].0;
                        assert_eq!(header["a"], "a");
                        assert_eq!(header["s"], "1");
                        assert_eq!(header["c"], target.to_string());
                        finish(&mut image, &select);
                        current = target;
                    }
                }
                assert_eq!(image.current_slot().unwrap().number(), current);
                assert_eq!(image.allocated_frames(), frames);
            }
        }
    }

    #[test]
    fn uncertain_upload_poison_prevents_append_retry_and_allows_only_owned_delete() {
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Direct);
        let mut image = image(ImageKind::Animated);
        let initial = image.stage_initial(&enc, png).unwrap();
        finish(&mut image, &initial);
        let frame = image.stage_frame(&enc, png).unwrap();
        image.complete(frame.ticket(), false).unwrap();
        assert!(image.is_poisoned());
        assert_eq!(image.allocated_frames(), 2);
        assert!(matches!(
            image.stage_frame(&enc, png),
            Err(Error::InvalidState)
        ));
        assert!(matches!(image.stage_select(&enc), Err(Error::InvalidState)));
        let delete = image.stage_delete(&enc).unwrap();
        let packet = commands(delete.transaction().bytes());
        assert_eq!(packet[0].0["a"], "d");
        assert_eq!(packet[0].0["d"], "I");
        assert_eq!(packet[0].0["i"], "123");
        assert!(!packet[0].0.contains_key("p"));
        finish(&mut image, &delete);
        assert_eq!(image.allocated_frames(), 0);
        assert!(matches!(
            image.stage_initial(&enc, png),
            Err(Error::InvalidState)
        ));
    }

    #[test]
    fn static_image_retains_one_frame_and_placement_does_not_position_cursor() {
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Direct);
        let mut image = image(ImageKind::Static);
        let initial = image.stage_initial(&enc, png).unwrap();
        finish(&mut image, &initial);
        assert!(matches!(
            image.stage_frame(&enc, png),
            Err(Error::InvalidState)
        ));
        let place = image.stage_place_at_cursor(&enc, 4, 3, 2).unwrap();
        let packet = commands(place.transaction().bytes());
        assert_eq!(packet.len(), 1);
        assert_eq!(packet[0].0["C"], "1");
        assert_eq!(packet[0].0["p"], "7");
        assert_eq!(packet[0].0["c"], "4");
        assert_eq!(packet[0].0["r"], "3");
        assert_eq!(packet[0].0["z"], "2");
        assert!(
            !place
                .transaction()
                .bytes()
                .windows(2)
                .any(|w| w == b"\x1b[" || w == b"\x1b7" || w == b"\x1b8")
        );
        finish(&mut image, &place);
        assert!(image.is_placed());
        let withdraw = image.stage_withdraw(&enc).unwrap();
        let packet = commands(withdraw.transaction().bytes());
        assert_eq!(packet[0].0["d"], "i");
        assert_eq!(packet[0].0["i"], "123");
        assert_eq!(packet[0].0["p"], "7");
        finish(&mut image, &withdraw);
        assert!(!image.is_placed());
        assert_eq!(image.allocated_frames(), 1);
    }

    #[test]
    fn stale_completions_cannot_advance_state() {
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Direct);
        let mut image = image(ImageKind::Animated);
        let initial = image.stage_initial(&enc, png).unwrap();
        finish(&mut image, &initial);
        let frame = image.stage_frame(&enc, png).unwrap();
        assert_eq!(
            image.complete(initial.ticket(), true),
            Err(Error::StaleCompletion)
        );
        assert_eq!(image.current_slot(), Some(Slot::First));
        finish(&mut image, &frame);
        assert_eq!(
            image.complete(frame.ticket(), true),
            Err(Error::StaleCompletion)
        );
    }

    #[test]
    fn prepared_operations_carry_exact_reply_fields_and_ack_requirements() {
        let bytes = png_bytes(33);
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let enc = encoder(Transport::Direct);
        let mut image = image(ImageKind::Animated);
        fn check(prepared: &Prepared, header: &str, required: bool) {
            let response = format!("\x1b_G{header};OK\x1b\\");
            assert!(
                reply::Reply::parse(response.as_bytes())
                    .unwrap()
                    .matches(prepared.expected_reply())
            );
            assert_eq!(prepared.requires_positive_ack(), required);
        }

        let initial = image.stage_initial(&enc, png).unwrap();
        check(&initial, "i=123", true);
        finish(&mut image, &initial);
        let place = image.stage_place_at_cursor(&enc, 1, 1, 0).unwrap();
        check(&place, "i=123,p=7", true);
        finish(&mut image, &place);

        for expected_slot in [2, 1] {
            let frame = image.stage_frame(&enc, png).unwrap();
            check(&frame, &format!("i=123,r={expected_slot}"), true);
            assert!(
                !reply::Reply::parse(b"\x1b_Gi=123;OK\x1b\\")
                    .unwrap()
                    .matches(frame.expected_reply())
            );
            finish(&mut image, &frame);
            let select = image.stage_select(&enc).unwrap();
            check(&select, "i=123", false);
            finish(&mut image, &select);
        }
        let withdraw = image.stage_withdraw(&enc).unwrap();
        check(&withdraw, "i=123,p=7", false);
        finish(&mut image, &withdraw);
        let delete = image.stage_delete(&enc).unwrap();
        check(&delete, "i=123", false);
    }

    #[test]
    fn header_dimensions_ids_and_geometry_are_checked() {
        assert_eq!(ImageId::new(0), Err(Error::InvalidId));
        assert_eq!(PlacementId::new(0), Err(Error::InvalidId));
        assert_eq!(PixelSize::new(0, 1), Err(Error::InvalidGeometry));
        assert_eq!(
            PixelSize::new(u32::MAX, u32::MAX),
            Err(Error::PayloadTooLarge)
        );
        assert!(matches!(
            HeaderCheckedPng::new(b"not png"),
            Err(Error::InvalidPngHeader)
        ));
        let mut bytes = png_bytes(33);
        bytes[16..20].copy_from_slice(&2u32.to_be_bytes());
        let png = HeaderCheckedPng::new(&bytes).unwrap();
        let mut image = image(ImageKind::Static);
        assert!(matches!(
            image.stage_initial(&encoder(Transport::Direct), png),
            Err(Error::WrongDimensions)
        ));
        assert_eq!(image.allocated_frames(), 0);
    }
}
