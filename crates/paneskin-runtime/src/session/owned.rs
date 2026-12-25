//! Owned direct terminal experiment. Ordinary wrapped sessions never use it.

use std::cell::Cell;
use std::num::NonZeroU32;
use std::path::PathBuf;

use rustix::termios::Winsize;

use super::{CAPACITY, CHUNK, GraphicsAdmission, SessionDiagnostic, TerminalWriter, output};
use crate::{
    assets::FrameSpec,
    assets::manifest::Raster,
    assets::worker::{
        AccessError, AssetData, AssetSource, AssetWorker, BudgetedFrame, FrameRequest,
        FrameVerification, Metadata, Request as AssetRequest, RequestTag, ThemeSource, WorkerError,
    },
    framing::SynchronizedUpdate,
    graphics::{
        EncodedRequest, Encoder, FilePng, HeaderCheckedPng, Image, ImageId, ImageKind, PixelSize,
        PlacementId, Ticket, Transaction, Transport,
        input::{Inspection, ReplyStream},
        pending::{Completion, Ledger, Observation, Outcome, Request, RequestToken},
    },
    observation::{DisableReason, PredictionStatus, PredictionView, TerminalObservation},
    playback::{self, Clip, Component, FrameRate, PauseReason, Phase, Playback, RateDecision},
};

use super::owned_copy::{Draw, OwnedCopy};
use super::owned_trust::{Anchor, ArtworkRegions, OwnedTrust};
pub use crate::presentation::CellRegion;
#[cfg(test)]
use crate::presentation::PlacementScale;
use crate::presentation::{Placement, placement, select_raster};

mod batch;
mod copy;
mod overlay;
mod startup;
mod tmux;
mod tmux_output;
pub use tmux::{
    TmuxBlankProbe, TmuxBlankRequest, TmuxBlankResult, TmuxCapturedCell, TmuxLayout,
    TmuxObservationRequest,
};

use copy::{contained_layout, copy_layout};
use overlay::{Overlay, OverlayId, regions_overlap};
pub use overlay::{OverlayFailure, OwnedOverlay};

/// Locate all targets from one view. Errors are fixed, redacted labels.
pub type OwnedTargetLocator =
    Box<dyn Fn(&PredictionView<'_>) -> Result<OwnedTargets, &'static str>>;

pub struct OwnedTheme {
    pub cache: PathBuf,
    /// Animated selections with two profiles list the base pack followed by
    /// an optional idle action pack. Static media reads only the base pack.
    pub source: AssetSource,
    pub media: OwnedMedia,
    pub copy: Option<OwnedCopy>,
    pub badge: Option<OwnedOverlay>,
    pub title: Option<OwnedOverlay>,
    /// Optional eligible raster IDs. Native sizing respects this preference
    /// order. Contain sizing chooses resolution according to its pixel demand.
    pub variants: Vec<String>,
    pub hero_sizing: OwnedHeroSizing,
    pub locate: OwnedTargetLocator,
}

pub enum OwnedThemeChoice {
    Fixed(Box<OwnedTheme>),
    /// Candidate order is chosen once by the launcher. The worker uses the
    /// first candidate whose required cache is valid and keeps its leases.
    Random(Vec<OwnedThemeCandidate>),
}

pub struct OwnedThemeCandidate {
    pub name: &'static str,
    pub theme: OwnedTheme,
    pub validate: fn(&crate::assets::manifest::Manifest) -> bool,
}

impl From<OwnedTheme> for OwnedThemeChoice {
    fn from(theme: OwnedTheme) -> Self {
        Self::Fixed(Box::new(theme))
    }
}

impl OwnedThemeChoice {
    pub(super) fn any(&self, predicate: impl Fn(&OwnedTheme) -> bool) -> bool {
        match self {
            Self::Fixed(theme) => predicate(theme),
            Self::Random(candidates) => candidates
                .iter()
                .any(|candidate| predicate(&candidate.theme)),
        }
    }
}

#[derive(Clone)]
pub enum OwnedHeroSizing {
    /// Preserve native or integer-scaled pixels for pixel-sensitive material.
    Native { allow_integer_upscale: bool },
    /// Use a declared prepared raster as reference aspect and minimum size.
    Contain { reference_variant: String },
}

#[derive(Clone, Copy)]
pub struct OwnedTargets {
    pub decoration: Option<CellRegion>,
    pub badge: Option<CellRegion>,
    pub title: Option<CellRegion>,
}

pub enum OwnedMedia {
    Static {
        clip: String,
    },
    Animated {
        intro: String,
        idle: String,
        intro_rate: FrameRate,
        idle_rate: FrameRate,
        terminal_ceiling: Option<FrameRate>,
        host_ceiling: Option<FrameRate>,
    },
    /// Explicit owned-window measurement at requested rates capped by the source.
    AnimationTrial {
        intro: String,
        idle: String,
        intro_rate: FrameRate,
        idle_rate: FrameRate,
    },
}

/// Phase observations from the owned direct experiment. ACK fields describe
/// protocol evidence and do not establish that pixels were presented.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OwnedSummary {
    pub selected_theme: Option<&'static str>,
    pub initial_rows: u16,
    pub initial_columns: u16,
    pub cell_width_px: u16,
    pub cell_height_px: u16,
    pub candidate_observed: bool,
    pub fit_observed: bool,
    pub trust_observed: bool,
    pub probe_submitted: bool,
    pub revoke_reason: Option<&'static str>,
    pub metadata_loaded: bool,
    pub frame_ready: bool,
    pub animation_trial: bool,
    pub query_acknowledged: bool,
    pub allocation_acknowledged: bool,
    pub placement_acknowledged: bool,
    pub copy_updates_acknowledged: u64,
    pub badge_placements_acknowledged: u64,
    pub title_placements_acknowledged: u64,
    pub badge_failure: Option<OverlayFailure>,
    pub title_failure: Option<OverlayFailure>,
    pub title_width_rejected: Option<(u16, u16)>,
    pub frame_updates_acknowledged: u64,
    pub frame_uploads_acknowledged: u64,
    /// Source pixels and occupied cells at the last confirmed hero placement.
    pub last_hero_pixels: Option<(u32, u32)>,
    pub last_hero_cells: Option<(u16, u16)>,
    /// Protocol acknowledgements and logical timeline observations, in session time.
    pub first_frame_selection_ms: Option<u64>,
    pub last_frame_selection_ms: Option<u64>,
    pub first_idle_sample_ms: Option<u64>,
    pub preserved_output_batches: u64,
    pub placements_acknowledged: u64,
    pub removal_acknowledged: bool,
    pub removal_barrier_observed: bool,
    pub elapsed_ms: u64,
    pub tmux_placements_submitted: u64,
    pub tmux_copy_updates_submitted: u64,
    pub tmux_badge_placements_submitted: u64,
    pub tmux_title_placements_submitted: u64,
    pub tmux_frames_submitted: u64,
    pub tmux_replays_submitted: u64,
    pub tmux_removals_submitted: u64,
    pub tmux_route_lost: bool,
    pub primary_screen_observed: bool,
    pub first_alternate_screen_ms: Option<u64>,
    pub first_tmux_placement_ms: Option<u64>,
    pub first_tmux_removal_ms: Option<u64>,
    pub first_tmux_recovery_ms: Option<u64>,
    history: TransitionHistory,
}

type Transition = (u64, &'static str, Option<&'static str>);
const HISTORY_CAPACITY: usize = 24;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct TransitionHistory {
    records: [Option<Transition>; HISTORY_CAPACITY],
    next: usize,
    dropped: u64,
    // One entry per capture rejection reason. Future overflow still enters the ring.
    rejections: [Option<RejectionStats>; 8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RejectionStats {
    pub reason: &'static str,
    pub count: u64,
    pub first_ms: u64,
    pub last_ms: u64,
}

impl TransitionHistory {
    fn push(&mut self, transition: Transition) {
        if let (ms, "tmux_initial_blank_rejected", Some(reason)) = transition {
            if let Some(stats) = self
                .rejections
                .iter_mut()
                .flatten()
                .find(|s| s.reason == reason)
            {
                stats.count = stats.count.saturating_add(1);
                stats.last_ms = ms;
                return;
            }
            if let Some(slot) = self.rejections.iter_mut().find(|s| s.is_none()) {
                *slot = Some(RejectionStats {
                    reason,
                    count: 1,
                    first_ms: ms,
                    last_ms: ms,
                });
            }
        }
        if self.records[self.next].replace(transition).is_some() {
            self.dropped = self.dropped.saturating_add(1);
        }
        self.next = (self.next + 1) % HISTORY_CAPACITY;
    }
}

impl OwnedSummary {
    /// Recent redacted transitions in order, with milliseconds since session start.
    pub fn transitions(&self) -> impl Iterator<Item = Transition> + '_ {
        self.history.records[self.history.next..]
            .iter()
            .chain(&self.history.records[..self.history.next])
            .copied()
            .flatten()
    }

    pub fn capture_rejections(&self) -> impl Iterator<Item = &RejectionStats> {
        self.history.rejections.iter().flatten()
    }

    pub fn transitions_dropped(&self) -> u64 {
        self.history.dropped
    }
}

pub(super) const RESET: &[u8] =
    b"\x1bc\x1b[4;20l\x1b[?5;6;45;69;1045;2026l\x1b[?7h\x1b(B\x0f\x1b[r\x1b[0m\x1b[2J\x1b[H";
const PROBE_PNG: &[u8] = include_bytes!("../../../../tests/fixtures/graphics/red.png");

// Every direct upload and edit shares the writer's limit with its fence.
// Measure the actual command once with the longest possible decimal ID.
static DIRECT_BARRIER_BYTES: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
    let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES)
        .expect("nonzero writer limit");
    let nonce = ImageId::new(u32::MAX).expect("nonzero query ID");
    encoder
        .query(
            nonce,
            HeaderCheckedPng::new(PROBE_PNG).expect("bundled probe"),
        )
        .expect("bundled query fits the writer limit")
        .transaction()
        .bytes()
        .len()
});
// The writer revokes by generation. Direct requests, quiet pane operations
// and the final reply-free cleanup must never cancel one another. These IDs
// are independent of both asset tags and tmux client incarnations.
const DIRECT_GENERATION: u64 = 1;
const TMUX_GENERATION: u64 = 2;
// A disabled direct surface can make one reply-free cleanup attempt.
const QUIET_CLEANUP: RequestToken = RequestToken {
    generation: 3,
    sequence: 1,
};
const REPLY_TIME: super::Duration = super::Duration::from_millis(400);
const OVERLAY_RETRY_DELAY: super::Duration = super::Duration::from_millis(200);
const ASSET_RETRY: super::Duration = super::Duration::from_millis(5);
const ASSET_TAG: RequestTag = RequestTag {
    generation: 1,
    sequence: 1,
    layer: 0,
};

