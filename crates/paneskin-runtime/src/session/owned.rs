//! Owned direct terminal experiment. Ordinary wrapped sessions never use it.

use std::num::NonZeroU32;
use std::path::PathBuf;

use rustix::termios::Winsize;

use super::{CAPACITY, CHUNK, GraphicsAdmission, SessionDiagnostic, TerminalWriter, output};
use crate::{
    assets::worker::{
        AccessError, AssetData, AssetSource, AssetWorker, BudgetedFrame, FrameRequest,
        Request as AssetRequest, RequestTag,
    },
    framing::SynchronizedUpdate,
    graphics::{
        EncodedRequest, Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PixelSize,
        PlacementId, Ticket, Transport,
        input::ReplyStream,
        pending::{Completion, Ledger, Observation, Outcome, Request, RequestToken},
    },
    observation::{PredictionView, TerminalObservation},
};

pub use super::owned_trust::CellRegion;
use super::owned_trust::{Anchor, OwnedTrust};

pub struct OwnedTheme {
    pub cache: PathBuf,
    pub source: AssetSource,
    pub clip: String,
    pub variant: String,
    pub locate: fn(&PredictionView<'_>) -> Option<CellRegion>,
}

/// Phase observations from the owned direct experiment. ACK fields describe
/// protocol evidence and do not establish that pixels were presented.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OwnedSummary {
    pub metadata_loaded: bool,
    pub frame_ready: bool,
    pub query_acknowledged: bool,
    pub allocation_acknowledged: bool,
    pub placement_acknowledged: bool,
    pub removal_acknowledged: bool,
    pub removal_barrier_observed: bool,
}

pub(super) const RESET: &[u8] =
    b"\x1bc\x1b[4;20l\x1b[?5;6;45;69;1045;2026l\x1b[?7h\x1b(B\x0f\x1b[r\x1b[0m\x1b[2J\x1b[H";
const PROBE_PNG: &[u8] = include_bytes!("../../../../tests/fixtures/graphics/red.png");
const REPLY_TIME: super::Duration = super::Duration::from_millis(400);
const STARTUP_QUIET: super::Duration = super::Duration::from_millis(50);
const ASSET_RETRY: super::Duration = super::Duration::from_millis(5);
const ASSET_TAG: RequestTag = RequestTag {
    generation: 1,
    sequence: 1,
    layer: 0,
};

/// Caller explicitly supplies a new direct terminal. A metadata flag alone is
/// not permission to reset or write graphics to an existing user terminal.
pub(super) fn validate_environment() -> super::io::Result<()> {
    if [
        "TMUX",
        "TMUX_PANE",
        "STY",
        "SSH_CONNECTION",
        "SSH_TTY",
        "SSH_CLIENT",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Err(super::io::Error::new(
            super::io::ErrorKind::InvalidInput,
            "owned graphics requires an explicitly owned, direct local terminal",
        ));
    }
    Ok(())
}