/// After exit, stop at each possible ST so the parser can confirm the
/// last fence before we read any subsequent keystrokes. The terminal is
/// nonblocking. Limit each attempt to one maximum-size reply.
fn read_reply_chunk(fd: super::RawFd, bytes: &mut [u8]) -> super::io::Result<usize> {
    use std::io::ErrorKind;
    let mut n = 0;
    while n < bytes.len().min(crate::graphics::reply::MAX_ENVELOPE_BYTES) {
        match super::raw_read(fd, &mut bytes[n..=n]) {
            Ok(0) => break,
            Ok(_) => {
                n += 1;
                if bytes[n - 1] == b'\\' {
                    break;
                }
            }
            Err(e)
                if n > 0 && matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) =>
            {
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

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
    // Preserve the direct preview's initial range with 24 random bits
    // between fixed hex digits. Accept assigned IDs below this floor
    // only, leaving room above it for monotonically increasing queries.
    const PREFIX: u32 = 0x5000_0000;
    const RANDOM_BITS: u32 = 0x0fff_fff0;
    let random = getrandom::u32().map_err(super::io::Error::other)?;
    Ok(PREFIX | (random & RANDOM_BITS))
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
                super::owned_geometry::wait_terminal(
                    terminal,
                    rustix::event::PollFlags::OUT,
                    deadline.saturating_duration_since(super::Instant::now()),
                )?;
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
    Frame,
    Select,
    Copy,
    ClearCopy,
    OverlayAllocate(OverlayId),
    OverlayPlace(OverlayId),
    OverlayRemove(OverlayId),
    Remove,
}

#[derive(Clone, Copy)]
pub(super) enum RevokeReason {
    ResizeSignal,
    GeometryChanged,
    CellWidthsChanged,
    GridChanged,
    Suspend,
    Resume,
    ApplicationOutput,
    InputClosed,
    ChildExit,
}

impl RevokeReason {
    fn label(self) -> &'static str {
        match self {
            Self::ResizeSignal => "resize_signal",
            Self::GeometryChanged => "geometry_changed",
            Self::CellWidthsChanged => "cell_widths_changed",
            Self::GridChanged => "tmux_grid_changed",
            Self::Suspend => "suspend",
            Self::Resume => "resume",
            Self::ApplicationOutput => "application_output",
            Self::InputClosed => "input_closed",
            Self::ChildExit => "child_exit",
        }
    }
}

#[derive(Clone, Copy)]
struct Authority {
    region: CellRegion,
    placement: Option<Placement>,
    anchor: Option<Anchor>,
    copy_area: Option<CellRegion>,
    overlay_areas: [Option<CellRegion>; 2],
}

#[derive(Clone, Copy)]
struct RecognizedTargets {
    prediction: PredictionStatus,
    result: Result<OwnedTargets, &'static str>,
}

#[derive(Clone, Copy)]
struct CachedAuthority {
    prediction: PredictionStatus,
    dimensions: Option<(u32, u32)>,
    previous_band: Option<CellRegion>,
    result: Result<Authority, &'static str>,
}

struct Active {
    step: Step,
    token: RequestToken,
    ticket: Option<Ticket>,
    sent: bool,
    timeout_drain: TimeoutDrain,
    completion: Option<Completion>,
}

enum TimeoutDrain {
    Eligible,
    AfterWrite(crate::graphics::reply::Expected, ImageId),
    Invalidated,
}

enum Load {
    Submit(AssetRequest),
    Wait(AssetRequest),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameRef {
    source: u8,
    index: u32,
}

struct SourceFrame {
    source: u8,
    spec: FrameSpec,
}

impl FrameRef {
    fn bind(self, metadata: &Metadata) -> Option<SourceFrame> {
        (self.source == metadata.source()).then_some(())?;
        Some(SourceFrame {
            source: self.source,
            spec: metadata.manifest().frame(self.index)?,
        })
    }
}

// Playback numbers idle samples consecutively across the base loop and
// actions. Retain one range per clip and resolve only the selected sample.
struct FrameSpan {
    end: usize,
    source: u8,
    key: crate::assets::manifest::RasterKey,
}

#[derive(Default)]
struct FrameMap {
    spans: Vec<FrameSpan>,
}

impl FrameMap {
    fn append(&mut self, source: u8, raster: &Raster<'_>) {
        self.spans.push(FrameSpan {
            end: self.len() + raster.variant.frame_blob_indices.len(),
            source,
            key: raster.key,
        });
    }

    fn len(&self) -> usize {
        self.spans.last().map_or(0, |span| span.end)
    }

    fn truncate(&mut self, frames: usize) {
        self.spans
            .truncate(self.spans.partition_point(|s| s.end <= frames));
        debug_assert_eq!(self.len(), frames);
    }
}

struct Animation {
    metadata: Metadata,
    actions_metadata: Option<Metadata>,
    base_idle_frames: usize,
    base_idle_actions: usize,
    playback: Playback,
    intro_rate: FrameRate,
    idle_rate: FrameRate,
    intro: FrameMap,
    idle: FrameMap,
    requested: Option<FrameRef>,
    current: Option<FrameRef>,
    ready: Option<FrameRef>,
    next_update: Option<super::Instant>,
    requested_at: Option<super::Instant>,
    not_before: Option<super::Instant>,
    upload_delay: super::Duration,
    selected_at: Option<super::Instant>,
}

impl Animation {
    fn sample(
        &mut self,
        elapsed: super::Duration,
    ) -> Option<(FrameRef, Phase, Option<super::Duration>)> {
        let selection = self.playback.sample(elapsed).ok()?;
        let frame = selection.frames.first()?;
        Some((
            self.reference(frame.phase, frame.sample)?,
            frame.phase,
            selection.next_change,
        ))
    }

    fn reference(&self, phase: Phase, sample: usize) -> Option<FrameRef> {
        let clip = match phase {
            Phase::Intro => &self.intro,
            Phase::Idle => &self.idle,
        };
        let i = clip.spans.partition_point(|span| span.end <= sample);
        let span = clip.spans.get(i)?;
        let start = if i == 0 { 0 } else { clip.spans[i - 1].end };
        let manifest = self.metadata_for(span.source)?.manifest();
        Some(FrameRef {
            source: span.source,
            index: manifest.blob_index(span.key, sample - start)?,
        })
    }

    fn metadata_for(&self, source: u8) -> Option<&Metadata> {
        if source == self.metadata.source() {
            Some(&self.metadata)
        } else {
            self.actions_metadata
                .as_ref()
                .filter(|asset| asset.source() == source)
        }
    }

    fn frame(&self, frame: FrameRef) -> Option<SourceFrame> {
        frame.bind(self.metadata_for(frame.source)?)
    }

    fn interval(&self, phase: Phase) -> super::Duration {
        match phase {
            Phase::Intro => self.intro_rate,
            Phase::Idle => self.idle_rate,
        }
        .minimum_interval()
    }
}

fn raster_fits(
    asset: &Metadata,
    indices: &[u32],
    transport: Transport,
    reserve: usize,
    file_path: Option<&std::path::Path>,
) -> bool {
    // Inline cost increases with length, including chunk headers. Both
    // routes have the same minimum. The file path is fixed per pack and
    // every validated offset fits u32, so only length can vary admission.
    // The manifest already validated every digest. Decode it into a
    // FrameSpec only when binding a selected frame, not for each fit check.
    let blobs = &asset.manifest().raw().blobs;
    indices.iter().all(|&index| {
        let Some(frame) = blobs.get(index as usize) else {
            return false;
        };
        Encoder::inline_frame_fits(
            frame.length,
            transport,
            output::MAX_TRANSACTION_BYTES,
            reserve,
        ) || file_path.is_some_and(|file| {
            crate::graphics::FilePng::new(file, frame.offset, frame.length).is_ok()
        })
    })
}

fn direct_file_frame(frame: &BudgetedFrame) -> Option<FilePng<'_>> {
    let (path, offset, length) = frame.file_slice()?;
    FilePng::new(path, offset, u64::from(length)).ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuietCleanup {
    Idle,
    Queued,
    // Passive matching only. Never arm a timer or keep the child alive.
    WrittenUntil(super::Duration),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameTurn {
    Normal,
    AfterBatch,
    YieldToApplication,
}

pub(super) struct Owned {
    tmux: Option<tmux::Surface>,
    direct_files: bool,
    trust: OwnedTrust,
    recognized: Cell<Option<RecognizedTargets>>,
    cached_authority: Cell<Option<CachedAuthority>>,
    initial_size: Winsize,
    hero_sizing: OwnedHeroSizing,
    contain_minimum: Option<(u32, u32)>,
    width_px_per_cell: u16,
    height_px_per_cell: u16,
    locate: OwnedTargetLocator,
    worker: Option<AssetWorker>,
    candidates: Vec<OwnedThemeCandidate>,
    load: Load,
    asset_retry: Option<super::Instant>,
    media: OwnedMedia,
    variants: Vec<String>,
    metadata: Option<Metadata>,
    actions_source: Option<u8>,
    actions_metadata: Option<Metadata>,
    selected_tier: Option<usize>,
    resolution_limited_by_transport: bool,
    last_tier_region: Option<CellRegion>,
    frame: Option<BudgetedFrame>,
    copy: Option<OwnedCopy>,
    copy_wake: Option<super::Instant>,
    sampled_copy: Option<(CellRegion, Option<super::Instant>)>,
    copy_staged: Option<Draw>,
    copy_drawn: Option<Draw>,
    copy_failed: bool,
    overlays: [Option<Overlay>; 2],
    waiting_for_overlays: usize,
    overlay_wake: Option<super::Instant>,
    art_dimensions: Option<(u32, u32)>,
    animation: Option<Animation>,
    sample_wake: Option<super::Instant>,
    startup: startup::Startup,
    asset_sequence: u64,
    supported: bool,
    disabled: bool,
    hero_failed: bool,
    withdrawn: bool,
    batch: batch::AdmittedBatch,
    frame_turn: FrameTurn,
    placed_region: Option<CellRegion>,
    ever_placed: bool,
    image: Option<Image>,
    removal_attempted: bool,
    quiet_cleanup: QuietCleanup,
    active: Option<Active>,
    ledger: Ledger,
    input: ReplyStream,
    began: super::Instant,
    nonce_floor: u32,
    nonce: u32,
    diagnostics: Vec<SessionDiagnostic>,
    summary: OwnedSummary,
    last_authority_state: Option<(&'static str, Option<&'static str>)>,
}

impl Owned {
    #[cfg(test)]
    pub(super) fn new(
        theme: OwnedTheme,
        size: Winsize,
        cell_dimensions: Option<(u16, u16)>,
        seed: u32,
        poller: super::Arc<super::Poller>,
    ) -> Self {
        Self::with_worker(theme, size, cell_dimensions, seed, poller, false)
    }

    pub(super) fn with_worker(
        theme: impl Into<OwnedThemeChoice>,
        size: Winsize,
        cell_dimensions: Option<(u16, u16)>,
        seed: u32,
        poller: super::Arc<super::Poller>,
        local_files: bool,
    ) -> Self {
        let (width, height) = cell_dimensions.unwrap_or_default();
        let (fixed, candidates) = match theme.into() {
            OwnedThemeChoice::Fixed(theme) => (Some(theme), Vec::new()),
            OwnedThemeChoice::Random(candidates) => (None, candidates),
        };
        let worker = (width != 0 && height != 0)
            .then(|| {
                if let Some(theme) = &fixed {
                    AssetWorker::spawn_for_terminal(
                        theme.cache.clone(),
                        theme.source.clone(),
                        poller,
                        local_files,
                    )
                } else {
                    AssetWorker::spawn_candidates(
                        candidates
                            .iter()
                            .map(|candidate| ThemeSource {
                                name: candidate.name,
                                cache: candidate.theme.cache.clone(),
                                source: candidate.theme.source.clone(),
                                validate: candidate.validate,
                            })
                            .collect(),
                        poller,
                        local_files,
                    )
                }
                .ok()
            })
            .flatten();
        let disabled = worker.is_none();
        let mut owned = Self {
            tmux: None,
            direct_files: local_files,
            trust: OwnedTrust::new(size.ws_row, size.ws_col),
            recognized: Cell::new(None),
            cached_authority: Cell::new(None),
            initial_size: size,
            hero_sizing: OwnedHeroSizing::Native {
                allow_integer_upscale: false,
            },
            contain_minimum: None,
            width_px_per_cell: width,
            height_px_per_cell: height,
            locate: Box::new(|_| Err("theme_selection_pending")),
            worker,
            candidates,
            load: Load::Submit(AssetRequest::Open {
                tag: ASSET_TAG,
                source: 0,
            }),
            asset_retry: None,
            media: OwnedMedia::Static {
                clip: String::new(),
            },
            copy: None,
            copy_wake: None,
            sampled_copy: None,
            copy_staged: None,
            copy_drawn: None,
            copy_failed: false,
            waiting_for_overlays: 0,
            overlay_wake: None,
            overlays: [None, None],
            variants: Vec::new(),
            metadata: None,
            actions_source: None,
            actions_metadata: None,
            selected_tier: None,
            resolution_limited_by_transport: false,
            last_tier_region: None,
            frame: None,
            art_dimensions: None,
            animation: None,
            sample_wake: None,
            startup: startup::Startup::default(),
            asset_sequence: ASSET_TAG.sequence,
            supported: false,
            disabled,
            hero_failed: false,
            withdrawn: false,
            batch: batch::AdmittedBatch::default(),
            frame_turn: FrameTurn::Normal,
            placed_region: None,
            ever_placed: false,
            image: None,
            removal_attempted: false,
            quiet_cleanup: QuietCleanup::Idle,
            active: None,
            ledger: Ledger::default(),
            input: ReplyStream::default(),
            began: super::Instant::now(),
            nonce_floor: seed,
            nonce: seed,
            summary: OwnedSummary {
                initial_rows: size.ws_row,
                initial_columns: size.ws_col,
                cell_width_px: width,
                cell_height_px: height,
                ..OwnedSummary::default()
            },
            last_authority_state: None,
            diagnostics: disabled
                .then_some(SessionDiagnostic::GraphicsUnavailable)
                .into_iter()
                .collect(),
        };
        if let Some(theme) = fixed {
            owned.configure_theme(*theme);
        }
        if disabled {
            owned.candidates.clear();
            let reason = if width == 0 || height == 0 {
                "cell_pixels_unavailable"
            } else {
                "asset_worker_unavailable"
            };
            owned.transition("disabled", Some(reason));
        }
        owned
    }

    fn configure_theme(&mut self, theme: OwnedTheme) {
        self.actions_source = match (&theme.source, &theme.media) {
            (
                AssetSource::Selection { profiles, .. }
                | AssetSource::BoundSelection { profiles, .. },
                OwnedMedia::Animated { .. } | OwnedMedia::AnimationTrial { .. },
            ) if profiles.len() == 2 => Some(1),
            _ => None,
        };
        self.hero_sizing = theme.hero_sizing;
        self.locate = theme.locate;
        self.recognized.set(None);
        self.cached_authority.set(None);
        self.last_authority_state = None;
        self.media = theme.media;
        self.copy = theme.copy;
        self.variants = theme.variants;
        self.overlays = [theme.badge, theme.title].map(|entry| {
            entry.map(|config| Overlay {
                config,
                frame: None,
                requested: None,
                failed: false,
                image: None,
                area: None,
                retry_after: None,
                withdraw: false,
            })
        });
    }

    fn elapsed_ms(&self) -> u64 {
        self.began
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn transition(&mut self, state: &'static str, detail: Option<&'static str>) {
        let elapsed_ms = self.elapsed_ms();
        let milestone = match state {
            "tmux_placement_submitted" => Some(&mut self.summary.first_tmux_placement_ms),
            "tmux_removal_submitted" => Some(&mut self.summary.first_tmux_removal_ms),
            "tmux_region_recovered" => Some(&mut self.summary.first_tmux_recovery_ms),
            _ => None,
        };
        if let Some(first) = milestone {
            first.get_or_insert(elapsed_ms);
        }
        self.summary.history.push((elapsed_ms, state, detail));
    }

    fn authority_transition(&mut self, state: &'static str, detail: Option<&'static str>) {
        if self.last_authority_state != Some((state, detail)) {
            self.last_authority_state = Some((state, detail));
            self.transition(state, detail);
        }
    }

    fn record(&mut self, diagnostic: SessionDiagnostic) {
        if !self.diagnostics.contains(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    fn unavailable(&mut self) {
        self.transition("unavailable", None);
        self.pause_animation(PauseReason::Performance);
        self.disabled = true;
        self.record(SessionDiagnostic::GraphicsUnavailable);
    }

    fn required_asset_failed(&mut self, tag: RequestTag) {
        // Failure to open metadata invalidates the entire cache. A failure
        // reading an individual hero frame leaves independently verified layers.
        if tag == ASSET_TAG {
            self.unavailable();
        } else {
            self.hero_frame_failed();
        }
    }

    fn hero_frame_failed(&mut self) {
        self.hero_failed = true;
        if let Some(surface) = &mut self.tmux {
            surface.fail_hero();
        } else {
            self.withdrawn = self.image.is_some();
        }
        self.load = Load::Done;
        self.frame = None;
        self.sample_wake = None;
        self.sampled_copy = None;
        self.animation = None;
        self.transition("hero_frame_unavailable", None);
        self.record(SessionDiagnostic::HeroFrameUnavailable);
    }

    fn actions_unavailable(&mut self) {
        self.actions_metadata = None;
        // A relayout read may have consumed the only request for this band.
        // Reconsider the same geometry now that sampling uses the base pack.
        self.last_tier_region = None;
        if let Some(animation) = &mut self.animation {
            animation.actions_metadata = None;
            animation.idle.truncate(animation.base_idle_frames);
            animation
                .playback
                .truncate_idle_actions(0, animation.base_idle_actions);
            animation.requested = None;
            animation.not_before = None;
        }
        self.load = Load::Done;
        self.transition("idle_actions_unavailable", None);
        self.record(SessionDiagnostic::IdleActionsUnavailable);
    }

    fn complete_overlay(&mut self, layer: u8, frame: Option<BudgetedFrame>) {
        self.load = Load::Done;
        if let Some(id) = OverlayId::ALL.into_iter().find(|id| id.layer() == layer)
            && let Some(overlay) = &mut self.overlays[id.index()]
        {
            overlay.frame = frame;
            if overlay.frame.is_none() {
                self.fail_overlay(id, OverlayFailure::Cache);
            }
        }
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
                Ok(()) => self.load = Load::Wait(request),
                Err(AccessError::Busy) => self.asset_retry = Some(now + ASSET_RETRY),
                Err(
                    AccessError::InvalidFrame | AccessError::InvalidSource | AccessError::Stale,
                ) if request.tag().layer != ASSET_TAG.layer => {
                    self.complete_overlay(request.tag().layer, None);
                }
                Err(AccessError::InvalidFrame | AccessError::InvalidSource)
                    if self.is_actions_request(request) =>
                {
                    self.actions_unavailable();
                    self.asset_retry = Some(now);
                }
                Err(_) => self.unavailable(),
            },
            Load::Wait(request) => match worker.try_next() {
                Ok(Some(result)) if result.tag.layer != ASSET_TAG.layer => {
                    let frame = match result.result {
                        Ok(AssetData::Frame(frame)) => Some(frame),
                        _ => None,
                    };
                    self.complete_overlay(result.tag.layer, frame);
                }
                Ok(Some(result)) => match result.result {
                    Ok(AssetData::Metadata(meta)) => {
                        self.load = Load::Done;
                        if self.is_actions_request(request) {
                            if self.valid_actions_metadata(&meta) {
                                self.actions_metadata = Some(meta);
                            } else {
                                self.actions_unavailable();
                            }
                        } else {
                            if let Some(name) = meta.selected_theme() {
                                let Some(candidate) = std::mem::take(&mut self.candidates)
                                    .into_iter()
                                    .find(|candidate| candidate.name == name)
                                else {
                                    self.unavailable();
                                    return;
                                };
                                self.configure_theme(candidate.theme);
                                self.summary.selected_theme = Some(name);
                            }
                            self.check_tmux_badge_lease();
                            self.summary.metadata_loaded = true;
                            self.metadata = Some(meta);
                            if let Some(source) = self.actions_source {
                                self.asset_sequence += 1;
                                self.load = Load::Submit(AssetRequest::Open {
                                    tag: RequestTag {
                                        sequence: self.asset_sequence,
                                        ..ASSET_TAG
                                    },
                                    source,
                                });
                                self.asset_retry = Some(now);
                            }
                        }
                    }
                    Ok(AssetData::Frame(frame)) => {
                        self.summary.frame_ready = true;
                        self.art_dimensions.get_or_insert(frame.dimensions());
                        self.frame = Some(frame);
                        self.load = Load::Done;
                    }
                    Err(_) if self.is_actions_request(request) => {
                        self.actions_unavailable();
                        self.asset_retry = Some(now);
                    }
                    Err(WorkerError::Store(crate::assets::store::StoreError::SelectionSource)) => {
                        self.load = Load::Done;
                        self.transition("unavailable", Some("cache_stale"));
                        self.record(SessionDiagnostic::CacheStale);
                        self.disabled = true;
                    }
                    Err(WorkerError::NoEligibleTheme) => {
                        self.load = Load::Done;
                        self.candidates.clear();
                        self.transition("theme_selection_empty", None);
                        self.record(SessionDiagnostic::NoEligibleTheme);
                        self.disabled = true;
                    }
                    Err(_) => self.required_asset_failed(result.tag),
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

    fn is_actions_request(&self, request: AssetRequest) -> bool {
        let source = match request {
            AssetRequest::Open { source, .. } => source,
            AssetRequest::Frame(request) => request.source,
        };
        self.actions_source == Some(source)
    }

    fn valid_actions_metadata(&self, actions: &Metadata) -> bool {
        let idle = match &self.media {
            OwnedMedia::Animated { idle, .. } | OwnedMedia::AnimationTrial { idle, .. } => idle,
            OwnedMedia::Static { .. } => return false,
        };
        let Some(base) = self
            .metadata
            .as_ref()
            .and_then(|meta| meta.manifest().clip(idle))
        else {
            return false;
        };
        let action_id = format!("{idle}-action");
        let action_prefix = format!("{action_id}-");
        actions.manifest().raw().clips.iter().all(|clip| {
            (clip.id == action_id || clip.id.starts_with(&action_prefix))
                && (clip.native_fps.num, clip.native_fps.den)
                    == (base.native_fps.num, base.native_fps.den)
                && clip.variants.len() == base.variants.len()
                && base.variants.iter().all(|expected| {
                    clip.variants.iter().any(|variant| {
                        (variant.id.as_str(), variant.width, variant.height)
                            == (expected.id.as_str(), expected.width, expected.height)
                    })
                })
        })
    }

    fn file_transport(&self) -> bool {
        self.tmux
            .as_ref()
            .map_or(self.direct_files, tmux::Surface::can_send_file)
    }

    fn select_tier(&mut self, region: CellRegion) -> Option<SourceFrame> {
        let metadata = self.metadata.as_ref()?;
        let manifest = metadata.manifest();
        let file_transport = self.file_transport();
        let (primary, companion) = match &self.media {
            OwnedMedia::Static { clip } => (clip, None),
            OwnedMedia::Animated { intro, idle, .. }
            | OwnedMedia::AnimationTrial { intro, idle, .. } => (intro, Some(idle)),
        };
        let clip = manifest.clip(primary)?;
        if companion.is_none() && clip.durations_us.len() != 1 {
            return None;
        }
        if self.variants.is_empty() {
            let mut variants = clip.variants.iter().collect::<Vec<_>>();
            variants.sort_by_key(|v| std::cmp::Reverse(u64::from(v.width) * u64::from(v.height)));
            self.variants = variants.into_iter().map(|v| v.id.clone()).collect();
        }
        let (transport, reserve) = if let Some(surface) = &self.tmux {
            // The initial upload and grid are separate transactions.
            let reserve = surface.presented.map_or(0, |old| {
                let rows = self
                    .copy
                    .as_ref()
                    .filter(|copy| {
                        companion.is_some()
                            && copy.rows < region.height
                            && copy.minimum_columns <= region.width
                    })
                    .map_or(0, |copy| copy.rows);
                let previous = self.copy_drawn.as_ref().map(|draw| draw.footprint);
                let raw = tmux_output::relayout_reserve(region, old, rows, previous);
                surface.grid_reserve(raw)
            });
            (Transport::Tmux, reserve)
        } else {
            (Transport::Direct, *DIRECT_BARRIER_BYTES)
        };
        let transport_fits = |asset: &Metadata, raster: &Raster<'_>| {
            let file_path = file_transport.then(|| asset.file_path()).flatten();
            raster_fits(asset, raster.length_samples, transport, reserve, file_path)
        };
        // Keep the base action ID compatible with existing packs. Discover
        // sibling actions by prefix and keep their blob order stable on resize.
        let mut actions = Vec::new();
        if let Some(id) = companion {
            let base = format!("{id}-action");
            let prefix = format!("{base}-");
            for asset in std::iter::once(metadata).chain(self.actions_metadata.as_ref()) {
                actions.extend(
                    asset
                        .manifest()
                        .raw()
                        .clips
                        .iter()
                        .filter(|clip| clip.id == base || clip.id.starts_with(&prefix))
                        .map(|clip| (asset, clip)),
                );
            }
            actions.sort_unstable_by_key(|(asset, clip)| (asset.source(), clip.id.as_str()));
        }
        let dimensions = |tier: &str, check_transport, include_extra| {
            let primary = manifest.raster(primary, tier)?;
            if check_transport && !transport_fits(metadata, &primary) {
                return None;
            }
            let size = (primary.variant.width, primary.variant.height);
            if let Some(id) = companion {
                let counterpart = manifest.raster(id, tier)?;
                if size != (counterpart.variant.width, counterpart.variant.height)
                    || (check_transport && !transport_fits(metadata, &counterpart))
                {
                    return None;
                }
            }
            for (asset, action) in actions
                .iter()
                .filter(|(asset, _)| include_extra || asset.source() == metadata.source())
            {
                let raster = asset.manifest().raster(&action.id, tier)?;
                if size != (raster.variant.width, raster.variant.height)
                    || (check_transport && !transport_fits(asset, &raster))
                {
                    return None;
                }
            }
            Some(size)
        };
        let contain = match &self.hero_sizing {
            OwnedHeroSizing::Contain { reference_variant } => {
                let minimum = dimensions(reference_variant, false, false)?;
                self.contain_minimum = Some(minimum);
                let cell = (self.width_px_per_cell, self.height_px_per_cell);
                let (_, _, demand) = contained_layout(region, minimum, cell, self.copy.as_ref())?;
                Some((minimum, demand))
            }
            OwnedHeroSizing::Native { .. } => None,
        };
        let candidates = |check_transport, include_extra| {
            self.variants
                .iter()
                .enumerate()
                .filter_map(move |(index, tier)| {
                    Some((
                        (index, tier),
                        dimensions(tier, check_transport, include_extra)?,
                    ))
                })
        };
        let pick = |check_transport, include_extra| {
            if let Some((minimum, demand)) = contain {
                select_raster(candidates(check_transport, include_extra), minimum, demand)
            } else {
                let mut fits = candidates(check_transport, include_extra).filter_map(
                    |((index, tier), dimensions)| {
                        if index < self.selected_tier.unwrap_or(0) {
                            return None;
                        }
                        let (_, copy_area) = self.layout(region, dimensions)?;
                        Some(((index, tier), copy_area.is_some()))
                    },
                );
                fits.clone()
                    .find(|(_, includes_copy)| *includes_copy)
                    .or_else(|| fits.next())
                    .map(|(candidate, _)| candidate)
            }
        };
        let Some((index, tier)) = pick(true, true) else {
            if self.actions_metadata.is_some() && pick(true, false).is_some() {
                self.actions_unavailable();
                let selected = self.select_tier(region)?;
                self.last_tier_region = Some(region);
                return Some(selected);
            }
            return None;
        };
        let ideal = pick(false, true);
        let area = |size: (u32, u32)| u64::from(size.0) * u64::from(size.1);
        self.resolution_limited_by_transport = ideal
            .and_then(|(_, preferred)| dimensions(preferred, false, true))
            .zip(dimensions(tier, false, true))
            .is_some_and(|(desired, actual)| area(desired) > area(actual));
        if companion.is_none() {
            let raster = manifest.raster(primary, tier)?.variant;
            let spec = FrameRef {
                source: metadata.source(),
                index: *raster.frame_blob_indices.first()?,
            }
            .bind(metadata)?;
            self.selected_tier = Some(index);
            return Some(spec);
        }
        let (intro, idle, intro_rate, idle_rate, ceilings) = match &self.media {
            OwnedMedia::Static { .. } => unreachable!("static media returns above"),
            OwnedMedia::Animated {
                intro,
                idle,
                intro_rate,
                idle_rate,
                terminal_ceiling,
                host_ceiling,
            } => (
                intro,
                idle,
                *intro_rate,
                *idle_rate,
                Some((*terminal_ceiling, *host_ceiling)),
            ),
            OwnedMedia::AnimationTrial {
                intro,
                idle,
                intro_rate,
                idle_rate,
            } => (intro, idle, *intro_rate, *idle_rate, None),
        };
        let intro_raster = manifest.raster(intro, tier)?;
        let idle_raster = manifest.raster(idle, tier)?;
        let mut intro_frames = FrameMap::default();
        let mut idle_frames = FrameMap::default();
        intro_frames.append(metadata.source(), &intro_raster);
        idle_frames.append(metadata.source(), &idle_raster);
        let mut base_idle_frames = idle_frames.len();
        let mut base_idle_actions = 0;
        for (asset, action) in &actions {
            let raster = asset.manifest().raster(&action.id, tier)?;
            idle_frames.append(asset.source(), &raster);
            if asset.source() == metadata.source() {
                base_idle_frames = idle_frames.len();
                base_idle_actions += 1;
            }
        }
        if let Some(animation) = &mut self.animation {
            // Keep the admitted rates, logical clock and idle action order.
            animation.intro = intro_frames;
            animation.idle = idle_frames;
            animation.base_idle_frames = base_idle_frames;
            let (sample, _, _) = animation.sample(self.began.elapsed())?;
            let spec = animation.frame(sample)?;
            animation.requested = Some(sample);
            animation.current = None;
            animation.ready = None;
            animation.next_update = None;
            animation.selected_at = None;
            self.selected_tier = Some(index);
            return Some(spec);
        }
        let mut build = |clip: &crate::assets::manifest::Clip, requested| {
            let native = FrameRate::new(clip.native_fps.num, clip.native_fps.den).ok()?;
            let rate = match ceilings {
                Some((terminal, host)) => {
                    match playback::local_rate(requested, native, terminal, host) {
                        RateDecision::Ready(rate) => rate,
                        RateDecision::Pause { .. } => {
                            let warning = SessionDiagnostic::AnimationRateUnavailable;
                            if !self.diagnostics.contains(&warning) {
                                self.diagnostics.push(warning);
                            }
                            return None;
                        }
                    }
                }
                None => requested.min(native),
            };
            let timeline = Clip::new(
                clip.durations_us
                    .iter()
                    .copied()
                    .map(super::Duration::from_micros)
                    .collect(),
            )
            .ok()?;
            Some((rate, timeline))
        };
        let (intro_rate, intro_timeline) = build(intro_raster.clip, intro_rate)?;
        let (admitted_idle_rate, idle_timeline) = build(idle_raster.clip, idle_rate)?;
        let mut component = Component::new(Some(intro_timeline), Some(idle_timeline)).ok()?;
        for (_, action) in &actions {
            let (_, timeline) = build(action, idle_rate)?;
            component.add_idle_action(timeline);
        }
        let playback = Playback::new(vec![component], self.began.elapsed()).ok()?;
        let first = FrameRef {
            source: metadata.source(),
            index: *intro_raster.variant.frame_blob_indices.first()?,
        };
        let spec = first.bind(metadata)?;
        self.summary.animation_trial = ceilings.is_none();
        self.animation = Some(Animation {
            metadata: self.metadata.as_ref()?.clone(),
            actions_metadata: self.actions_metadata.clone(),
            base_idle_frames,
            base_idle_actions,
            playback,
            intro_rate,
            idle_rate: admitted_idle_rate,
            intro: intro_frames,
            idle: idle_frames,
            requested: Some(first),
            current: None,
            ready: None,
            next_update: None,
            requested_at: None,
            not_before: None,
            upload_delay: super::Duration::ZERO,
            selected_at: None,
        });
        self.selected_tier = Some(index);
        Some(spec)
    }

    fn request_frame(&mut self, frame: SourceFrame) {
        // A file refusal or tmux route change already reselects the raster.
        // Keep inline bytes unless this specific pack and range are usable.
        let file = self.file_transport()
            && self
                .metadata
                .iter()
                .chain(&self.actions_metadata)
                .find(|asset| asset.source() == frame.source)
                .and_then(Metadata::file_path)
                .is_some_and(|path| {
                    FilePng::new(path, frame.spec.offset, frame.spec.length).is_ok()
                });
        self.asset_sequence += 1;
        self.load = Load::Submit(AssetRequest::Frame(FrameRequest {
            verification: if file {
                FrameVerification::PreferFile
            } else {
                FrameVerification::Header
            },
            tag: RequestTag {
                sequence: self.asset_sequence,
                ..ASSET_TAG
            },
            source: frame.source,
            spec: frame.spec,
        }));
    }

    // Only the committed view uses this cache. The received view can be
    // ahead while application output is waiting for a safe restoration.
    fn committed_targets(&self, view: &PredictionView<'_>) -> Result<OwnedTargets, &'static str> {
        let prediction = view.status();
        if let Some(cached) = self.recognized.get()
            && cached.prediction == prediction
        {
            return cached.result;
        }
        let result = (self.locate)(view);
        self.recognized
            .set(Some(RecognizedTargets { prediction, result }));
        result
    }

    fn authority(&self, committed: &TerminalObservation) -> Result<Authority, &'static str> {
        // Relay always supplies its single committed observer. The received
        // view has a different lifecycle and is never memoized here.
        let prediction = committed.status();
        let previous_band = self
            .tmux
            .as_ref()
            .map_or(self.last_tier_region, |surface| surface.last_presented_band);
        if let Some(cached) = self.cached_authority.get()
            && cached.prediction == prediction
            && cached.dimensions == self.art_dimensions
            && cached.previous_band == previous_band
        {
            return cached.result;
        }
        let result = self.compute_authority(committed, previous_band);
        self.cached_authority.set(Some(CachedAuthority {
            prediction,
            dimensions: self.art_dimensions,
            previous_band,
            result,
        }));
        result
    }

    fn layout(
        &self,
        region: CellRegion,
        dimensions: (u32, u32),
    ) -> Option<(Placement, Option<CellRegion>)> {
        let cell = (self.width_px_per_cell, self.height_px_per_cell);
        let OwnedHeroSizing::Native {
            allow_integer_upscale,
        } = &self.hero_sizing
        else {
            let (hero, copy, _) =
                contained_layout(region, self.contain_minimum?, cell, self.copy.as_ref())?;
            return Some((hero, copy));
        };
        let hero = placement(region, dimensions, cell, *allow_integer_upscale)?;
        if let Some(copy) = &self.copy {
            // Optional integer upscaling should not crowd out authored copy
            // when the native size leaves room for it.
            if let Some(layout) = copy_layout(region, hero, copy)
                .or_else(|| copy_layout(region, placement(region, dimensions, cell, false)?, copy))
            {
                return Some(layout);
            }
        }
        Some((hero, None))
    }

    fn compute_authority(
        &self,
        committed: &TerminalObservation,
        previous_band: Option<CellRegion>,
    ) -> Result<Authority, &'static str> {
        let view = committed
            .view()
            .ok_or_else(|| match committed.status().disabled {
                Some(DisableReason::Geometry) => "prediction_geometry",
                Some(DisableReason::FeedLimit) => "prediction_feed_limit",
                Some(DisableReason::WorkLimit) => "prediction_work_limit",
                Some(DisableReason::TimeLimit) => "prediction_time_limit",
                Some(DisableReason::CounterOverflow) => "prediction_counter_overflow",
                None => "prediction_unavailable",
            })?;
        let targets = self.committed_targets(&view)?;
        let mut region = targets.decoration.ok_or("decoration_absent")?;
        if region.width == 0
            || region.height == 0
            || region
                .column
                .checked_add(region.width)
                .is_none_or(|end| end > view.columns())
            || region
                .row
                .checked_add(region.height)
                .is_none_or(|end| end > view.rows())
        {
            return Err("band_geometry");
        }
        // Keep an established composition when an adapter expands its band
        // into cells whose background has not been proved yet.
        if let Some(previous) = previous_band
            && previous != region
            && region_contains(region, previous)
            && self.trust.authorize(&view, region).is_none()
            && self.trust.authorize(&view, previous).is_some()
        {
            region = previous;
        }
        let mut layout = self
            .art_dimensions
            .and_then(|size| self.layout(region, size));
        // Blank margins and gaps carry no writes. Prove the hero here and
        // the sampled copy footprint (including cleanup) before emitting it.
        let mut anchor = layout.and_then(|(hero, _)| self.trust.authorize(&view, hero.footprint));
        if anchor.is_none()
            && let Some(size) = self.art_dimensions
            && layout.is_some()
            && let Some(band) = self.trust.largest_blank_band(&view, region)
            && let Some(fallback) = self.layout(band, size)
        {
            region = band;
            anchor = self.trust.authorize(&view, fallback.0.footprint);
            layout = Some(fallback);
        }
        let overlay_areas =
            self.overlay_targets(targets, |area| self.trust.address(&view, area).is_some());
        Ok(Authority {
            overlay_areas,
            region,
            placement: layout.map(|(placement, _)| placement),
            copy_area: layout.and_then(|(_, copy_area)| copy_area),
            anchor,
        })
    }

    fn overlay_targets(
        &self,
        targets: OwnedTargets,
        allowed: impl Fn(CellRegion) -> bool,
    ) -> [Option<CellRegion>; 2] {
        let mut areas = [targets.badge, targets.title];
        for (area, overlay) in areas.iter_mut().zip(&self.overlays) {
            *area = area.filter(|&area| {
                overlay.is_some()
                    && targets
                        .decoration
                        .is_none_or(|region| !regions_overlap(area, region))
                    && allowed(area)
            });
        }
        let [badge, title] = areas;
        if badge
            .zip(title)
            .is_some_and(|(badge, title)| regions_overlap(badge, title))
        {
            areas[OverlayId::Title.index()] = None;
        }
        areas
    }

    fn observe_authority(
        &mut self,
        committed: &TerminalObservation,
    ) -> Option<(Placement, Anchor)> {
        let Authority {
            placement, anchor, ..
        } = match self.authority(committed) {
            Ok(authority) => authority,
            Err(reason) => {
                self.authority_transition("candidate_absent", Some(reason));
                return None;
            }
        };
        if self.art_dimensions.is_none() {
            self.authority_transition("awaiting_art_dimensions", None);
        } else if placement.is_none() {
            self.authority_transition("placement_does_not_fit", None);
        } else if anchor.is_none() {
            let detail = (!self.trust.is_valid()).then_some("terminal_proof_invalidated");
            self.authority_transition("trust_rejected", detail);
        } else {
            self.authority_transition("region_authorized", None);
        }
        self.summary.candidate_observed = true;
        self.summary.fit_observed |= placement.is_some();
        self.summary.trust_observed |= anchor.is_some();
        Some((placement?, anchor?))
    }

    fn cancel_drain(&mut self) {
        // Invalidation also covers the interval *before* timeout and the
        // final bytes of an expired upload. Live ACKs keep their own scope.
        self.input.cancel_drain();
        if let Some(active) = &mut self.active {
            active.timeout_drain = TimeoutDrain::Invalidated;
        }
    }

    pub(super) fn committed(&mut self, bytes: &[u8]) {
        // Application output can redefine an ID, even during teardown.
        self.cancel_drain();
        if !self.summary.placement_acknowledged {
            self.startup.output(super::Instant::now());
        }
        self.cached_authority.set(None);
        let trusted = self.trust.is_valid();
        self.trust.advance(bytes);
        if let Some(surface) = &mut self.tmux {
            surface.recheck_cleanup(self.trust.tmux_replacement());
            // Recovery can re-establish screen contents later, but cannot
            // prove that unseen child commands left the same IDs in place.
            if !self.trust.is_valid() && surface.abandon_deletes() {
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
            }
        } else if self.trust.application_queries().is_none()
            && let Some(active) = &mut self.active
            && active.completion.is_none()
        {
            // Replies to an untracked command can match either the action
            // or the fence. Forward both shapes to the application.
            active.completion = self.ledger.cancel(active.token);
        }
        if trusted && !self.trust.is_valid() {
            self.transition("terminal_proof_invalidated", None);
        }
        let admitted = self.batch.active();
        self.batch.committed(bytes.len());
        if admitted && !self.batch.active() {
            self.frame_turn = FrameTurn::AfterBatch;
        }
    }

    pub(super) fn resize(&mut self, size: Winsize, writer: &mut TerminalWriter) {
        self.revoke(writer, RevokeReason::ResizeSignal);
        if let Some(surface) = &mut self.tmux {
            if (size.ws_row, size.ws_col) != (self.initial_size.ws_row, self.initial_size.ws_col) {
                surface.note_resize();
            }
            self.initial_size = size;
            self.trust.resize_tmux(size.ws_row, size.ws_col);
            surface.reselect_after_withdrawal = true;
        }
    }

    pub(super) fn refresh_geometry(&mut self, terminal: &super::File, writer: &mut TerminalWriter) {
        // A partial tmux upload can still have an entire grid update behind
        // it. Recheck even during shutdown until cleanup is ID-only.
        if let Some(surface) = &self.tmux
            && surface.geometry_lost
        {
            return;
        }
        let pending_tmux = self.tmux.is_some() && writer.graphics.has_pending();
        let pending_copy = self.active.as_ref().is_some_and(|active| {
            !active.sent && matches!(active.step, Step::Copy | Step::ClearCopy)
        });
        if !pending_copy
            && !pending_tmux
            && (self.disabled
                || writer.graphics.is_started()
                || (!writer.graphics.has_pending() && !self.batch.awaiting_first_write()))
        {
            return;
        }
        if !Self::geometry_matches(terminal, self.initial_size) {
            self.revoke(writer, RevokeReason::GeometryChanged);
        }
    }

    fn geometry_matches(terminal: &super::File, old: Winsize) -> bool {
        super::tcgetwinsize(terminal).is_ok_and(|new| {
            (new.ws_row, new.ws_col, new.ws_xpixel, new.ws_ypixel)
                == (old.ws_row, old.ws_col, old.ws_xpixel, old.ws_ypixel)
        })
    }

    // A large envelope can only win contention after a complete admitted
    // application batch. A frame gets one attempt, even if it would block.
    pub(super) fn defer_application_read(
        &mut self,
        writer: &TerminalWriter,
        writable: bool,
        empty: bool,
    ) -> bool {
        let defer = self.frame_turn != FrameTurn::YieldToApplication
            && writable
            && empty
            && writer
                .graphics
                .unstarted()
                .is_some_and(|(_, len)| len <= CHUNK || self.frame_turn == FrameTurn::AfterBatch)
            && match &self.tmux {
                Some(surface) => surface.frame_staged(),
                None => self.active.as_ref().is_some_and(|active| {
                    !active.sent && matches!(active.step, Step::Frame | Step::Select)
                }),
            };
        self.frame_turn = if defer {
            FrameTurn::YieldToApplication
        } else {
            FrameTurn::Normal
        };
        defer
    }

    // Only read a new application batch after the previous one is committed.
    // An admitted batch may be partially written; no graphics or later batch
    // can interrupt it before its proven complete terminal boundary.
    pub(super) fn can_read_application(&self, empty: bool) -> bool {
        !self.batch.active() && (empty || (self.disabled && !self.has_cleanup()))
    }

    pub(super) fn may_join_application(&self) -> bool {
        if let Some(surface) = &self.tmux {
            return !self.disabled && !surface.withdraw && surface.has_visible_layer();
        }
        !self.disabled
            && self.waiting_for_overlays == 0
            && ((!self.withdrawn && self.placed_region.is_some())
                || self
                    .overlays
                    .iter()
                    .flatten()
                    .any(|overlay| overlay.area.is_some()))
            && self.active.as_ref().is_none_or(|active| {
                matches!(active.step, Step::Frame | Step::Select | Step::Copy)
                    || active.sent
                        && matches!(
                            active.step,
                            Step::OverlayAllocate(_) | Step::OverlayPlace(_)
                        )
            })
    }

    pub(super) fn app_bytes(
        &mut self,
        bytes: &[u8],
        received: &TerminalObservation,
        writer: &mut TerminalWriter,
    ) {
        if self.tmux.is_some() {
            self.tmux_app_bytes(bytes, received, writer);
            return;
        }
        // A queued update has not touched the host. Release it so application
        // output can go first and the next draw uses the new clock and cursor.
        if !writer.graphics.is_started()
            && self.active.as_ref().is_some_and(|active| {
                !active.sent
                    && matches!(
                        active.step,
                        Step::Probe
                            | Step::Allocate
                            | Step::Frame
                            | Step::Select
                            | Step::Copy
                            | Step::OverlayAllocate(_)
                            | Step::OverlayPlace(_)
                    )
            })
        {
            self.cancel_pending_draw(writer);
        }
        let can_preserve_batch = self.may_join_application();
        let targets = if can_preserve_batch
            || self
                .overlays
                .iter()
                .flatten()
                .any(|overlay| overlay.area.is_some())
        {
            received.view().and_then(|view| (self.locate)(&view).ok())
        } else {
            None
        };
        let areas = targets
            .map(|targets| self.overlay_targets(targets, |_| true))
            .unwrap_or_default();
        for (id, expected) in OverlayId::ALL.into_iter().zip(areas) {
            let Some(overlay) = &mut self.overlays[id.index()] else {
                continue;
            };
            let conflict = match overlay.area {
                Some(area) => expected != Some(area) || !self.trust.preserves(area, bytes),
                None => {
                    // The terminal may already have assigned the ID, even
                    // while the allocation reply or fence is still pending.
                    let allocating = self
                        .active
                        .as_ref()
                        .is_some_and(|active| active.step == Step::OverlayAllocate(id));
                    (allocating || overlay.image.is_some()) && !self.trust.preserves_images(bytes)
                }
            };
            if conflict {
                overlay.retry_after = Some(super::Instant::now() + OVERLAY_RETRY_DELAY);
                overlay.withdraw = true;
                self.waiting_for_overlays = bytes.len();
            }
        }
        let preserves_hero = can_preserve_batch
            && self
                .placed_region
                .is_some_and(|hero| self.preserves_artwork(targets, hero, None, bytes));
        if !preserves_hero {
            self.revoke_on_activity(writer, RevokeReason::ApplicationOutput);
        }
        if can_preserve_batch && !self.hold_application() {
            self.batch.admit(bytes.len());
            self.summary.preserved_output_batches += 1;
        }
    }

    // The hero and its native copy withdraw together. Title and badge have
    // their own targets and restoration rules, independent of this decision.
    fn preserves_artwork(
        &self,
        targets: Option<OwnedTargets>,
        hero: CellRegion,
        staged_hero: Option<CellRegion>,
        bytes: &[u8],
    ) -> bool {
        let Some(region) = targets.and_then(|targets| targets.decoration) else {
            return false;
        };
        let artwork = ArtworkRegions {
            hero,
            staged_hero,
            copy: [
                self.copy_drawn.as_ref().map(|draw| draw.footprint),
                self.copy_staged.as_ref().map(|draw| draw.footprint),
            ],
        };
        artwork.regions().all(|area| region_contains(region, area))
            && self.trust.preserves_artwork(artwork, bytes)
    }

    #[cfg(test)]
    fn app_output(&mut self, writer: &mut TerminalWriter) {
        self.revoke_on_activity(writer, RevokeReason::ApplicationOutput);
    }

    fn revoke_on_activity(&mut self, writer: &mut TerminalWriter, reason: RevokeReason) {
        if self.image.is_some()
            || self
                .active
                .as_ref()
                .is_some_and(|a| matches!(a.step, Step::Allocate | Step::Place))
        {
            self.revoke(writer, reason);
        }
    }

    pub(super) fn revoke(&mut self, writer: &mut TerminalWriter, reason: RevokeReason) {
        self.frame_turn = FrameTurn::Normal;
        if self.tmux.is_some() {
            self.tmux_revoke(writer, reason);
            return;
        }
        self.cancel_drain();
        // The shell could have redefined any image while we were stopped.
        if self.quiet_cleanup == QuietCleanup::Queued && matches!(reason, RevokeReason::Resume) {
            self.cancel_quiet_cleanup(writer);
        }
        if !matches!(reason, RevokeReason::ApplicationOutput) {
            self.waiting_for_overlays = 0;
        }
        self.batch.cancel_if_unsent();
        if matches!(
            reason,
            RevokeReason::ResizeSignal
                | RevokeReason::GeometryChanged
                | RevokeReason::Suspend
                | RevokeReason::Resume
        ) {
            self.abandon_copy_geometry(writer);
        }
        if self.disabled {
            return;
        }
        self.cached_authority.set(None);
        self.pause_animation(PauseReason::TargetAbsent);
        let transient = matches!(reason, RevokeReason::ApplicationOutput);
        let already_withdrawn = self.withdrawn;
        self.withdrawn = true;
        if !transient {
            self.disabled = true;
            if !matches!(reason, RevokeReason::ChildExit | RevokeReason::InputClosed) {
                self.trust.invalidate();
            }
        }
        self.summary.revoke_reason.get_or_insert(reason.label());
        if !transient || !already_withdrawn {
            self.last_authority_state = None;
            self.transition(
                if transient { "withdrawn" } else { "disabled" },
                Some(reason.label()),
            );
        }
        if !transient && !matches!(reason, RevokeReason::ChildExit | RevokeReason::InputClosed) {
            self.record(SessionDiagnostic::GraphicsRevoked);
        }
        if let Some(active) = &self.active
            && !matches!(
                active.step,
                Step::Remove | Step::ClearCopy | Step::OverlayRemove(_)
            )
            && !active.sent
        {
            self.cancel_pending_draw(writer);
        }
    }

    fn cancel_pending_draw(&mut self, writer: &mut TerminalWriter) {
        let output::Revocation::Cancelled { token, .. } = writer.graphics.revoke(DIRECT_GENERATION)
        else {
            return;
        };
        let active = self.active.take().expect("cancelled a staged transaction");
        debug_assert_eq!(token, active.token);
        self.ledger.cancel(token);
        if active.step == Step::Copy {
            self.copy_staged = None;
            self.sampled_copy = None;
        }
        if let Step::OverlayPlace(id) = active.step {
            self.overlays[id.index()].as_mut().unwrap().area = None;
        }
        if let Some(ticket) = active.ticket
            && let Some(image) = self.resource_mut(active.step)
        {
            let _ = image.cancel_unsent(ticket);
        }
    }

    fn abandon_copy_geometry(&mut self, writer: &mut TerminalWriter) {
        self.copy_failed = true;
        let drawn = self.copy_drawn.take().is_some();
        let staged = self.copy_staged.take().is_some();
        if drawn || staged && writer.graphics.is_started() {
            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        }
        if self.active.as_ref().is_some_and(|active| {
            !active.sent && matches!(active.step, Step::Copy | Step::ClearCopy)
        }) {
            match writer.graphics.revoke(DIRECT_GENERATION) {
                output::Revocation::Cancelled { token, .. } => {
                    let active = self.active.take().unwrap();
                    debug_assert_eq!(token, active.token);
                    self.ledger.cancel(token);
                }
                output::Revocation::Finishing => writer.graphics.discard_revoked_grid(),
                output::Revocation::Unchanged => {}
            }
        }
    }

    fn pause_animation(&mut self, reason: PauseReason) {
        self.sampled_copy = None;
        if let Some(animation) = &mut self.animation {
            let _ = animation.playback.pause(reason, self.began.elapsed());
        }
    }

    pub(super) fn has_cleanup(&self) -> bool {
        self.tmux.as_ref().is_some_and(tmux::Surface::has_cleanup)
            || self.active.is_some()
            || self.image.is_some()
            || self.copy_drawn.is_some()
            || self
                .overlays
                .iter()
                .flatten()
                .any(|overlay| overlay.image.is_some())
    }

    /// Wait for deletion evidence before forwarding bytes that could redefine
    /// an image allocated by this session. Timed-out removal releases the application.
    pub(super) fn hold_application(&self) -> bool {
        if let Some(surface) = &self.tmux {
            return surface.hold_application() && !self.batch.active();
        }
        self.waiting_for_overlays != 0
            || (self.disabled || self.withdrawn)
                && !self.batch.active()
                && (self.image.is_some()
                    || self.copy_drawn.is_some()
                    || self.disabled
                        && self
                            .overlays
                            .iter()
                            .flatten()
                            .any(|overlay| overlay.image.is_some())
                    || self.active.as_ref().is_some_and(|a| {
                        matches!(a.step, Step::Allocate | Step::Place | Step::Remove)
                            || self.disabled
                                && matches!(
                                    a.step,
                                    Step::OverlayAllocate(_)
                                        | Step::OverlayPlace(_)
                                        | Step::OverlayRemove(_)
                                )
                    }))
    }

    pub(super) fn admission(&self, committed: &TerminalObservation) -> GraphicsAdmission {
        if self.batch.active()
            || !committed.is_ground()
            || committed.synchronized_update() != SynchronizedUpdate::Disabled
        {
            return GraphicsAdmission::Closed;
        }
        if let Some(surface) = &self.tmux {
            return surface.admission();
        }
        if self.quiet_cleanup == QuietCleanup::Queued {
            return GraphicsAdmission::RemovalOnly;
        }
        let Some(active) = &self.active else {
            return GraphicsAdmission::Closed;
        };
        if matches!(
            active.step,
            Step::Remove | Step::ClearCopy | Step::OverlayRemove(_)
        ) {
            return GraphicsAdmission::RemovalOnly;
        }
        if let Step::OverlayPlace(id) = active.step
            && !self
                .direct_overlay_target(id, committed)
                .is_some_and(|(area, _)| {
                    self.overlays[id.index()]
                        .as_ref()
                        .and_then(|overlay| overlay.area)
                        == Some(area)
                })
        {
            return GraphicsAdmission::Closed;
        }
        if !self.disabled
            && (!self.withdrawn
                || matches!(
                    active.step,
                    Step::Probe | Step::OverlayAllocate(_) | Step::OverlayPlace(_)
                ))
            && (!matches!(
                active.step,
                Step::Place | Step::Frame | Step::Select | Step::Copy
            ) || matches!(
                self.authority(committed),
                Ok(Authority {
                    placement: Some(_),
                    anchor: Some(_),
                    ..
                })
            ))
        {
            GraphicsAdmission::Open
        } else {
            GraphicsAdmission::Closed
        }
    }

    fn available_nonce(&self, reserve_cleanup: bool) -> Option<ImageId> {
        let queries = self.trust.application_queries()?;
        let first = self.nonce.checked_add(1)?;
        // A late frame or selection can only be drained by its immediately
        // consecutive cleanup fence. Skip a gap before starting the draw.
        let free = (first..=u32::MAX).find(|id| {
            !queries.contains(id)
                && (!reserve_cleanup
                    || id
                        .checked_add(1)
                        .is_some_and(|next| !queries.contains(&next)))
        })?;
        ImageId::new(free).ok()
    }

    fn next_nonce(&mut self) -> Option<ImageId> {
        let nonce = self.available_nonce(false)?;
        self.nonce = nonce.get();
        Some(nonce)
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
            generation: DIRECT_GENERATION,
            sequence: u64::from(nonce.get()),
        };
        let now = self.began.elapsed();
        let action = (!matches!(step, Step::Probe | Step::Copy | Step::ClearCopy))
            .then(|| request.expected_reply());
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
        self.summary.probe_submitted |= step == Step::Probe;
        match step {
            Step::Probe => self.transition("probe_submitted", None),
            Step::Allocate => self.transition("allocation_submitted", None),
            Step::Place => self.transition("placement_submitted", None),
            Step::Remove => self.transition("removal_submitted", None),
            Step::Frame
            | Step::Select
            | Step::Copy
            | Step::ClearCopy
            | Step::OverlayAllocate(_)
            | Step::OverlayPlace(_)
            | Step::OverlayRemove(_) => {}
        }
        self.active = Some(Active {
            step,
            token,
            ticket,
            sent: false,
            timeout_drain: TimeoutDrain::Eligible,
            completion: None,
        });
        true
    }

    pub(super) fn written(&mut self, operation: output::Operation) {
        if self.frame_turn == FrameTurn::AfterBatch {
            self.frame_turn = FrameTurn::Normal;
        }
        if self.tmux.is_some() {
            self.tmux_written(operation);
            return;
        }
        if self.quiet_cleanup == QuietCleanup::Queued && operation.token == QUIET_CLEANUP {
            self.quiet_cleanup = QuietCleanup::WrittenUntil(self.began.elapsed() + REPLY_TIME);
            self.transition("quiet_cleanup_written", None);
            return;
        }
        if let Some(active) = &mut self.active
            && active.token == operation.token
        {
            active.sent = true;
            if let TimeoutDrain::AfterWrite(frame, nonce) = active.timeout_drain
                && !operation.stale
            {
                self.input.drain_frame(frame, nonce);
                active.timeout_drain = TimeoutDrain::Invalidated;
            }
            // A completed stale draw can still leave text on the same grid.
            // Geometry loss discards the staged footprint before this callback.
            if active.step == Step::Copy
                && let Some(drawn) = self.copy_staged.take()
            {
                self.copy_drawn = Some(drawn);
            }
        }
    }

    fn resource_mut(&mut self, step: Step) -> Option<&mut Image> {
        match step {
            Step::OverlayAllocate(id) | Step::OverlayPlace(id) | Step::OverlayRemove(id) => {
                self.overlays[id.index()].as_mut()?.image.as_mut()
            }
            _ => self.image.as_mut(),
        }
    }

    fn finish(&mut self, active: Active, completion: Completion) {
        let positive = completion.outcome == Outcome::PositiveAction;
        let allocation_refused =
            completion.outcome == Outcome::Rejected && completion.assigned.is_none();
        // A terminal-assigned ID must be outside the query namespace and
        // unowned, regardless of which layer was uploaded first.
        let assigned = completion.assigned.filter(|&assigned| {
            assigned.get() < self.nonce_floor
                && self
                    .image
                    .as_ref()
                    .is_none_or(|image| image.id() != assigned)
                && self.overlays.iter().flatten().all(|overlay| {
                    overlay
                        .image
                        .as_ref()
                        .is_none_or(|image| image.id() != assigned)
                })
        });
        match active.step {
            Step::Probe if completion.outcome == Outcome::QueryOnly => {
                self.supported = true;
                self.summary.query_acknowledged = true;
                self.transition("probe_acknowledged", None);
            }
            Step::Probe => {
                self.transition("probe_failed", Some(outcome_label(completion.outcome)));
                self.unavailable();
            }
            Step::Allocate => {
                if allocation_refused
                    && self.direct_files
                    && self.frame.as_ref().and_then(direct_file_frame).is_some()
                {
                    // A clean refusal of the file transfer leaves no resource
                    // to adopt. Reconsider the tier for inline transfer.
                    self.direct_files = false;
                    self.frame = None;
                    self.art_dimensions = None;
                    self.cached_authority.set(None);
                    self.selected_tier = None;
                    self.last_tier_region = None;
                    return;
                }
                // Even a timed-out barrier can leave an acknowledged allocation.
                if let Some(id) = assigned
                    && let Some((width, height)) = self.art_dimensions
                {
                    let kind = if let Some(animation) = &mut self.animation {
                        animation.current = animation.requested.take();
                        ImageKind::Animated
                    } else {
                        ImageKind::Static
                    };
                    self.summary.allocation_acknowledged = true;
                    self.image = Some(Image::from_uploaded(
                        id,
                        PlacementId::new(self.nonce_floor).unwrap(),
                        PixelSize::new(width, height).expect("validated frame size"),
                        kind,
                    ));
                }
                if self.animation.is_some() {
                    self.frame = None;
                }
                if !positive || self.image.is_none() {
                    self.transition("allocation_failed", Some(outcome_label(completion.outcome)));
                    if self.image.is_none() && !allocation_refused {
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
                    if self.resolution_limited_by_transport {
                        self.record(SessionDiagnostic::HeroResolutionLimitedByTransport);
                    }
                    self.summary.placement_acknowledged = true;
                    self.summary.placements_acknowledged += 1;
                    self.summary.last_hero_pixels = self.art_dimensions;
                    self.summary.last_hero_cells =
                        self.placed_region.map(|area| (area.width, area.height));
                    self.transition("placement_acknowledged", None);
                    if let Some(animation) = &mut self.animation {
                        let now = super::Instant::now();
                        animation.selected_at = Some(now);
                        if animation.playback.presented(now - self.began).is_err() {
                            self.unavailable();
                        }
                    }
                } else {
                    self.transition("placement_failed", Some(outcome_label(completion.outcome)));
                    self.unavailable();
                }
            }
            Step::Frame | Step::Select => {
                let accepted = positive
                    || (active.step == Step::Select && completion.outcome == Outcome::BarrierOnly);
                let image = self.image.as_mut().unwrap();
                let _ = image.complete(active.ticket.unwrap(), accepted);
                if accepted {
                    let animation = self.animation.as_mut().unwrap();
                    if active.step == Step::Frame {
                        self.summary.frame_uploads_acknowledged += 1;
                        animation.ready = animation.requested.take();
                        if let Some(started) = animation.requested_at.take() {
                            let observed = started.elapsed();
                            animation.upload_delay = (animation.upload_delay + observed) / 2;
                        }
                    } else {
                        animation.current = animation.ready.take();
                        let now = super::Instant::now();
                        animation.selected_at = Some(now);
                        let elapsed = (now - self.began)
                            .as_millis()
                            .try_into()
                            .unwrap_or(u64::MAX);
                        self.summary.first_frame_selection_ms.get_or_insert(elapsed);
                        self.summary.last_frame_selection_ms = Some(elapsed);
                        self.summary.frame_updates_acknowledged += 1;
                    }
                } else {
                    let stage = if active.step == Step::Frame {
                        "frame_failed"
                    } else {
                        "selection_failed"
                    };
                    self.transition(stage, Some(outcome_label(completion.outcome)));
                    self.unavailable();
                }
            }
            Step::Copy => {
                if completion.outcome == Outcome::QueryOnly {
                    self.summary.copy_updates_acknowledged += 1;
                } else {
                    self.copy_failed = true;
                }
            }
            Step::OverlayAllocate(id) => {
                let overlay = self.overlays[id.index()].as_mut().unwrap();
                if let Some(assigned) = assigned
                    && let Some(frame) = &overlay.frame
                {
                    let (width, height) = frame.dimensions();
                    overlay.image = Some(Image::from_uploaded(
                        assigned,
                        PlacementId::new(self.nonce_floor).unwrap(),
                        PixelSize::new(width, height).expect("validated overlay size"),
                        ImageKind::Static,
                    ));
                }
                let missing = overlay.image.is_none();
                if !positive || missing {
                    self.fail_overlay(id, OverlayFailure::Allocation(completion.outcome));
                }
                if missing && !allocation_refused {
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                }
            }
            Step::OverlayPlace(id) => {
                let overlay = self.overlays[id.index()].as_mut().unwrap();
                let _ = overlay
                    .image
                    .as_mut()
                    .unwrap()
                    .complete(active.ticket.unwrap(), positive);
                if positive {
                    match id {
                        OverlayId::Badge => self.summary.badge_placements_acknowledged += 1,
                        OverlayId::Title => self.summary.title_placements_acknowledged += 1,
                    }
                } else {
                    self.fail_overlay(id, OverlayFailure::Placement(completion.outcome));
                }
            }
            Step::OverlayRemove(id) => {
                let overlay = self.overlays[id.index()].as_mut().unwrap();
                overlay.image = None;
                overlay.area = None;
                overlay.withdraw = false;
                if !matches!(
                    completion.outcome,
                    Outcome::PositiveAction | Outcome::BarrierOnly
                ) {
                    overlay.failed = true;
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                }
            }
            Step::ClearCopy => {
                if completion.outcome != Outcome::QueryOnly {
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                }
                self.copy_drawn = None;
            }
            Step::Remove => {
                self.summary.removal_acknowledged = positive;
                self.summary.removal_barrier_observed = matches!(
                    completion.outcome,
                    Outcome::PositiveAction | Outcome::BarrierOnly
                );
                self.transition("removal_completed", Some(outcome_label(completion.outcome)));
                if !self.summary.removal_barrier_observed {
                    self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    self.disabled = true;
                }
                self.image = None;
                self.placed_region = None;
            }
        }
    }

    fn next_animation_step(&mut self) -> Option<Step> {
        let animation = self.animation.as_mut()?;
        let now = super::Instant::now();
        let Some((wanted, phase, next_change)) = animation.sample(now - self.began) else {
            self.unavailable();
            return None;
        };
        if phase == Phase::Idle && self.summary.first_idle_sample_ms.is_none() {
            self.summary.first_idle_sample_ms = Some(
                (now - self.began)
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX),
            );
        }
        if let Some(ready) = animation.ready {
            if ready == wanted {
                let due = select_due(animation.selected_at, animation.interval(phase), now);
                self.sample_wake = due;
                return due.is_none().then_some(Step::Select);
            }
            if let Some(at) = animation.not_before
                && now < at
            {
                self.sample_wake = Some(at);
                return None;
            }
            let image = self.image.as_mut().expect("ready frame has an owned image");
            if image.discard_ready().is_err() {
                self.unavailable();
                return None;
            }
            animation.ready = None;
        }
        if !matches!(self.load, Load::Done) {
            // The worker (or Busy retry) wakes us while this single read is active.
            return None;
        }
        if self.frame.is_some() {
            if animation.requested != animation.current
                && (animation.requested == Some(wanted)
                    || animation.not_before.is_some_and(|at| now < at))
            {
                if let Some(at) = animation.next_update
                    && now < at
                {
                    self.sample_wake = Some(at);
                    return None;
                }
                animation.requested_at = Some(now);
                animation.next_update = Some(now + animation.interval(phase));
                return Some(Step::Frame);
            }
            self.frame = None;
            animation.requested = None;
        }
        // Selection still requires a match against the live clock. When a
        // transfer spans multiple samples, even the next sample can expire
        // in transit, so prefetch for the estimated completion time.
        let interval = animation.interval(phase);
        let upload_wait = animation.next_update.map_or(super::Duration::ZERO, |at| {
            at.saturating_duration_since(now)
        });
        let lead = (upload_wait + animation.upload_delay).min(interval);
        let mut upload = wanted;
        let mut not_before = None;
        if let Some(delay) = next_change {
            if animation.current == Some(wanted) && delay > lead {
                self.sample_wake = Some(now + (delay - lead));
                return None;
            }
            let paced = select_due(animation.selected_at, interval, now)
                .map_or(super::Duration::ZERO, |at| at - now);
            let after = if animation.upload_delay > interval {
                upload_wait + animation.upload_delay
            } else {
                delay
            };
            if delay <= lead.max(paced)
                && let Some((phase, sample)) = animation.playback.upcoming(0, after)
            {
                upload = animation.reference(phase, sample)?;
                not_before = Some(now + after);
            }
        }
        if animation.current == Some(upload) {
            self.sample_wake = next_change.map(|delay| now + delay);
            return None;
        }
        let Some(spec) = animation.frame(upload) else {
            self.unavailable();
            return None;
        };
        animation.not_before = not_before;
        animation.requested = Some(upload);
        self.request_frame(spec);
        self.load();
        None
    }

    // Only on a disabled surface when a delete timed out wholly unsent
    // or no exclusive query ID remains.
    // Send up to three owned deletes ahead of application bytes
    // that could redefine them. No text, placement, timer or reply is added.
    fn quiet_delete_remaining(&mut self, writer: &mut TerminalWriter) {
        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        self.waiting_for_overlays = 0;
        self.placed_region = None;
        let overlays = std::mem::take(&mut self.overlays);
        let mut images = overlays
            .into_iter()
            .flatten()
            .filter_map(|overlay| overlay.image)
            .chain(self.image.take());
        let Some(first) = images.next() else { return };
        let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES)
            .expect("nonzero writer limit");
        let mut bytes = Vec::new();
        let first_id = first.id();
        for image in std::iter::once(first).chain(images) {
            let Ok(delete) = encoder.control(&format!("a=d,d=I,i={},q=2", image.id().get())) else {
                return;
            };
            bytes.extend_from_slice(delete.bytes());
        }
        let request = EncodedRequest::quiet(Transaction::raw(bytes), first_id, true);
        if writer.graphics.submit(request, QUIET_CLEANUP).is_ok() {
            self.quiet_cleanup = QuietCleanup::Queued;
        }
    }

    fn cancel_quiet_cleanup(&mut self, writer: &mut TerminalWriter) {
        if !writer.graphics.is_started() {
            writer.graphics.revoke(QUIET_CLEANUP.generation);
            self.quiet_cleanup = QuietCleanup::Idle;
        }
    }

    pub(super) fn tick(
        &mut self,
        writer: &mut TerminalWriter,
        committed: &TerminalObservation,
        empty: bool,
    ) {
        if (!self.summary.primary_screen_observed
            || self.summary.first_alternate_screen_ms.is_none())
            && let Some(view) = committed.view()
            && view.syntax_complete()
        {
            if view.alternate() {
                if self.summary.first_alternate_screen_ms.is_none() {
                    self.summary.first_alternate_screen_ms = Some(self.elapsed_ms());
                }
            } else {
                self.summary.primary_screen_observed = true;
            }
        }
        self.startup.wake = None;
        self.sample_wake = None;
        self.copy_wake = None;
        self.overlay_wake = None;
        if self.tmux.is_some() {
            self.tmux_tick(writer, committed, empty);
            return;
        }
        if self.quiet_cleanup == QuietCleanup::Queued {
            // If parser authority is lost, never replay a delete after
            // releasing output that could have transferred ID ownership.
            if matches!(self.admission(committed), GraphicsAdmission::Closed) {
                self.cancel_quiet_cleanup(writer);
            }
            return;
        }
        if self.batch.active() {
            return;
        }
        if let Some(active) = &mut self.active {
            if active.completion.is_none() {
                let now = self.began.elapsed();
                if matches!(active.timeout_drain, TimeoutDrain::Eligible)
                    && let Some((action, nonce)) = self.ledger.unanswered_at_timeout(now)
                {
                    match active.step {
                        Step::Select if active.sent => self.input.drain_selection(nonce),
                        Step::Frame if active.sent => self.input.drain_frame(action, nonce),
                        // A partial upload must finish even after timeout.
                        // Arm cleanup only once both commands reach the wire.
                        Step::Frame
                            if writer.graphics.is_started() && !writer.graphics.action_sent() =>
                        {
                            active.timeout_drain = TimeoutDrain::AfterWrite(action, nonce);
                        }
                        _ => {}
                    }
                }
                active.completion = self.ledger.expire(now);
            }
            if active.completion.is_some() && !active.sent && !writer.graphics.is_started() {
                if let output::Revocation::Cancelled { token, .. } =
                    writer.graphics.revoke(DIRECT_GENERATION)
                {
                    debug_assert_eq!(active.token, token);
                    let active = self.active.take().unwrap();
                    if let Some(ticket) = active.ticket
                        && let Some(image) = self.resource_mut(active.step)
                    {
                        let _ = image.cancel_unsent(ticket);
                    }
                    if self.disabled
                        && self.copy_drawn.is_none()
                        && matches!(active.step, Step::Remove | Step::OverlayRemove(_))
                        && committed.is_ground()
                        && committed.synchronized_update() == SynchronizedUpdate::Disabled
                    {
                        self.transition("removal_not_written", None);
                        self.quiet_delete_remaining(writer);
                        return;
                    }
                    if active.step == Step::Remove {
                        self.transition("removal_not_written", None);
                        self.image = None;
                        self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                    }
                    match active.step {
                        Step::Copy => {
                            self.copy_failed = true;
                            self.copy_staged = None;
                        }
                        Step::OverlayAllocate(id) | Step::OverlayPlace(id) => {
                            self.fail_overlay(id, OverlayFailure::Preparation);
                        }
                        Step::OverlayRemove(id) => {
                            if let Some(overlay) = &mut self.overlays[id.index()] {
                                overlay.failed = true;
                                overlay.image = None;
                                overlay.area = None;
                                overlay.withdraw = false;
                                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                            }
                        }
                        Step::ClearCopy => {
                            self.copy_drawn = None;
                            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                        }
                        _ => self.unavailable(),
                    }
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
        if self.available_nonce(false).is_none() && (self.trust.is_valid() || self.has_cleanup()) {
            if !self.disabled {
                self.unavailable();
            }
            if self.has_cleanup()
                && committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                self.copy_drawn = None;
                self.quiet_delete_remaining(writer);
                return;
            }
        }
        if !self.disabled {
            self.load();
        }
        if (!self.disabled && !self.candidates.is_empty()) || writer.graphics.has_pending() {
            return;
        }
        let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES)
            .expect("nonzero writer limit")
            .with_barrier_reserve(*DIRECT_BARRIER_BYTES);
        let probe = HeaderCheckedPng::new(PROBE_PNG).expect("bundled probe");
        if (self.disabled || self.withdrawn || self.copy_failed)
            && let Some(draw) = &self.copy_drawn
        {
            let clear = self
                .trust
                .copy_cursor()
                .map(|anchor| draw.bytes(anchor, true));
            if let Some(clear) = clear
                && self.start_copy(writer, &encoder, probe, clear, Step::ClearCopy)
            {
                return;
            }
            self.copy_drawn = None;
            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        }
        for id in OverlayId::ALL {
            if (self.disabled
                || self.overlays[id.index()]
                    .as_ref()
                    .is_some_and(|overlay| overlay.failed || overlay.withdraw))
                && self.remove_overlay(id, writer, committed, &encoder, probe)
            {
                return;
            }
        }
        if self.waiting_for_overlays != 0 {
            let waiting = std::mem::take(&mut self.waiting_for_overlays);
            if !self.hold_application() {
                self.batch.admit(waiting);
                self.summary.preserved_output_batches += 1;
            }
            return;
        }
        if self.disabled || self.withdrawn {
            if self.image.is_some() && !self.removal_attempted {
                self.removal_attempted = true;
                let prepared = self.next_nonce().and_then(|nonce| {
                    let image = self.image.as_mut()?;
                    let (ticket, request) = image.stage_delete(&encoder).ok()?.into_request();
                    Some((
                        ticket,
                        request.with_barrier(&encoder, nonce, probe).ok()?,
                        nonce,
                    ))
                });
                if let Some((ticket, request, nonce)) = prepared
                    && committed.is_ground()
                    && committed.synchronized_update() == SynchronizedUpdate::Disabled
                    && self.start(writer, Step::Remove, request, Some(ticket), nonce)
                {
                    return;
                }
                self.transition("removal_not_submitted", None);
                self.record(SessionDiagnostic::GraphicsCleanupUncertain);
                self.image = None;
                self.disabled = true;
            }
            if self.disabled || self.image.is_some() {
                return;
            }
        }
        if !empty {
            return;
        }
        if !self.hero_failed
            && self.image.is_none()
            && self.metadata.is_some()
            && matches!(self.load, Load::Done)
            && let Ok(authority) = self.authority(committed)
            && authority.placement.is_none()
            && self.last_tier_region != Some(authority.region)
        {
            self.last_tier_region = Some(authority.region);
            self.summary.candidate_observed = true;
            if let Some(spec) = self.select_tier(authority.region) {
                self.art_dimensions = None;
                self.frame = None;
                self.request_frame(spec);
                self.load();
                self.transition("cache_tier_selected", None);
            } else {
                self.authority_transition("cache_tier_unavailable", None);
            }
            return;
        }
        let hero = (!self.hero_failed)
            .then(|| self.observe_authority(committed))
            .flatten();
        let Some((placement, anchor)) = hero else {
            self.tick_header(writer, committed, &encoder, probe);
            if committed.is_ground()
                && committed.synchronized_update() == SynchronizedUpdate::Disabled
            {
                self.startup.candidate_absent();
            }
            return;
        };
        if self.image.is_none()
            && !self.summary.placement_acknowledged
            && self.startup.pending(
                super::Instant::now(),
                placement,
                self.animation
                    .as_ref()
                    .map(|animation| animation.interval(Phase::Intro)),
            )
        {
            return;
        }
        if self.withdrawn {
            // Finish an outstanding asset read before reusing the one-request
            // worker. A paused animation reloads its current logical sample.
            if !matches!(self.load, Load::Done) {
                return;
            }
            if let Some(animation) = &mut self.animation {
                let now = self.began.elapsed();
                let Some((wanted, _, _)) = animation.sample(now) else {
                    self.unavailable();
                    return;
                };
                let Some(spec) = animation.frame(wanted) else {
                    self.unavailable();
                    return;
                };
                if animation
                    .playback
                    .resume(PauseReason::TargetAbsent, now)
                    .is_err()
                {
                    self.unavailable();
                    return;
                }
                let loaded = self.frame.is_some() && animation.requested == Some(wanted);
                animation.requested = Some(wanted);
                animation.current = None;
                animation.ready = None;
                animation.selected_at = None;
                if !loaded {
                    self.frame = None;
                    self.request_frame(spec);
                    self.load();
                }
            }
            self.withdrawn = false;
            self.removal_attempted = false;
            self.ever_placed = false;
        }
        if self.image.is_none() && self.frame.is_none() {
            return;
        }
        let step = if self.ever_placed {
            if self.tick_copy(writer, committed, &encoder, probe)
                || self.tick_header(writer, committed, &encoder, probe)
            {
                return;
            }
            let Some(step) = self.next_animation_step() else {
                return;
            };
            step
        } else if self.image.is_some() {
            Step::Place
        } else if self.supported {
            Step::Allocate
        } else {
            Step::Probe
        };
        let Some(nonce) = self.available_nonce(true) else {
            self.unavailable();
            return;
        };
        self.nonce = nonce.get();
        let result = if let Some(image) = &mut self.image {
            let prepared = match step {
                Step::Place => image.stage_owned_place(
                    &encoder,
                    (placement.footprint.row, placement.footprint.column),
                    (anchor.row, anchor.column),
                    placement.scale,
                ),
                Step::Frame => {
                    let frame = self.frame.take().expect("frame step requires loaded data");
                    match self
                        .direct_files
                        .then(|| direct_file_frame(&frame))
                        .flatten()
                    {
                        Some(file) => HeaderCheckedPng::new(frame.header())
                            .and_then(|png| image.stage_file_frame(&encoder, png, file)),
                        None => HeaderCheckedPng::new(frame.bytes())
                            .and_then(|png| image.stage_frame(&encoder, png)),
                    }
                }
                Step::Select => image.stage_select(&encoder),
                _ => unreachable!("owned image only places, updates or selects"),
            };
            prepared.and_then(|prepared| {
                let (ticket, request) = prepared.into_request();
                match request.with_barrier(&encoder, nonce, probe) {
                    Ok(request) => Ok((step, request, Some(ticket))),
                    Err(error) => {
                        let _ = image.cancel_unsent(ticket);
                        Err(error)
                    }
                }
            })
        } else if self.supported {
            let frame = self.frame.as_ref().unwrap();
            // Allocation replies echo I, while queries only echo i. Give
            // each upload a fresh number so a late reply cannot match it.
            let number = NonZeroU32::new(nonce.get()).unwrap();
            let allocation = match self
                .direct_files
                .then(|| direct_file_frame(frame))
                .flatten()
            {
                Some(file) => encoder.allocate_file(number, file),
                None => HeaderCheckedPng::new(frame.bytes())
                    .and_then(|png| encoder.allocate(number, png)),
            };
            allocation.and_then(|request| {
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
        if let Ok((step, request, ticket)) = result {
            if self.start(writer, step, request, ticket, nonce) {
                if step == Step::Place {
                    self.placed_region = Some(placement.footprint);
                }
                return;
            }
            if let (Some(ticket), Some(image)) = (ticket, &mut self.image) {
                let _ = image.cancel_unsent(ticket);
            }
        }
        self.unavailable();
    }

    pub(super) fn deadline(&self) -> Option<super::Instant> {
        [
            self.ledger.deadline().filter(|_| !self.batch.active()),
            self.input.deadline(),
        ]
        .into_iter()
        .flatten()
        .map(|deadline| self.began + deadline)
        .chain(
            self.asset_retry
                .filter(|_| !self.disabled && self.active.is_none()),
        )
        .chain(self.startup.wake)
        .chain(self.sample_wake)
        .chain(self.copy_wake)
        .chain(self.overlay_wake)
        .chain(self.tmux.as_ref().and_then(tmux::Surface::deadline))
        .chain(
            ((self.disabled || self.withdrawn)
                && !self.batch.active()
                && self.image.is_some()
                && self.active.is_none()
                && !self.removal_attempted)
                .then(super::Instant::now),
        )
        .min()
    }

    pub(super) fn release_input(
        &mut self,
        queue: &mut super::VecDeque<u8>,
        writer: &mut TerminalWriter,
    ) {
        if self.input.buffered_bytes() != 0 {
            self.route_input(&[], queue, writer, self.began.elapsed());
        }
    }

    fn route_input(
        &mut self,
        bytes: &[u8],
        queue: &mut super::VecDeque<u8>,
        writer: &TerminalWriter,
        now: super::Duration,
    ) {
        // A poll can wake across the deadline before tick retires the
        // request. Never reclaim an ACK that might already have passed.
        if !bytes.is_empty()
            && let Some(active) = &mut self.active
            && matches!(active.step, Step::Frame | Step::Select)
            && (active.sent || writer.graphics.action_sent())
        {
            if matches!(active.timeout_drain, TimeoutDrain::AfterWrite(..)) {
                active.timeout_drain = TimeoutDrain::Invalidated;
            }
            if self.ledger.deadline().is_some_and(|end| now >= end) {
                self.ledger.invalidate_evidence();
            }
        }
        let inspect = match (self.ledger.live_nonce(now), &self.active) {
            (Some(nonce), Some(active)) if active.sent => Inspection::Barrier(nonce),
            (Some(nonce), Some(_)) if writer.graphics.action_sent() => Inspection::Action(nonce),
            (Some(nonce), Some(_)) => self.input.before_write(nonce),
            // Only the immediately following, wholly unsent delete can be
            // replaced by quiet cleanup. The old frame still needs both ACKs.
            (None, None) => match self.quiet_cleanup {
                QuietCleanup::Queued => self.input.quiet_frame(self.nonce),
                QuietCleanup::WrittenUntil(end) if now < end => self.input.quiet_frame(self.nonce),
                _ => Inspection::Off,
            },
            _ => Inspection::Off,
        };
        let (ledger, active) = (&mut self.ledger, &mut self.active);
        let queries = self.trust.application_queries();
        let used = self.input.advance_scoped(
            bytes,
            now,
            inspect,
            |result| match result {
                Ok(reply) => match ledger
                    .observe_scoped(reply, now, |id| queries.is_none_or(|ids| ids.contains(&id)))
                {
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
        debug_assert_eq!(used, bytes.len());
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

    pub(super) fn can_read(&self, queue: &super::VecDeque<u8>, exited: bool) -> bool {
        // tmux cleanup is reply-free. Only a dedicated direct terminal can
        // still owe us a reply, and only after its request reached the wire.
        (!exited
            || self.tmux.is_none()
                && self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.sent && a.completion.is_none()))
            && queue.len() + self.input.buffered_bytes() < CAPACITY
    }

    pub(super) fn read_input(
        &mut self,
        fd: super::RawFd,
        queue: &mut super::VecDeque<u8>,
        writer: &mut TerminalWriter,
        exited: bool,
    ) -> super::io::Result<bool> {
        let mut bytes = [0; CHUNK];
        let count = CHUNK.min(CAPACITY - queue.len() - self.input.buffered_bytes());
        if count == 0 {
            return Ok(false);
        }
        let read = if exited {
            read_reply_chunk(fd, &mut bytes[..count])
        } else {
            super::raw_read(fd, &mut bytes[..count])
        };
        match read {
            Ok(0) => {
                self.input.flush(|bytes| queue.extend(bytes));
                self.revoke(writer, RevokeReason::InputClosed);
                Ok(true)
            }
            Ok(n) => {
                if !self.disabled
                    && let Some(surface) = &mut self.tmux
                {
                    surface.hint_input(&bytes[..n]);
                }
                self.route_input(&bytes[..n], queue, writer, self.began.elapsed());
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

    pub(super) fn finish_session(
        mut self,
        child_succeeded: bool,
    ) -> (Vec<SessionDiagnostic>, OwnedSummary) {
        let split = self
            .diagnostics
            .contains(&SessionDiagnostic::TmuxSplitUnverified);
        if !split
            && self
                .tmux
                .as_ref()
                .is_some_and(tmux::Surface::reentry_unverified)
        {
            self.record(SessionDiagnostic::TmuxReentryUnverified);
        } else if !split
            && self.ever_placed
            && !self
                .diagnostics
                .contains(&SessionDiagnostic::TmuxWidthsChanged)
            && self.tmux.as_ref().is_some_and(tmux::Surface::route_lost)
            && !self
                .diagnostics
                .contains(&SessionDiagnostic::TmuxReentryUnverified)
        {
            self.summary.tmux_route_lost = true;
            self.transition("unavailable", Some("tmux_route_lost"));
            self.record(SessionDiagnostic::GraphicsUnavailable);
        }
        if self.has_cleanup()
            || self
                .tmux
                .as_ref()
                .is_some_and(tmux::Surface::cleanup_unproven)
        {
            self.record(SessionDiagnostic::GraphicsCleanupUncertain);
        }
        if self.diagnostics.is_empty()
            && (child_succeeded || self.summary.candidate_observed)
            && self.summary.tmux_badge_placements_submitted == 0
            && self.summary.tmux_title_placements_submitted == 0
            && !self.ever_placed
            && self.summary.badge_placements_acknowledged == 0
            && self.summary.title_placements_acknowledged == 0
        {
            // The child may exit before theme selection or recognition completes.
            // Missing evidence at exit does not establish a cache or transport error.
            let detail = if !self.summary.metadata_loaded {
                "session_ended_before_metadata"
            } else if !self.summary.candidate_observed {
                "no_candidate_observed"
            } else {
                "no_placement_at_exit"
            };
            self.transition("unavailable", Some(detail));
            self.record(SessionDiagnostic::GraphicsUnavailable);
        }
        self.summary.elapsed_ms = self.elapsed_ms();
        (self.diagnostics, self.summary)
    }
}

fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::QueryOnly => "query_only",
        Outcome::PositiveAction => "positive_action",
        Outcome::BarrierOnly => "barrier_only",
        Outcome::MissingAck => "missing_ack",
        Outcome::Rejected => "rejected",
        Outcome::DuplicateAction => "duplicate_action",
        Outcome::UnexpectedReply => "unexpected_reply",
        Outcome::TimedOut => "timed_out",
        Outcome::Cancelled => "cancelled",
    }
}

fn region_contains(outer: CellRegion, inner: CellRegion) -> bool {
    inner.row >= outer.row
        && inner.column >= outer.column
        && u32::from(inner.row) + u32::from(inner.height)
            <= u32::from(outer.row) + u32::from(outer.height)
        && u32::from(inner.column) + u32::from(inner.width)
            <= u32::from(outer.column) + u32::from(outer.width)
}

/// Pace selection from acknowledged display mutations. Upload duration is
/// independent, so a quick upload after a slow one cannot bunch selections.
fn select_due(
    selected_at: Option<super::Instant>,
    interval: super::Duration,
    now: super::Instant,
) -> Option<super::Instant> {
    selected_at
        .map(|last| last + interval)
        .filter(|due| now < *due)
}

#[cfg(test)]
mod properties;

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
    fn request_keeps_inline_bytes_after_file_refusal_or_for_unusable_paths() {
        use crate::assets::manifest::Manifest;
        use std::path::Path;

        let mut owned = properties::idle_owner();
        for path in [Some("/frames.bin"), Some("relative"), None] {
            let manifest = Manifest::parse(include_bytes!(
                "../../../../tests/fixtures/assets/valid.json"
            ))
            .unwrap();
            let spec = manifest.frame(0).unwrap();
            owned.metadata = Some(Metadata::from_test_manifest(
                manifest,
                path.map(|p| Path::new(p).into()),
            ));
            for enabled in [true, false] {
                owned.direct_files = enabled;
                owned.request_frame(SourceFrame { source: 0, spec });
                let Load::Submit(AssetRequest::Frame(request)) = owned.load else {
                    panic!()
                };
                assert_eq!(
                    matches!(request.verification, FrameVerification::PreferFile),
                    enabled && path == Some("/frames.bin")
                );
            }
        }
    }

    #[test]
    fn raster_admission_matches_every_frame_for_each_route_and_reserve() {
        use crate::assets::manifest::Manifest;
        use std::path::Path;

        let mut manifest: Manifest = serde_json::from_slice(include_bytes!(
            "../../../../tests/fixtures/assets/valid.json"
        ))
        .unwrap();
        let mut offset = 0;
        manifest.blobs = [32, 33, 3072, 3073, 750_000, 800_000, 4_194_304]
            .into_iter()
            .map(|length| {
                let mut blob = manifest.blobs[0].clone();
                blob.offset = offset;
                blob.length = length;
                offset += length;
                blob
            })
            .collect();
        manifest.pack.bytes = offset;
        let clip = &mut manifest.clips[0];
        clip.durations_us = vec![1; 5];
        clip.variants = [[3, 2, 0, 4, 3], [1, 3, 2, 1, 2], [2, 6, 3, 5, 4], [4; 5]]
            .into_iter()
            .enumerate()
            .map(|(i, indices)| {
                let mut variant = clip.variants[0].clone();
                variant.id = format!("v{i}");
                variant.frame_blob_indices = indices.to_vec();
                variant
            })
            .collect();
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let asset = Metadata::from_test_manifest(Manifest::parse(&bytes).unwrap(), None);
        let mut checked = 0;
        for variant in &manifest.clips[0].variants {
            let raster = asset.manifest().raster("main", &variant.id).unwrap();
            for transport in [Transport::Direct, Transport::Tmux] {
                for path in [None, Some(Path::new("/pack")), Some(Path::new("relative"))] {
                    for reserve in [0, 8192, 65536, 1044400, usize::MAX] {
                        let fits = |indices| raster_fits(&asset, indices, transport, reserve, path);
                        assert_eq!(
                            fits(raster.length_samples),
                            fits(&variant.frame_blob_indices)
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 120);
    }

    #[test]
    fn theme_worker_uses_first_eligible_candidate_and_reports_empty_selection() {
        use sha2::{Digest, Sha256};

        let (fixture, _worker, _frame) = cached_frame();
        let manifest = include_bytes!("../../../../tests/fixtures/assets/valid.json");
        let id = ArtifactId::parse(&format!("{:x}", Sha256::digest(manifest))).unwrap();
        for (order, expected) in [
            (&["reject", "first", "second"][..], Some("first")),
            (&["second", "first", "reject"][..], Some("second")),
            (&["reject", "missing"][..], None),
            (&[][..], None),
        ] {
            let theme = |name| OwnedThemeCandidate {
                name,
                theme: OwnedTheme {
                    cache: fixture.0.clone(),
                    source: AssetSource::Artifact(if name == "missing" {
                        ArtifactId::parse(&"e".repeat(64)).unwrap()
                    } else {
                        id.clone()
                    }),
                    media: OwnedMedia::Static { clip: name.into() },
                    copy: None,
                    badge: None,
                    title: None,
                    variants: Vec::new(),
                    hero_sizing: OwnedHeroSizing::Native {
                        allow_integer_upscale: false,
                    },
                    locate: Box::new(|_| Err("no_test_target")),
                },
                validate: if name == "reject" {
                    |_| false
                } else {
                    |_| true
                },
            };
            let mut owned = Owned::with_worker(
                OwnedThemeChoice::Random(order.iter().copied().map(theme).collect()),
                Winsize {
                    ws_row: 24,
                    ws_col: 80,
                    ws_xpixel: 800,
                    ws_ypixel: 480,
                },
                Some((10, 20)),
                0x5000_0010,
                Arc::new(super::super::Poller::new().unwrap()),
                false,
            );
            assert!(owned.summary.selected_theme.is_none());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !matches!(owned.load, Load::Done) {
                assert!(std::time::Instant::now() < deadline);
                owned.load();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(owned.summary.selected_theme, expected);
            if let Some(expected) = expected {
                assert!(matches!(
                    owned.media,
                    OwnedMedia::Static { clip } if clip == expected
                ));
                assert!(!owned.disabled);
                assert!(owned.metadata.is_some());
            } else {
                assert!(owned.disabled);
                assert_eq!(owned.diagnostics, [SessionDiagnostic::NoEligibleTheme]);
            }
        }
    }

    #[test]
    fn owned_writer_places_after_correlated_replies_and_cleans_before_replacement_output() {
        verify_cleanup(false, false);
    }

    #[test]
    fn owned_writer_holds_replacement_while_allocation_is_in_flight() {
        verify_cleanup(true, false);
    }

    #[test]
    fn selection_spacing_is_measured_after_ack_even_when_next_upload_is_quick() {
        use std::time::{Duration, Instant};

        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let interval = Duration::from_millis(16);
        // The first upload took 40ms; the next one takes just 2ms.
        let first_select_ack = Some(at(40));
        assert_eq!(select_due(first_select_ack, interval, at(42)), Some(at(56)));
        assert_eq!(select_due(first_select_ack, interval, at(56)), None);
        // A delayed select ACK moves the next safe boundary forward.
        assert_eq!(select_due(Some(at(61)), interval, at(65)), Some(at(77)));
    }

    #[test]
    fn native_position_accounts_for_fractional_cells_and_checks_fit() {
        let region = CellRegion {
            row: 3,
            column: 8,
            width: 6,
            height: 5,
        };
        let position = |dimensions, cell| {
            placement(region, dimensions, cell, false)
                .map(|p| (p.footprint.row, p.footprint.column))
        };
        assert_eq!(position((21, 21), (10, 10)), Some((4, 9)));
        assert_eq!(position((60, 50), (10, 10)), Some((3, 8)));
        assert_eq!(position((61, 50), (10, 10)), None);
        assert_eq!(position((60, 51), (10, 10)), None);
        assert_eq!(position((60, 50), (0, 10)), None);
    }

    #[test]
    fn integer_upscale_uses_one_axis_and_admits_the_full_footprint() {
        let region = CellRegion {
            row: 4,
            column: 1,
            width: 270,
            height: 48,
        };
        let dimensions = (640, 576);
        let measured = (14, 32);
        let plan = placement(region, dimensions, measured, true).unwrap();
        assert_eq!(plan.scale, PlacementScale::Rows(36));
        assert_eq!(
            plan.footprint,
            CellRegion {
                row: 10,
                column: 90,
                width: 92,
                height: 36,
            }
        );
        let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES).unwrap();
        let mut image = Image::from_uploaded(
            ImageId::new(7).unwrap(),
            PlacementId::new(8).unwrap(),
            PixelSize::new(640, 576).unwrap(),
            ImageKind::Static,
        );
        let place = image
            .stage_owned_place(&encoder, (10, 90), (58, 2), plan.scale)
            .unwrap();
        assert_eq!(
            place.transaction().bytes(),
            b"\x1b[11;91H\x1b_Ga=p,i=7,p=8,C=1,q=0,r=36\x1b\\\x1b[59;3H"
        );

        let shorter = CellRegion {
            height: 35,
            ..region
        };
        let native = placement(shorter, dimensions, measured, true).unwrap();
        assert_eq!(native.scale, PlacementScale::Native);
        assert_eq!((native.footprint.width, native.footprint.height), (46, 18));
        let width_aligned = placement(region, dimensions, (16, 30), true).unwrap();
        assert_eq!(width_aligned.scale, PlacementScale::Columns(80));
        let unaligned = placement(region, dimensions, (14, 30), true).unwrap();
        assert_eq!(unaligned.scale, PlacementScale::Native);
    }

    #[test]
    fn authority_memo_reuses_proof_only_for_unchanged_committed_state() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static LOCATIONS: AtomicUsize = AtomicUsize::new(0);

        let (fixture, worker, _frame) = cached_frame();
        let mut owned = Owned::new(
            OwnedTheme {
                cache: fixture.0.clone(),
                source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                copy: None,
                badge: None,
                title: None,
                media: OwnedMedia::Static {
                    clip: "unused".into(),
                },
                variants: vec!["unused".into()],
                hero_sizing: OwnedHeroSizing::Native {
                    allow_integer_upscale: false,
                },
                locate: Box::new(|_| {
                    LOCATIONS.fetch_add(1, Ordering::Relaxed);
                    Ok(OwnedTargets {
                        decoration: Some(CellRegion {
                            row: 4,
                            column: 3,
                            width: 4,
                            height: 3,
                        }),
                        badge: None,
                        title: None,
                    })
                }),
            },
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            Some((10, 20)),
            0x5000_0010,
            Arc::new(super::super::Poller::new().unwrap()),
        );
        owned.worker = Some(worker);
        let mut committed = TerminalObservation::new(24, 80);
        let advance = |bytes: &[u8], committed: &mut TerminalObservation, owned: &mut Owned| {
            committed.advance_with_clock(bytes, || super::super::Duration::ZERO);
            owned.committed(bytes);
        };
        advance(
            b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H",
            &mut committed,
            &mut owned,
        );
        assert!(owned.authority(&committed).unwrap().placement.is_none());
        assert!(owned.authority(&committed).unwrap().placement.is_none());
        assert_eq!(LOCATIONS.load(Ordering::Relaxed), 1);

        owned.art_dimensions = Some((10, 20));
        let proof = owned.authority(&committed).unwrap();
        assert!(proof.placement.is_some());
        assert_eq!(proof.anchor.unwrap(), Anchor { row: 2, column: 4 });
        assert_eq!(LOCATIONS.load(Ordering::Relaxed), 1);

        advance(b"\x1b[3;6H", &mut committed, &mut owned);
        let proof = owned.authority(&committed).unwrap();
        assert_eq!(proof.anchor.unwrap(), Anchor { row: 2, column: 5 });
        assert_eq!(LOCATIONS.load(Ordering::Relaxed), 2);

        committed.resize(24, 79);
        assert!(owned.authority(&committed).unwrap().anchor.is_none());
        assert_eq!(LOCATIONS.load(Ordering::Relaxed), 3);

        owned.revoke(&mut TerminalWriter::default(), RevokeReason::ResizeSignal);
        assert!(owned.cached_authority.get().is_none());
    }

    #[test]
    fn overlay_overlap_removes_only_the_affected_target() {
        verify_overlay_overlap(true);
    }

    #[test]
    fn direct_header_bootstraps_and_withdraws_without_hero() {
        verify_overlay_overlap(false);
    }

    fn wait_for_asset(owned: &mut Owned) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !matches!(owned.load, Load::Done) {
            assert!(!owned.disabled && std::time::Instant::now() < deadline);
            owned.load();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn verify_overlay_overlap(with_hero: bool) {
        let rows = if with_hero { 24 } else { 25 };
        let (fixture, worker, _) = cached_frame();
        let badge_area = CellRegion {
            row: 1,
            column: 1,
            width: 2,
            height: 1,
        };
        let title_area = CellRegion {
            row: 1,
            column: 6,
            width: 12,
            height: 1,
        };
        let hero_area = CellRegion {
            row: 5,
            column: 4,
            width: 1,
            height: 1,
        };
        let mut owned = Owned::new(
            OwnedTheme {
                cache: fixture.0.clone(),
                source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                copy: None,
                title: Some(OwnedOverlay {
                    clip: "title".into(),
                    title_columns: Some(13),
                    native_title: None,
                }),
                badge: Some(OwnedOverlay {
                    title_columns: None,
                    native_title: None,
                    clip: "badge".into(),
                }),
                media: OwnedMedia::Static {
                    clip: "unused".into(),
                },
                variants: vec!["unused".into()],
                hero_sizing: OwnedHeroSizing::Native {
                    allow_integer_upscale: false,
                },
                locate: Box::new(|view| {
                    Ok(OwnedTargets {
                        decoration: (view.rows() == 24).then_some(CellRegion {
                            row: 4,
                            column: 3,
                            width: 4,
                            height: 3,
                        }),
                        badge: view.plain_blank(1, 1).then_some(CellRegion {
                            row: 1,
                            column: 1,
                            width: 2,
                            height: 1,
                        }),
                        title: Some(CellRegion {
                            row: 1,
                            column: 6,
                            width: 12,
                            height: 1,
                        }),
                    })
                }),
            },
            Winsize {
                ws_row: rows,
                ws_col: 80,
                ws_xpixel: 800,
                ws_ypixel: 480,
            },
            Some((10, 20)),
            0x5000_0010,
            Arc::new(super::super::Poller::new().unwrap()),
        );
        owned.worker = Some(worker);
        owned.load = Load::Done;
        owned.placed_region = with_hero.then_some(hero_area);
        let initial = b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H";
        let batch = b"\x1b[2;2Hx\x1b[3;5H";
        let mut committed = TerminalObservation::new(rows, 80);
        let mut received = TerminalObservation::new(rows, 80);
        committed.advance_unlimited(initial);
        received.advance_unlimited(initial);
        owned.committed(initial);
        let mut writer = TerminalWriter::default();
        let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES).unwrap();
        let probe = HeaderCheckedPng::new(PROBE_PNG).unwrap();
        if !with_hero {
            // The shared fixture has already used tags 1 and 2.
            owned.asset_sequence = 3;
            owned.load = Load::Submit(AssetRequest::Open {
                tag: RequestTag {
                    sequence: 3,
                    ..ASSET_TAG
                },
                source: 0,
            });
            wait_for_asset(&mut owned);
            assert!(owned.metadata.is_some());
            assert!(owned.authority(&committed).is_err());
            // Switching rasters on the same layer must advance its worker tag.
            for selected in [0, 1] {
                owned.request_overlay(
                    OverlayId::Badge,
                    selected,
                    crate::assets::worker::FrameVerification::OpaqueOverlay,
                );
                wait_for_asset(&mut owned);
                assert!(owned.overlays[0].as_ref().unwrap().frame.is_some());
            }
            owned.tick(&mut writer, &committed, true);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Probe);
            assert!(matches!(
                owned.admission(&committed),
                GraphicsAdmission::Open
            ));
            owned.cancel_pending_draw(&mut writer);
            assert!(owned.active.is_none());
        }
        let badge = owned.overlays[OverlayId::Badge.index()].as_mut().unwrap();
        badge.area = Some(badge_area);
        badge.image = Some(Image::from_uploaded(
            ImageId::new(17).unwrap(),
            PlacementId::new(2).unwrap(),
            PixelSize::new(16, 16).unwrap(),
            ImageKind::Static,
        ));
        let target = owned
            .direct_overlay_target(OverlayId::Title, &committed)
            .unwrap();
        assert!(!owned.tick_overlay(
            OverlayId::Title,
            &mut writer,
            &committed,
            &encoder,
            probe,
            target,
        ));
        assert!(
            owned
                .diagnostics
                .contains(&SessionDiagnostic::TitleDoesNotFit)
        );
        let title = owned.overlays[OverlayId::Title.index()].as_mut().unwrap();
        title.config.title_columns = Some(12);
        title.area = Some(title_area);
        title.image = Some(Image::from_uploaded(
            ImageId::new(18).unwrap(),
            PlacementId::new(2).unwrap(),
            PixelSize::new(168, 32).unwrap(),
            ImageKind::Static,
        ));

        received.advance_unlimited(batch);
        owned.app_bytes(batch, &received, &mut writer);
        assert!(owned.hold_application());
        assert!(!owned.withdrawn);
        assert_eq!(owned.batch.remaining(), 0);
        owned.tick(&mut writer, &committed, false);
        assert_eq!(
            owned.active.as_ref().unwrap().step,
            Step::OverlayRemove(OverlayId::Badge)
        );
        let output::Outcome::Sent(operation) = writer.graphics.write_once(
            |bytes| {
                assert!(bytes.starts_with(b"\x1b_Ga=d,d=I,i=17,"));
                Ok(bytes.len())
            },
            |_| {},
        ) else {
            panic!("expected serialized badge removal");
        };
        owned.written(operation);
        assert!(owned.hold_application());

        owned.ledger.cancel(operation.token);
        owned.active.as_mut().unwrap().completion = Some(Completion {
            token: operation.token,
            outcome: Outcome::BarrierOnly,
            assigned: None,
        });
        owned.tick(&mut writer, &committed, false);
        assert!(
            owned.overlays[OverlayId::Badge.index()]
                .as_ref()
                .unwrap()
                .image
                .is_none()
        );
        assert_eq!(
            owned.overlays[OverlayId::Title.index()]
                .as_ref()
                .unwrap()
                .area,
            Some(title_area)
        );
        assert_eq!(owned.placed_region, with_hero.then_some(hero_area));
        assert!(!owned.hold_application());
        assert_eq!(owned.batch.remaining(), batch.len());

        if with_hero {
            committed.advance_unlimited(batch);
            owned.committed(batch);
            owned.image = Some(Image::from_uploaded(
                ImageId::new(19).unwrap(),
                PlacementId::new(2).unwrap(),
                PixelSize::new(10, 20).unwrap(),
                ImageKind::Static,
            ));
            let hero_overlap = b"\x1b[6;5Hcontent\x1b[3;5H";
            received.advance_unlimited(hero_overlap);
            owned.app_bytes(hero_overlap, &received, &mut writer);
            assert!(owned.hold_application());
            assert!(owned.withdrawn);
            owned.tick(&mut writer, &committed, false);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
            let title = owned.overlays[OverlayId::Title.index()].as_ref().unwrap();
            assert_eq!(title.area, Some(title_area));
            assert!(!title.withdraw);
        } else {
            // Inject a stale request. The worker rejects only the badge.
            owned.asset_sequence -= 1;
            owned.request_overlay(
                OverlayId::Badge,
                0,
                crate::assets::worker::FrameVerification::OpaqueOverlay,
            );
            wait_for_asset(&mut owned);
            assert!(owned.overlays[0].as_ref().unwrap().failed);
            assert!(!owned.overlays[1].as_ref().unwrap().failed);
            assert!(!owned.disabled);
            assert!(
                owned
                    .diagnostics
                    .contains(&SessionDiagnostic::OverlayUnavailable)
            );
        }
    }

    #[test]
    fn coordinate_bound_copy_revocation_tracks_only_known_footprints() {
        use super::super::owned_copy::{OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan};

        let area = CellRegion {
            row: 4,
            column: 3,
            width: 10,
            height: 1,
        };
        let draw = || {
            Draw::sample(
                OwnedCopyFrame {
                    lines: vec![OwnedCopyLine {
                        row: area.row,
                        column: area.column,
                        spans: vec![OwnedCopySpan {
                            text: "copy".into(),
                            foreground: [255; 3],
                            bold: false,
                        }],
                    }],
                    next_change_us: None,
                },
                area,
                80,
            )
            .unwrap()
        };
        for (step, started, geometry_lost) in [
            (Step::Copy, false, true),
            (Step::Copy, true, true),
            (Step::ClearCopy, false, true),
            (Step::ClearCopy, true, true),
            (Step::Copy, true, false),
        ] {
            let (fixture, worker, _) = cached_frame();
            let mut owned = Owned::new(
                OwnedTheme {
                    cache: fixture.0.clone(),
                    source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                    copy: None,
                    badge: None,
                    title: None,
                    media: OwnedMedia::Static {
                        clip: "unused".into(),
                    },
                    variants: vec!["unused".into()],
                    hero_sizing: OwnedHeroSizing::Native {
                        allow_integer_upscale: false,
                    },
                    locate: Box::new(|_| Err("no target")),
                },
                Winsize {
                    ws_row: 24,
                    ws_col: 80,
                    ws_xpixel: 800,
                    ws_ypixel: 480,
                },
                Some((10, 20)),
                0x5000_0010,
                Arc::new(super::super::Poller::new().unwrap()),
            );
            owned.worker = Some(worker);
            owned.copy_drawn = geometry_lost.then(&draw);
            owned.copy_staged = Some(draw());
            owned.disabled = geometry_lost;
            let initial = b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5HQ\x1b[3;5H";
            let mut committed = TerminalObservation::new(24, 80);
            committed.advance_unlimited(initial);
            owned.committed(initial);
            let mut writer = TerminalWriter::default();
            let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES).unwrap();
            let probe = HeaderCheckedPng::new(PROBE_PNG).unwrap();
            let grid = draw().bytes(owned.trust.copy_cursor().unwrap(), step == Step::ClearCopy);
            assert!(owned.start_copy(&mut writer, &encoder, probe, grid.clone(), step));
            let fence = encoder
                .query(ImageId::new(owned.nonce).unwrap(), probe)
                .unwrap();
            if started {
                assert!(matches!(
                    writer.graphics.write_once(|_| Ok(1), |_| {}),
                    output::Outcome::Pending
                ));
            }
            if geometry_lost {
                owned.revoke(&mut writer, RevokeReason::ResizeSignal);
                assert!(owned.copy_drawn.is_none() && owned.copy_staged.is_none());
                assert!(
                    owned
                        .diagnostics
                        .contains(&SessionDiagnostic::GraphicsCleanupUncertain)
                );
            } else {
                owned.revoke(&mut writer, RevokeReason::ApplicationOutput);
                assert!(owned.copy_drawn.is_none() && owned.copy_staged.is_some());
            }
            assert_eq!(writer.graphics.has_pending(), started);
            assert_eq!(owned.active.is_some(), started);
            if started {
                let output::Outcome::Sent(operation) = writer.graphics.write_once(
                    |bytes| {
                        let tail = bytes.strip_suffix(fence.transaction().bytes()).unwrap();
                        if geometry_lost {
                            assert!(tail.ends_with(b"\x1b[?2026l"));
                            assert!(!tail.contains(&b'H') && !tail.contains(&b'X'));
                            assert!(!tail.contains(&b'Q') && !tail.contains(&b'c'));
                        } else {
                            assert_eq!(tail, &grid[1..]);
                        }
                        Ok(bytes.len())
                    },
                    |_| {},
                ) else {
                    panic!("started native envelope must finish")
                };
                assert!(operation.stale);
                owned.written(operation);
                assert_eq!(owned.copy_drawn.is_some(), !geometry_lost);
                if !geometry_lost {
                    let reply = format!("\x1b_Gi={};OK\x1b\\", owned.nonce);
                    let reply = crate::graphics::reply::Reply::parse(reply.as_bytes()).unwrap();
                    let Observation::Consumed {
                        completion: Some(completion),
                        ..
                    } = owned.ledger.observe(reply, owned.began.elapsed())
                    else {
                        panic!("expected the completed draw fence")
                    };
                    owned.active.as_mut().unwrap().completion = Some(completion);
                    owned.tick(&mut writer, &committed, false);
                    assert_eq!(owned.active.as_ref().unwrap().step, Step::ClearCopy);
                    assert!(owned.hold_application());
                    assert!(matches!(
                        writer.graphics.write_once(
                            |bytes| {
                                assert!(bytes.windows(4).any(|window| window == b"\x1b[4X"));
                                Ok(bytes.len())
                            },
                            |_| {}
                        ),
                        output::Outcome::Sent(_)
                    ));
                }
            }
        }
    }

    #[test]
    fn admitted_batch_revoke_cancels_unstarted_or_drains_started_boundary() {
        for started in [false, true] {
            let (fixture, worker, _frame) = cached_frame();
            let mut owned = Owned::new(
                OwnedTheme {
                    cache: fixture.0.clone(),
                    source: AssetSource::Artifact(ArtifactId::parse(&"a".repeat(64)).unwrap()),
                    copy: None,
                    badge: None,
                    title: None,
                    media: OwnedMedia::Static {
                        clip: "unused".into(),
                    },
                    variants: vec!["unused".into()],
                    hero_sizing: OwnedHeroSizing::Native {
                        allow_integer_upscale: false,
                    },
                    locate: Box::new(|_| {
                        Ok(OwnedTargets {
                            decoration: Some(CellRegion {
                                row: 4,
                                column: 3,
                                width: 4,
                                height: 3,
                            }),
                            badge: None,
                            title: None,
                        })
                    }),
                },
                Winsize {
                    ws_row: 24,
                    ws_col: 80,
                    ws_xpixel: 800,
                    ws_ypixel: 480,
                },
                Some((10, 20)),
                0x5000_0010,
                Arc::new(super::super::Poller::new().unwrap()),
            );
            owned.worker = Some(worker);
            owned.load = Load::Done;
            let initial = b"\x1b[?1049h\x1b[?2026l\x1b[2J\x1b[3;5H";
            let batch = b"\x1b[2;2Hx\x1b[3;5H";
            let mut received = TerminalObservation::new(24, 80);
            received.advance_unlimited(initial);
            owned.committed(initial);
            owned.placed_region = Some(CellRegion {
                row: 5,
                column: 4,
                width: 1,
                height: 1,
            });
            received.advance_unlimited(batch);
            let mut writer = TerminalWriter::default();
            // A ready-to-write native update has not changed the screen. The
            // application wins this race; the next copy samples a fresh anchor.
            let encoder = Encoder::new(Transport::Direct, output::MAX_TRANSACTION_BYTES).unwrap();
            let probe = HeaderCheckedPng::new(PROBE_PNG).unwrap();
            assert!(owned.start_copy(&mut writer, &encoder, probe, b"queued".to_vec(), Step::Copy));
            owned.app_bytes(batch, &received, &mut writer);
            assert!(owned.active.is_none());
            assert!(!writer.graphics.has_pending());
            assert_eq!(owned.summary.preserved_output_batches, 1);
            assert_eq!(owned.batch.remaining(), batch.len());
            assert!(!owned.can_read_application(true));
            if started {
                owned.committed(&batch[..2]);
            }
            owned.committed(&[]);
            owned.revoke(&mut writer, RevokeReason::ResizeSignal);
            assert!(owned.disabled);
            if started {
                assert_eq!(owned.batch.remaining(), batch.len() - 2);
                assert!(!owned.hold_application());
                assert!(matches!(
                    owned.admission(&received),
                    GraphicsAdmission::Closed
                ));
                owned.committed(&batch[2..]);
            }
            assert_eq!(owned.batch.remaining(), 0);
            assert!(!owned.batch.active());
        }
    }

    #[test]
    fn exit_without_placement_reports_observed_stage_only() {
        for (succeeded, loaded, candidate, expected) in [
            (true, false, false, Some("session_ended_before_metadata")),
            (true, true, false, Some("no_candidate_observed")),
            (false, true, true, Some("no_placement_at_exit")),
            (false, false, false, None),
            (false, true, false, None),
        ] {
            let mut owned = Owned::with_worker(
                OwnedThemeChoice::Random(Vec::new()),
                Winsize {
                    ws_row: 55,
                    ws_col: 93,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                },
                Some((10, 20)),
                0x5000_0010,
                Arc::new(super::super::Poller::new().unwrap()),
                false,
            );
            owned.summary.primary_screen_observed = true;
            owned.summary.metadata_loaded = loaded;
            owned.summary.candidate_observed = candidate;
            if loaded && !candidate {
                owned.authority_transition("candidate_absent", Some("primary_screen"));
            }
            let (warnings, summary) = owned.finish_session(succeeded);
            if let Some(reason) = expected {
                assert_eq!(warnings, [SessionDiagnostic::GraphicsUnavailable]);
                assert_eq!(
                    summary
                        .transitions()
                        .last()
                        .map(|(_, state, detail)| (state, detail)),
                    Some(("unavailable", Some(reason)))
                );
            } else {
                assert!(warnings.is_empty());
                assert!(
                    summary
                        .transitions()
                        .all(|(_, state, _)| state != "unavailable")
                );
            }
        }
    }

    #[test]
    fn repeated_capture_rejections_do_not_displace_placement() {
        let mut summary = OwnedSummary::default();
        summary.history.push((1, "tmux_placement_submitted", None));
        for ms in 2..102 {
            let reason = if ms % 2 == 0 {
                "fresh_paint_unconfirmed"
            } else {
                "recovery_candidate_changed"
            };
            summary
                .history
                .push((ms, "tmux_initial_blank_rejected", Some(reason)));
        }
        assert_eq!(summary.transitions().count(), 3);
        assert_eq!(summary.transitions_dropped(), 0);
        let stats = summary.capture_rejections().next().unwrap();
        assert_eq!((stats.first_ms, stats.last_ms, stats.count), (2, 100, 50));
    }

    #[test]
    fn transition_history_retains_recent_events_in_chronological_order() {
        let mut summary = OwnedSummary::default();
        for elapsed_ms in 0..HISTORY_CAPACITY as u64 + 7 {
            summary
                .history
                .push((elapsed_ms, "candidate_absent", Some("fixture")));
        }
        assert_eq!(summary.transitions_dropped(), 7);
        assert_eq!(
            summary
                .transitions()
                .map(|(elapsed_ms, _, _)| elapsed_ms)
                .collect::<Vec<_>>(),
            (7..HISTORY_CAPACITY as u64 + 7).collect::<Vec<_>>()
        );
    }

    #[test]
    fn withdrawn_image_recovers_at_first_complete_authorized_update() {
        verify_cleanup(false, true);
    }

    fn verify_cleanup(revoke_during_allocation: bool, recover: bool) {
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
                copy: None,
                badge: None,
                title: None,
                media: OwnedMedia::Static {
                    clip: "unused".into(),
                },
                variants: vec!["unused".into()],
                hero_sizing: OwnedHeroSizing::Native {
                    allow_integer_upscale: false,
                },
                locate: Box::new(|view| {
                    if !view.plain_blank(0, 0) {
                        return Err("busy_layout");
                    }
                    Ok(OwnedTargets {
                        decoration: Some(CellRegion {
                            row: 4,
                            column: 3,
                            width: 4,
                            height: 3,
                        }),
                        badge: None,
                        title: None,
                    })
                }),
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
        owned.art_dimensions = Some(frame.dimensions());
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
        committed.advance_unlimited(initial);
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

        // Startup waits for the application queue to drain and the view to authorize drawing.
        assert_eq!(owned.summary.initial_rows, 24);
        assert_eq!(owned.summary.initial_columns, 80);
        assert_eq!(owned.summary.cell_width_px, 10);
        assert_eq!(owned.summary.cell_height_px, 20);
        owned.tick(&mut writer, &committed, false);
        assert!(owned.active.is_none());
        assert_eq!(owned.deadline(), None);
        owned.tick(&mut writer, &committed, true);
        assert!(owned.active.is_none());
        assert!(owned.deadline().is_some());
        owned
            .startup
            .output(std::time::Instant::now() - std::time::Duration::from_secs(1));
        owned.tick(&mut writer, &committed, true);
        assert_eq!(owned.active.as_ref().unwrap().step, Step::Probe);
        assert!(owned.summary.candidate_observed);
        assert!(owned.summary.fit_observed);
        assert!(owned.summary.trust_observed);

        // New output cancels an unstarted startup query. It can be probed
        // again at the next authorized complete boundary.
        owned.app_bytes(b"changed", &committed, &mut writer);
        assert!(owned.active.is_none());
        assert!(!owned.hold_application());
        assert!(!owned.withdrawn);

        let phases: [(Step, &[u8]); 3] = [
            (Step::Probe, b"\x1b_Ga=q,"),
            (Step::Allocate, b"\x1b_Ga=t,"),
            (Step::Place, b"\x1b[6;5H\x1b_Ga=p,i=17,"),
        ];
        let mut last_nonce = seed;
        for (step, prefix) in phases {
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
            assert!(owned.can_read(&input, true), "pending direct reply");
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
            let nonce = owned.nonce;
            let action = match step {
                Step::Allocate => format!("\x1b_Gi=17,I={nonce};OK\x1b\\"),
                Step::Place => format!("\x1b_Gi=17,p={seed};OK\x1b\\"),
                _ => String::new(),
            };
            last_nonce = nonce;
            let reply = format!("{action}\x1b_Gi={nonce};OK\x1b\\");
            let cut = reply.len() / 2;
            for fragment in [&reply.as_bytes()[..cut], &reply.as_bytes()[cut..]] {
                peer.write_all(fragment).unwrap();
                assert!(
                    !owned
                        .read_input(host.as_raw_fd(), &mut input, &mut writer, false)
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
        assert!(owned.summary.probe_submitted);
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
        // A hard lifecycle event cannot cancel already queued cleanup after a
        // transient withdrawal, or removal_attempted would strand the image.
        assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
        if !recover {
            owned.revoke(&mut writer, RevokeReason::ResizeSignal);
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Remove);
        }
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
        let reply = format!("\x1b_Gi={};OK\x1b\\", last_nonce + 1);
        peer.write_all(format!("{reply}user").as_bytes()).unwrap();
        if !recover {
            // The app has exited. The shell owns bytes following the last fence.
            owned.revoke(&mut writer, RevokeReason::ChildExit);
            host.set_nonblocking(true).unwrap();
            assert!(owned.can_read(&input, true));
            assert!(
                !owned
                    .read_input(host.as_raw_fd(), &mut input, &mut writer, true)
                    .unwrap()
            );
            assert!(!owned.can_read(&input, true));
            assert!(input.is_empty());
            let mut remaining = [0; 4];
            host.read_exact(&mut remaining).unwrap();
            assert_eq!(&remaining, b"user");
        } else {
            assert!(
                !owned
                    .read_input(host.as_raw_fd(), &mut input, &mut writer, false)
                    .unwrap()
            );
            assert_eq!(input, b"user");
        }
        owned.tick(&mut writer, &committed, false);
        assert!(!owned.hold_application());
        assert!(owned.summary.removal_barrier_observed);
        assert!(!owned.summary.removal_acknowledged);
        assert!(!owned.has_cleanup());
        if recover {
            let busy = b"\x1b[1;1HX\x1b[3;5H";
            let clear = b"\x1b[1;1H\x1b[K\x1b[3;5H";
            let (prefix, suffix) = clear.split_at(3);
            for bytes in [busy.as_slice(), prefix, suffix] {
                committed.advance_with_clock(bytes, || super::super::Duration::ZERO);
                owned.app_bytes(bytes, &committed, &mut writer);
                owned.committed(bytes);
                owned.tick(&mut writer, &committed, true);
                if bytes != suffix {
                    assert!(owned.active.is_none(), "occupied or incomplete update");
                }
            }
            assert_eq!(owned.active.as_ref().unwrap().step, Step::Allocate);
            return;
        }
        owned.revoke(&mut writer, RevokeReason::ChildExit);
        assert_eq!(owned.summary.revoke_reason, Some("application_output"));
        let history = owned.summary.transitions().collect::<Vec<_>>();
        assert!(history.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert_eq!(
            history
                .iter()
                .filter(|(_, state, _)| *state == "region_authorized")
                .count(),
            1
        );
        assert_eq!(
            history
                .iter()
                .any(|(_, state, _)| *state == "placement_acknowledged"),
            !revoke_during_allocation
        );
        assert!(history.iter().any(
            |(_, state, detail)| (*state, *detail) == ("withdrawn", Some("application_output"))
        ));
        assert_eq!(
            history.last().map(|(_, state, detail)| (*state, *detail)),
            Some(("removal_completed", Some("barrier_only")))
        );
    }
}