pub(super) fn seed() -> super::io::Result<u32> {
    let mut bytes = [0; 4];
    std::io::Read::read_exact(&mut super::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(0x5000_0000 | (u32::from_ne_bytes(bytes) & 0x0fff_fff0))
}

/// The owned reset runs after entering raw mode and before the child starts.
/// An incomplete reset is a transport failure; do not send child output into it.
pub(super) fn reset(terminal: &super::File) -> super::io::Result<()> {
    let mut remaining = RESET;
    let deadline = super::Instant::now() + REPLY_TIME;
    while !remaining.is_empty() && super::Instant::now() < deadline {
        match super::raw_write(terminal.as_raw_fd(), remaining) {
            Ok(0) => return Err(super::io::ErrorKind::WriteZero.into()),
            Ok(n) => remaining = &remaining[n..],
            Err(err) if err.kind() == super::io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == super::io::ErrorKind::WouldBlock => {
                let mut descriptor = libc::pollfd {
                    fd: terminal.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                let wait = deadline
                    .saturating_duration_since(super::Instant::now())
                    .as_millis() as libc::c_int;
                // SAFETY: one initialized live descriptor and bounded timeout.
                if unsafe { libc::poll(&mut descriptor, 1, wait) } == -1 {
                    let error = super::io::Error::last_os_error();
                    if error.kind() != super::io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            }
            Err(err) => return Err(err),
        }
    }
    if remaining.is_empty() {
        Ok(())
    } else {
        Err(super::io::ErrorKind::TimedOut.into())
    }
}

use std::os::fd::AsRawFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Probe,
    Allocate,
    Place,
    Remove,
}

struct Active {
    step: Step,
    token: RequestToken,
    ticket: Option<Ticket>,
    sent: bool,
    completion: Option<Completion>,
}

enum Load {
    Submit(AssetRequest),
    Wait,
    Done,
}

pub(super) struct Owned {
    trust: OwnedTrust,
    initial_size: Winsize,
    width_px_per_cell: u16,
    height_px_per_cell: u16,
    locate: fn(&PredictionView<'_>) -> Option<CellRegion>,
    worker: Option<AssetWorker>,
    load: Load,
    asset_retry: Option<super::Instant>,
    last_app_output: Option<super::Instant>,
    settle_wake: Option<super::Instant>,
    clip: String,
    variant: String,
    frame: Option<BudgetedFrame>,
    supported: bool,
    disabled: bool,
    ever_placed: bool,
    image: Option<Image>,
    removal_attempted: bool,
    active: Option<Active>,
    ledger: Ledger,
    input: ReplyStream,
    began: super::Instant,
    nonce_floor: u32,
    nonce: u32,
    diagnostics: Vec<SessionDiagnostic>,
    summary: OwnedSummary,
}

impl Owned {
    pub(super) fn new(
        theme: OwnedTheme,
        size: Winsize,
        cell_dimensions: Option<(u16, u16)>,
        seed: u32,
        poller: super::Arc<super::Poller>,
    ) -> Self {
        let (width, height) = cell_dimensions.unwrap_or_default();
        let worker = (width != 0 && height != 0)
            .then(|| AssetWorker::spawn(theme.cache, theme.source, poller).ok())
            .flatten();
        let disabled = worker.is_none();
        Self {
            trust: OwnedTrust::new(size.ws_row, size.ws_col),
            initial_size: size,
            width_px_per_cell: width,
            height_px_per_cell: height,
            locate: theme.locate,
            worker,
            load: Load::Submit(AssetRequest::Open {
                tag: ASSET_TAG,
                source: 0,
            }),
            asset_retry: None,
            last_app_output: None,
            settle_wake: None,
            clip: theme.clip,
            variant: theme.variant,
            frame: None,
            supported: false,
            disabled,
            ever_placed: false,
            image: None,
            removal_attempted: false,
            active: None,
            ledger: Ledger::default(),
            input: ReplyStream::default(),
            began: super::Instant::now(),
            nonce_floor: seed,
            nonce: seed,
            summary: OwnedSummary::default(),
            diagnostics: disabled
                .then_some(SessionDiagnostic::GraphicsUnavailable)
                .into_iter()
                .collect(),
        }
    }

    fn record(&mut self, diagnostic: SessionDiagnostic) {
        if !self.diagnostics.contains(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    fn unavailable(&mut self) {
        self.disabled = true;
        self.record(SessionDiagnostic::GraphicsUnavailable);
    }

    fn load(&mut self) {
        let Some(worker) = &self.worker else { return };
        let now = super::Instant::now();
        if self.asset_retry.is_some_and(|deadline| now < deadline) {
            return;
        }
        self.asset_retry = None;
        match self.load {
            Load::Submit(request) => match worker.try_submit(request) {
                Ok(()) => self.load = Load::Wait,
                Err(AccessError::Busy) => self.asset_retry = Some(now + ASSET_RETRY),
                Err(_) => self.unavailable(),
            },
            Load::Wait => match worker.try_next() {
                Ok(Some(result)) => match result.result {
                    Ok(AssetData::Metadata(meta)) => {
                        self.summary.metadata_loaded = true;
                        let spec = meta
                            .manifest()
                            .clip(&self.clip)
                            .filter(|clip| clip.durations_us.len() == 1)
                            .and_then(|clip| {
                                clip.variants
                                    .iter()
                                    .find(|variant| variant.id == self.variant)
                            })
                            .and_then(|variant| variant.frame_blob_indices.first())
                            .and_then(|&index| meta.manifest().frame(index));
                        if let Some(spec) = spec {
                            self.load = Load::Submit(AssetRequest::Frame(FrameRequest {
                                tag: RequestTag {
                                    sequence: 2,
                                    ..ASSET_TAG
                                },
                                source: 0,
                                spec,
                            }));
                            self.load();
                        } else {
                            self.unavailable();
                        }
                    }
                    Ok(AssetData::Frame(frame)) => {
                        self.summary.frame_ready = true;
                        self.frame = Some(frame);
                        self.load = Load::Done;
                    }
                    Err(_) => self.unavailable(),
                },
                Ok(None) => {}
                Err(AccessError::Busy) => self.asset_retry = Some(now + ASSET_RETRY),
                Err(_) => self.unavailable(),
            },
            Load::Done => {}
        }
        if self.disabled {
            self.worker = None;
        }
    }

    fn authorized(&self, committed: &TerminalObservation) -> Option<((u16, u16), Anchor)> {
        let view = committed.view()?;
        let region = (self.locate)(&view)?;
        let dimensions = self.frame.as_ref()?.dimensions();
        let position = native_position(
            region,
            dimensions,
            (self.width_px_per_cell, self.height_px_per_cell),
        )?;
        Some((position, self.trust.authorize(&view, region)?))
    }

    pub(super) fn committed(&mut self, bytes: &[u8]) {
        self.last_app_output = Some(super::Instant::now());
        self.trust.advance(bytes);
    }

    pub(super) fn refresh_geometry(&mut self, terminal: &super::File, writer: &mut TerminalWriter) {
        if self.disabled || writer.graphics.is_started() || !writer.graphics.has_pending() {
            return;
        }
        let old = self.initial_size;
        if !super::tcgetwinsize(terminal).is_ok_and(|new| {
            (new.ws_row, new.ws_col, new.ws_xpixel, new.ws_ypixel)
                == (old.ws_row, old.ws_col, old.ws_xpixel, old.ws_ypixel)
        }) {
            self.revoke(writer, true);
        }
    }

    pub(super) fn app_output(&mut self, writer: &mut TerminalWriter) {
        self.last_app_output = Some(super::Instant::now());
        self.revoke_on_activity(writer);
    }

    fn revoke_on_activity(&mut self, writer: &mut TerminalWriter) {
        if self.image.is_some()
            || self
                .active
                .as_ref()
                .is_some_and(|a| matches!(a.step, Step::Allocate | Step::Place))
        {
            self.revoke(writer, true);
        }
    }

    pub(super) fn revoke(&mut self, writer: &mut TerminalWriter, diagnostic: bool) {
        if self.disabled {
            return;
        }
        self.disabled = true;
        self.trust.invalidate();
        if diagnostic {
            self.record(SessionDiagnostic::GraphicsRevoked);
        }
        if let Some(active) = &self.active
            && !active.sent
            && let output::Revocation::Cancelled { token, .. } = writer.graphics.revoke(1)
        {
            let active = self.active.take().unwrap();
            debug_assert_eq!(token, active.token);
            self.ledger.cancel(token);
            if let Some(ticket) = active.ticket
                && let Some(image) = &mut self.image
            {
                let _ = image.cancel_unsent(ticket);
            }
        }
    }

    pub(super) fn has_cleanup(&self) -> bool {
        self.active.is_some() || self.image.is_some()
    }

    /// Wait for deletion evidence before forwarding bytes that could redefine
    /// an image allocated by this session. Timed-out removal releases the application.
    pub(super) fn hold_application(&self) -> bool {
        self.disabled
            && (self.image.is_some()
                || self
                    .active
                    .as_ref()
                    .is_some_and(|a| matches!(a.step, Step::Allocate | Step::Place | Step::Remove)))
    }

    pub(super) fn admission(&self, committed: &TerminalObservation) -> GraphicsAdmission {
        if !committed.is_ground() || committed.synchronized_update() != SynchronizedUpdate::Disabled
        {
            return GraphicsAdmission::Closed;
        }
        let Some(active) = &self.active else {
            return GraphicsAdmission::Closed;
        };
        if active.step == Step::Remove {
            return GraphicsAdmission::RemovalOnly;
        }
        if !self.disabled && (active.step != Step::Place || self.authorized(committed).is_some()) {
            GraphicsAdmission::Open
        } else {
            GraphicsAdmission::Closed
        }
    }

    fn start(
        &mut self,
        writer: &mut TerminalWriter,
        step: Step,
        request: EncodedRequest,
        ticket: Option<Ticket>,
        nonce: ImageId,
    ) -> bool {
        let token = RequestToken {
            generation: 1,
            sequence: u64::from(nonce.get()),
        };
        let now = self.began.elapsed();
        let action = (step != Step::Probe).then(|| request.expected_reply());
        if self
            .ledger
            .begin(
                Request {
                    token,
                    action,
                    nonce,
                    requires_positive_ack: action.is_some() && request.requires_positive_ack(),
                    deadline: now + REPLY_TIME,
                },
                now,
            )
            .is_err()
        {
            return false;
        }
        if writer.graphics.submit(request, token).is_err() {
            self.ledger.cancel(token);
            return false;
        }
        self.active = Some(Active {
            step,
            token,
            ticket,
            sent: false,
            completion: None,
        });
        true
    }

    pub(super) fn written(&mut self, operation: output::Operation) {
        if let Some(active) = &mut self.active
            && active.token == operation.token
        {
            active.sent = true;
        }
    }

    fn finish(&mut self, active: Active, completion: Completion) {
        let positive = completion.outcome == Outcome::PositiveAction;
        match active.step {
            Step::Probe if completion.outcome == Outcome::QueryOnly => {
                self.supported = true;
                self.summary.query_acknowledged = true;
            }
            Step::Probe => self.unavailable(),
            Step::Allocate => {
                // Even a timed-out barrier can leave an acknowledged allocation.
                // Do not adopt IDs in our reserved correlation namespace.
                if let Some(id) = completion.assigned
                    && id.get() < self.nonce_floor
                    && let Some(frame) = &self.frame
                {
                    let (width, height) = frame.dimensions();
                    self.summary.allocation_acknowledged = true;
                    self.image = Some(Image::from_uploaded(
                        id,
                        PlacementId::new(self.nonce_floor).unwrap(),
                        PixelSize::new(width, height).expect("validated frame size"),
                        ImageKind::Static,
                    ));
                }
                if !positive || self.image.is_none() {
                    if self.image.is_none() {
                        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    }
                    self.unavailable();
                }
            }
            Step::Place => {
                let image = self.image.as_mut().unwrap();
                let _ = image.complete(active.ticket.unwrap(), positive);
                if positive {
                    self.ever_placed = true;
                    self.summary.placement_acknowledged = true;
                } else {
                    self.unavailable();
                }
            }
            Step::Remove => {
                self.summary.removal_acknowledged = positive;
                self.summary.removal_barrier_observed = matches!(
                    completion.outcome,
                    Outcome::PositiveAction | Outcome::BarrierOnly
                );
                if !matches!(
                    completion.outcome,
                    Outcome::PositiveAction | Outcome::BarrierOnly
                ) {
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                }
                self.image = None;
            }
        }
    }

    pub(super) fn tick(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        empty: bool,
    ) {
        self.settle_wake = None;
        if let Some(active) = &mut self.active {
            if active.completion.is_none() {
                active.completion = self.ledger.expire(self.began.elapsed());
            }
            if active.completion.is_some() && !active.sent && !writer.graphics.is_started() {
                if let output::Revocation::Cancelled { token, .. } = writer.graphics.revoke(1) {
                    debug_assert_eq!(active.token, token);
                    let active = self.active.take().unwrap();
                    if let Some(ticket) = active.ticket
                        && let Some(image) = &mut self.image
                    {
                        let _ = image.cancel_unsent(ticket);
                    }
                    if active.step == Step::Remove {
                        self.image = None;
                        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    }
                    self.unavailable();
                }
            } else if active.sent && active.completion.is_some() {
                let mut active = self.active.take().unwrap();
                let completion = active.completion.take().unwrap();
                self.finish(active, completion);
            }
        }
        if self.active.is_some() {
            return;
        }
        if !self.disabled {
            self.load();
        }
        if writer.graphics.has_pending() {
            return;
        }
        let encoder = Encoder::new(Transport::Direct, CAPACITY).expect("nonzero writer limit");
        let probe = HeaderCheckedPng::new(PROBE_PNG).expect("bundled probe");
        if self.disabled {
            if let Some(image) = &mut self.image
                && !self.removal_attempted
            {
                self.removal_attempted = true;
                self.nonce += 1;
                let nonce = ImageId::new(self.nonce).unwrap();
                let prepared = image.stage_delete(&encoder).and_then(|prepared| {
                    let (ticket, request) = prepared.into_request();
                    Ok((ticket, request.with_barrier(&encoder, nonce, probe)?))
                });
                if let Ok((ticket, request)) = prepared
                    && committed.is_ground()
                    && committed.synchronized_update() == SynchronizedUpdate::Disabled
                    && self.start(writer, Step::Remove, request, Some(ticket), nonce)
                {
                    return;
                }
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                self.image = None;
            }
            return;
        }
        if !empty || self.ever_placed {
            return;
        }
        let Some((position, anchor)) = self.authorized(committed) else {
            return;
        };
        if self.image.is_none()
            && let Some(quiet_at) = self.last_app_output.map(|at| at + STARTUP_QUIET)
            && super::Instant::now() < quiet_at
        {
            self.settle_wake = Some(quiet_at);
            return;
        }
        self.nonce += 1;
        let nonce = ImageId::new(self.nonce).unwrap();
        let result = if let Some(image) = &mut self.image {
            image
                .stage_native_place(&encoder, position, (anchor.row, anchor.column))
                .and_then(|prepared| {
                    let (ticket, request) = prepared.into_request();
                    Ok((
                        Step::Place,
                        request.with_barrier(&encoder, nonce, probe)?,
                        Some(ticket),
                    ))
                })
        } else if self.supported {
            HeaderCheckedPng::new(self.frame.as_ref().unwrap().bytes())
                .and_then(|png| encoder.allocate(NonZeroU32::new(self.nonce_floor).unwrap(), png))
                .and_then(|request| {
                    Ok((
                        Step::Allocate,
                        request.with_barrier(&encoder, nonce, probe)?,
                        None,
                    ))
                })
        } else {
            encoder
                .query(nonce, probe)
                .map(|request| (Step::Probe, request, None))
        };
        if let Ok((step, request, ticket)) = result
            && self.start(writer, step, request, ticket, nonce)
        {
            return;
        }
        self.unavailable();
    }

    pub(super) fn deadline(&self) -> Option<super::Instant> {
        [self.ledger.deadline(), self.input.deadline()]
            .into_iter()
            .flatten()
            .map(|deadline| self.began + deadline)
            .chain(self.asset_retry.filter(|_| !self.disabled))
            .chain(self.settle_wake)
            .min()
    }

    pub(super) fn release_input(
        &mut self,
        queue: &mut super::VecDeque<u8>,
        writer: &mut TerminalWriter,
    ) {
        let before = queue.len();
        let ledger = &mut self.ledger;
        self.input.expire(
            self.began.elapsed(),
            |_| ledger.invalidate_evidence(),
            |bytes| queue.extend(bytes),
        );
        if queue.len() != before {
            self.revoke_on_activity(writer);
        }
    }

    pub(super) fn forward_startup_input(&mut self, bytes: &[u8], queue: &mut super::VecDeque<u8>) {
        let used = self.input.advance(
            bytes,
            self.began.elapsed(),
            false,
            |_| false,
            |forwarded| queue.extend(forwarded),
        );
        debug_assert_eq!(used, bytes.len());
    }

    pub(super) fn can_read(&self, queue: &super::VecDeque<u8>) -> bool {
        queue.len() + self.input.buffered_bytes() < CAPACITY
    }

    pub(super) fn read_input(
        &mut self,
        fd: super::RawFd,
        queue: &mut super::VecDeque<u8>,
        writer: &mut TerminalWriter,
    ) -> super::io::Result<bool> {
        let mut bytes = [0; CHUNK];
        let count = CHUNK.min(CAPACITY - queue.len() - self.input.buffered_bytes());
        if count == 0 {
            return Ok(false);
        }
        match super::raw_read(fd, &mut bytes[..count]) {
            Ok(0) => {
                self.input.flush(|bytes| queue.extend(bytes));
                self.revoke(writer, false);
                Ok(true)
            }
            Ok(n) => {
                let now = self.began.elapsed();
                let inspect = self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.sent || writer.graphics.is_started());
                let before = queue.len();
                let (ledger, active) = (&mut self.ledger, &mut self.active);
                let used = self.input.advance(
                    &bytes[..n],
                    now,
                    inspect,
                    |result| match result {
                        Ok(reply) => match ledger.observe(reply, now) {
                            Observation::Consumed { completion, .. } => {
                                if let Some(completion) = completion
                                    && let Some(active) = active
                                {
                                    active.completion = Some(completion);
                                }
                                true
                            }
                            Observation::Forward => false,
                        },
                        Err(_) => {
                            ledger.invalidate_evidence();
                            false
                        }
                    },
                    |bytes| queue.extend(bytes),
                );
                debug_assert_eq!(used, n);
                if queue.len() != before {
                    self.revoke_on_activity(writer);
                }
                Ok(false)
            }
            Err(err)
                if matches!(
                    err.kind(),
                    super::io::ErrorKind::Interrupted | super::io::ErrorKind::WouldBlock
                ) =>
            {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    pub(super) fn finish_session(mut self) -> (Vec<SessionDiagnostic>, OwnedSummary) {
        if self.has_cleanup() {
            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        }
        if self.diagnostics.is_empty() && !self.ever_placed {
            self.unavailable();
        }
        (self.diagnostics, self.summary)
    }
}

fn native_position(
    region: CellRegion,
    (width, height): (u32, u32),
    (cell_width, cell_height): (u16, u16),
) -> Option<(u16, u16)> {
    if cell_width == 0 || cell_height == 0 {
        return None;
    }
    let columns = u16::try_from(width.div_ceil(u32::from(cell_width))).ok()?;
    let rows = u16::try_from(height.div_ceil(u32::from(cell_height))).ok()?;
    Some((
        region
            .row
            .checked_add(region.height.checked_sub(rows)? / 2)?,
        region
            .column
            .checked_add(region.width.checked_sub(columns)? / 2)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::{TerminalAttempt, graphics_allocation::cached_frame};
    use super::*;
    use crate::assets::store::ArtifactId;
    use std::{
        collections::VecDeque,
        io::{Read, Write},
        os::unix::net::UnixStream,
        sync::Arc,
    };

    #[test]
    fn owned_writer_places_after_correlated_replies_and_cleans_before_replacement_output() {
        verify_cleanup(false);
    }

    #[test]
    fn owned_writer_holds_replacement_while_allocation_is_in_flight() {
        verify_cleanup(true);
    }

    #[test]
    fn native_position_accounts_for_fractional_cells_and_checks_fit() {
        let region = CellRegion {
            row: 3,
            column: 8,
            width: 6,
            height: 5,
        };
        assert_eq!(native_position(region, (21, 21), (10, 10)), Some((4, 9)));
        assert_eq!(native_position(region, (60, 50), (10, 10)), Some((3, 8)));
        assert_eq!(native_position(region, (61, 50), (10, 10)), None);
        assert_eq!(native_position(region, (60, 51), (10, 10)), None);
        assert_eq!(native_position(region, (60, 50), (0, 10)), None);
    }

    fn verify_cleanup(revoke_during_allocation: bool) {
        let (fixture, worker, frame) = cached_frame();
        let (mut host, mut peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(super::super::Duration::from_secs(1)))
            .unwrap();
        let size = Winsize {
            ws_col: 80,
            ws_row: 24,
            ws_xpixel: 800,
            ws_ypixel: 480,
        };
        let seed = 0x5000_0010;
        let mut owned = Owned::new(
            OwnedTheme {
                cache: fixture.0.clone(),
                source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                clip: "unused".into(),
                variant: "unused".into(),
                locate: |_| {
                    Some(CellRegion {
                        row: 4,
                        column: 3,
                        width: 4,
                        height: 3,
                    })
                },
            },
            size,
            Some((10, 20)),
            seed,
            Arc::new(super::super::Poller::new().unwrap()),
        );
        // Reuse the existing worker's actual verified frame. Its test covers
        // asynchronous cache scheduling separately.
        owned.worker = Some(worker);
        owned.load = Load::Done;
        owned.frame = Some(frame);
        // The relay waits on the retry even when worker activity is absent.
        let retry = super::super::Instant::now() + super::super::Duration::from_secs(1);
        owned.asset_retry = Some(retry);
        assert_eq!(owned.deadline(), Some(retry));
        owned.load();
        assert_eq!(owned.deadline(), Some(retry));
        owned.asset_retry = Some(super::super::Instant::now());
        owned.load();
        assert_eq!(owned.deadline(), None);

        let mut committed = TerminalObservation::new(size.ws_row, size.ws_col);
        let initial = b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H";
        committed.advance(initial);
        owned.committed(initial);

        let mut writer = TerminalWriter::default();
        let mut application = VecDeque::new();
        let mut input = VecDeque::new();
        let send = |owned: &mut Owned,
                    writer: &mut TerminalWriter,
                    application: &mut VecDeque<u8>,
                    host: &mut UnixStream,
                    peer: &mut UnixStream| {
            let admission = owned.admission(&committed);
            let mut written = 0;
            loop {
                let result = writer.write_once(
                    application,
                    admission,
                    |bytes| {
                        let count = host.write(&bytes[..bytes.len().min(7)])?;
                        written += count;
                        Ok(count)
                    },
                    |_| panic!("graphics must precede application"),
                );
                match result {
                    TerminalAttempt::Graphics(output::Outcome::Pending) => {}
                    TerminalAttempt::Graphics(output::Outcome::Sent(operation)) => {
                        owned.written(operation);
                        break;
                    }
                    other => panic!("expected graphics: {:?}", other.result()),
                }
            }
            let mut bytes = vec![0; written];
            peer.read_exact(&mut bytes).unwrap();
            bytes
        };

        // Quiet polling starts once the authorized application band has drained.
        let recent = super::super::Instant::now();
        owned.last_app_output = Some(recent);
        owned.tick(&mut writer, &committed, false);
        assert_eq!(owned.deadline(), None);
        owned.tick(&mut writer, &committed, true);
        assert!(owned.active.is_none());
        assert_eq!(owned.deadline(), Some(recent + STARTUP_QUIET));
        owned.last_app_output = Some(recent - STARTUP_QUIET);

        let phases: [(Step, &[u8]); 3] = [
            (Step::Probe, b"\x1b_Ga=q,"),
            (Step::Allocate, b"\x1b_Ga=t,"),
            (Step::Place, b"\x1b[6;5H\x1b_Ga=p,i=17,"),
        ];
        let mut last_nonce = seed;
        for (index, (step, prefix)) in phases.into_iter().enumerate() {
            owned.tick(&mut writer, &committed, true);
            assert_eq!(owned.active.as_ref().unwrap().step, step);
            let bytes = send(
                &mut owned,
                &mut writer,
                &mut application,
                &mut host,
                &mut peer,
            );
            assert!(bytes.starts_with(prefix));
            if step == Step::Place {
                assert!(bytes.windows(6).any(|w| w == b"\x1b[3;5H"));
                assert!(!bytes.windows(3).any(|w| w == b",c=" || w == b",r="));
                assert!(!owned.summary.placement_acknowledged);
            }
            if step == Step::Allocate && revoke_during_allocation {
                application.extend(b"changed");
                owned.app_output(&mut writer);
                assert!(owned.hold_application());
            }
            let action = match step {
                Step::Allocate => format!("\x1b_Gi=17,I={seed};OK\x1b\\"),
                Step::Place => format!("\x1b_Gi=17,p={seed};OK\x1b\\"),
                _ => String::new(),
            };
            let nonce = seed + index as u32 + 1;
            last_nonce = nonce;
            let reply = format!("{action}\x1b_Gi={nonce};OK\x1b\\");
            let cut = reply.len() / 2;
            for fragment in [&reply.as_bytes()[..cut], &reply.as_bytes()[cut..]] {
                peer.write_all(fragment).unwrap();
                assert!(
                    !owned
                        .read_input(host.as_raw_fd(), &mut input, &mut writer)
                        .unwrap()
                );
            }
            assert!(input.is_empty());
            if step == Step::Allocate && revoke_during_allocation {
                assert!(owned.hold_application());
                break;
            }
        }

        owned.tick(&mut writer, &committed, !revoke_during_allocation);
        assert!(owned.summary.allocation_acknowledged);
        assert_eq!(
            owned.summary.placement_acknowledged,
            !revoke_during_allocation
        );
        if !revoke_during_allocation {
            application.extend(b"changed");
            owned.app_output(&mut writer);
        }
        owned.tick(&mut writer, &committed, false);
        assert!(owned.hold_application());
        let bytes = send(
            &mut owned,
            &mut writer,
            &mut application,
            &mut host,
            &mut peer,
        );
        assert!(bytes.starts_with(b"\x1b_Ga=d,d=I,i=17,q=0\x1b\\"));
        assert_eq!(application, b"changed");
        assert!(owned.hold_application());
        peer.write_all(format!("\x1b_Gi={};OK\x1b\\user", last_nonce + 1).as_bytes())
            .unwrap();
        assert!(
            !owned
                .read_input(host.as_raw_fd(), &mut input, &mut writer)
                .unwrap()
        );
        owned.tick(&mut writer, &committed, false);
        assert_eq!(input, b"user");
        assert!(!owned.hold_application());
        assert!(owned.summary.removal_barrier_observed);
        assert!(!owned.summary.removal_acknowledged);
        assert!(!owned.has_cleanup());
    }
}
