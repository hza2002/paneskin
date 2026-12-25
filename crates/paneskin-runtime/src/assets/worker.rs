//! Per-session asynchronous cache reads with bounded payload ownership.
//!
//! Construction, submission, polling and cancellation perform no filesystem work.
//! The worker opens its store lazily and keeps selected artifact leases while alive.
//! The first request loads all explicitly requested profile manifests together;
//! PNG payloads remain on demand. Unrequested profiles are never opened.
//! Drop signals cancellation without joining: an in-flight OS read cannot be
//! forcibly interrupted, so its lease and reservation live until that read ends.
//!
//! The 16 MiB budget covers this worker's PNG payload reservations, queued results
//! and consumer-held frames. It excludes manifest metadata, allocator overhead and
//! the graphics encoder; Session must coordinate those separate budgets.
//! Open completions share the validated manifest owned by their pinned pack;
//! metadata consumers hold no file or lease and do not duplicate that manifest.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::{self, Thread};

use polling::Poller;

#[cfg(feature = "graphics-lab")]
use super::manifest::Manifest;
use super::manifest::ValidatedManifest;
use super::selection::MAX_OPEN_PROFILES;
use super::store::{ArtifactId, BuildKey, CacheStore, LeasedPack, StoreError};
use super::{AssetError, FrameSpec, MAX_PNG_BYTES as FRAME_BUDGET, VerifiedPng, valid_dimensions};

const LAYERS: usize = 8;
const PAYLOAD_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestTag {
    pub generation: u64,
    pub sequence: u64,
    pub layer: u8,
}
impl RequestTag {
    fn order(self) -> (u64, u64) {
        (self.generation, self.sequence)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FrameVerification {
    Header,
    /// The caller can send a local file range. Keep inline bytes only if
    /// the worker has no usable private snapshot.
    #[cfg(feature = "graphics-lab")]
    PreferFile,
    OpaqueOverlay,
    TransparentOverlay,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameRequest {
    pub verification: FrameVerification,
    pub tag: RequestTag,
    pub spec: FrameSpec,
    pub source: u8,
}

/// Metadata opening and frame reads share the same latest-per-layer sequence.
/// A newer Frame request can supersede an Open, including an in-flight result.
/// Cancellation discards the result; it does not undo a successful source pin.
#[derive(Debug, Clone, Copy)]
pub enum Request {
    Open { tag: RequestTag, source: u8 },
    Frame(FrameRequest),
}
impl Request {
    pub(crate) fn tag(self) -> RequestTag {
        match self {
            Self::Open { tag, .. } => tag,
            Self::Frame(request) => request.tag,
        }
    }
    fn source(self) -> u8 {
        match self {
            Self::Open { source, .. } => source,
            Self::Frame(request) => request.source,
        }
    }
}
impl From<FrameRequest> for Request {
    fn from(request: FrameRequest) -> Self {
        Self::Frame(request)
    }
}

/// A validated immutable snapshot. This owns no pack file or cache lease;
/// frame access continues through its still-live, source-pinned worker.
#[derive(Debug, Clone)]
pub struct Metadata {
    artifact: ArtifactId,
    #[cfg(feature = "graphics-lab")]
    selected_theme: Option<&'static str>,
    source: u8,
    manifest: Arc<ValidatedManifest>,
    file_path: Option<Arc<Path>>,
}
impl Metadata {
    #[cfg(all(test, feature = "graphics-lab"))]
    pub(crate) fn from_test_manifest(
        manifest: ValidatedManifest,
        file_path: Option<Arc<Path>>,
    ) -> Self {
        Self {
            artifact: ArtifactId::parse(&"0".repeat(64)).unwrap(),
            selected_theme: None,
            source: 0,
            manifest: Arc::new(manifest),
            file_path,
        }
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn selected_theme(&self) -> Option<&'static str> {
        self.selected_theme
    }

    pub fn source(&self) -> u8 {
        self.source
    }

    /// Available while this session's worker owns the private pack snapshot.
    pub fn file_path(&self) -> Option<&Path> {
        self.file_path.as_deref()
    }

    pub fn artifact_id(&self) -> &ArtifactId {
        &self.artifact
    }
    pub fn manifest(&self) -> &ValidatedManifest {
        &self.manifest
    }
}

static_error! {
    AccessError {
        Busy => "asset worker state is busy",
        InvalidLayer => "asset worker layer is outside its limit",
        InvalidSource => "asset worker source is outside its selection",
        InvalidFrame => "frame exceeds asset admission bounds",
        Stale => "asset request tag does not advance this layer",
        Stopped => "asset worker stopped",
        NotificationFailed => "asset worker reactor notification failed",
    }
}

#[derive(Debug)]
pub enum WorkerError {
    Store(StoreError),
    Profile(Arc<StoreError>),
    Asset(AssetError),
    Budget,
    ResponseKind,
    NoEligibleTheme,
    OverlayOpacity,
}
impl fmt::Display for WorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Profile(error) => write!(f, "selected cache profile failed: {error}"),
            Self::Store(error) => write!(f, "cache store failed: {error}"),
            Self::Asset(error) => write!(f, "frame read failed: {error}"),
            Self::Budget => f.write_str("asset worker payload budget is exhausted"),
            Self::NoEligibleTheme => f.write_str("no eligible theme cache"),
            Self::ResponseKind => f.write_str("asset loader returned the wrong result kind"),
            Self::OverlayOpacity => {
                f.write_str("asset does not match the static overlay alpha policy")
            }
        }
    }
}
impl std::error::Error for WorkerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Profile(error) => Some(error.as_ref()),
            Self::Asset(error) => Some(error),
            Self::Budget | Self::ResponseKind | Self::OverlayOpacity | Self::NoEligibleTheme => {
                None
            }
        }
    }
}

/// Read-only verified PNG ownership. Moving this value keeps its reservation;
/// dropping it refunds bytes even after its worker handle has been dropped.
pub struct BudgetedFrame {
    content: FrameContent,
    file: Option<(Arc<Path>, u64)>,
    permit: Permit,
}

enum FrameContent {
    Inline(VerifiedPng),
    #[cfg(feature = "graphics-lab")]
    Snapshot(super::VerifiedRange),
}
impl BudgetedFrame {
    #[cfg(all(test, feature = "graphics-lab"))]
    pub(crate) fn into_test_snapshot(mut self, spec: FrameSpec, path: &Path) -> Self {
        let header = self.bytes()[..super::PNG_HEADER_BYTES].try_into().unwrap();
        self.content = FrameContent::Snapshot(super::VerifiedRange { spec, header });
        self.file = Some((path.into(), spec.offset));
        self
    }

    /// The same verified PNG in the worker-owned snapshot, for a proven local receiver.
    pub fn file_slice(&self) -> Option<(&Path, u64, u32)> {
        let (path, offset) = self.file.as_ref()?;
        Some((path, *offset, self.permit.bytes.try_into().ok()?))
    }

    /// Complete inline PNG, empty only for a PreferFile result backed by
    /// a verified snapshot. Never expose a partial PNG as an inline upload.
    pub fn bytes(&self) -> &[u8] {
        match &self.content {
            FrameContent::Inline(png) => png.bytes(),
            #[cfg(feature = "graphics-lab")]
            FrameContent::Snapshot(_) => &[],
        }
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn header(&self) -> &[u8] {
        match &self.content {
            FrameContent::Inline(png) => png.bytes(),
            FrameContent::Snapshot(range) => &range.header,
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match &self.content {
            FrameContent::Inline(png) => png.dimensions(),
            #[cfg(feature = "graphics-lab")]
            FrameContent::Snapshot(range) => (range.spec.width, range.spec.height),
        }
    }
}
impl fmt::Debug for BudgetedFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BudgetedFrame")
            .field("bytes", &self.permit.bytes)
            .field("dimensions", &self.dimensions())
            .finish()
    }
}

#[derive(Debug)]
pub enum AssetData {
    Metadata(Metadata),
    Frame(BudgetedFrame),
}

#[derive(Debug)]
pub struct Completion {
    pub tag: RequestTag,
    pub result: Result<AssetData, WorkerError>,
}

enum Loaded {
    Metadata(Metadata),
    Frame(VerifiedPng, Option<Arc<Path>>),
    #[cfg(feature = "graphics-lab")]
    Snapshot(super::VerifiedRange, Arc<Path>),
}

#[derive(Default)]
struct Budget {
    used: AtomicUsize,
}
impl Budget {
    fn reserve(self: &Arc<Self>, bytes: usize) -> Option<Permit> {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|next| *next <= PAYLOAD_BUDGET)
            })
            .ok()
            .map(|_| Permit {
                budget: self.clone(),
                bytes,
            })
    }
}
struct Permit {
    budget: Arc<Budget>,
    bytes: usize,
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

struct State {
    latest: [Option<RequestTag>; LAYERS],
    requests: [Option<Request>; LAYERS],
    results: [Option<Completion>; LAYERS],
    read_cursor: usize,
    result_cursor: usize,
}
impl Default for State {
    fn default() -> Self {
        Self {
            latest: [None; LAYERS],
            requests: [None; LAYERS],
            results: std::array::from_fn(|_| None),
            read_cursor: 0,
            result_cursor: 0,
        }
    }
}
struct Shared {
    state: Mutex<State>,
    cancelled: AtomicBool,
    finished: AtomicBool,
    notification_failed: AtomicBool,
    reactor: Arc<Poller>,
    budget: Arc<Budget>,
}
impl Shared {
    fn new(reactor: Arc<Poller>) -> Self {
        Self {
            state: Mutex::new(State::default()),
            cancelled: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            notification_failed: AtomicBool::new(false),
            reactor,
            budget: Arc::new(Budget::default()),
        }
    }
}

/// How the lazy worker selects its immutable artifact. A build reference is
/// resolved only until the first successful open; subsequent reads keep its lease.
#[derive(Debug, Clone)]
pub enum AssetSource {
    Artifact(ArtifactId),
    Build(BuildKey),
    Selection {
        name: String,
        source_stamp: String,
        /// Source indices follow this order for the lifetime of the worker.
        profiles: Vec<String>,
    },
    /// Require profile-bound records. Never downgrade to an unbound v1 selection.
    BoundSelection {
        name: String,
        source_stamp: String,
        profiles: Vec<String>,
    },
}
impl From<ArtifactId> for AssetSource {
    fn from(id: ArtifactId) -> Self {
        Self::Artifact(id)
    }
}
impl From<BuildKey> for AssetSource {
    fn from(key: BuildKey) -> Self {
        Self::Build(key)
    }
}

#[cfg(feature = "graphics-lab")]
pub(crate) struct ThemeSource {
    pub name: &'static str,
    pub cache: PathBuf,
    pub source: AssetSource,
    pub validate: fn(&Manifest) -> bool,
}

type OpenedPacks = Vec<Result<LeasedPack, Arc<StoreError>>>;

fn source_count(source: &AssetSource) -> usize {
    match source {
        AssetSource::Selection { profiles, .. } | AssetSource::BoundSelection { profiles, .. } => {
            profiles.len()
        }
        _ => 1,
    }
}

fn open_source(store: &CacheStore, source: &AssetSource) -> Result<OpenedPacks, WorkerError> {
    Ok(match source {
        AssetSource::Artifact(id) => {
            vec![Ok(store.open_artifact(id).map_err(WorkerError::Store)?)]
        }
        AssetSource::Build(key) => vec![Ok(store.open_build(key).map_err(WorkerError::Store)?)],
        AssetSource::Selection {
            name,
            source_stamp,
            profiles,
        }
        | AssetSource::BoundSelection {
            name,
            source_stamp,
            profiles,
        } => {
            let (selection, slots) = store
                .open_profiles(name, source_stamp, profiles)
                .map_err(WorkerError::Store)?
                .into_parts();
            if matches!(source, AssetSource::BoundSelection { .. })
                && !selection.has_profile_checksums()
            {
                return Err(WorkerError::Store(StoreError::SelectionSource));
            }
            slots
                .into_iter()
                .map(|profile| profile.pack.map_err(Arc::new))
                .collect()
        }
    })
}

pub struct AssetWorker {
    shared: Arc<Shared>,
    wake: Thread,
    source_count: usize,
}
impl AssetWorker {
    /// Start one worker thread. Store/artifact opening occurs only after a valid
    /// Open/frame request is admitted; neither failure nor slow storage gates startup.
    /// Results and worker exit call reactor.notify after publication.
    /// The shared poller can outlive this handle while a read is blocked. Its
    /// owner must deregister borrowed event sources before closing their FDs;
    /// it cannot rely on dropping the poller first during shutdown.
    /// A notification can return from Poller::wait with zero events: drain try_next after every
    /// wait return, not only after a descriptor event.
    pub fn spawn(
        root: PathBuf,
        source: impl Into<AssetSource>,
        reactor: Arc<Poller>,
    ) -> io::Result<Self> {
        Self::spawn_for_terminal(root, source.into(), reactor, false)
    }

    pub(crate) fn spawn_for_terminal(
        root: PathBuf,
        source: AssetSource,
        reactor: Arc<Poller>,
        local_files: bool,
    ) -> io::Result<Self> {
        let source_count = source_count(&source);
        Self::spawn_loader(source_count, reactor, local_files, move || {
            let store = CacheStore::open(&root).map_err(WorkerError::Store)?;
            Ok((None, open_source(&store, &source)?))
        })
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn spawn_candidates(
        candidates: Vec<ThemeSource>,
        reactor: Arc<Poller>,
        local_files: bool,
    ) -> io::Result<Self> {
        let count = candidates
            .iter()
            .map(|candidate| source_count(&candidate.source))
            .max()
            .unwrap_or(1);
        Self::spawn_loader(count, reactor, local_files, move || {
            for candidate in &candidates {
                let opened = (|| {
                    let store = CacheStore::open(&candidate.cache).ok()?;
                    let packs = open_source(&store, &candidate.source).ok()?;
                    let base = packs.first()?.as_ref().ok()?;
                    (candidate.validate)(base.manifest().raw()).then_some(packs)
                })();
                if let Some(opened) = opened {
                    return Ok((Some(candidate.name), opened));
                }
            }
            Err(WorkerError::NoEligibleTheme)
        })
    }

    fn spawn_loader(
        source_count: usize,
        reactor: Arc<Poller>,
        local_files: bool,
        mut open: impl FnMut() -> Result<(Option<&'static str>, OpenedPacks), WorkerError>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        if !(1..=MAX_OPEN_PROFILES).contains(&source_count) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "asset worker requires 1..=8 sources",
            ));
        }
        let mut packs = None;
        let mut worker = Self::with_loader(
            move |request| {
                if packs.is_none() {
                    let (theme, mut opened) = open()?;
                    if local_files {
                        for pack in opened.iter_mut().flatten() {
                            pack.enable_local_file();
                        }
                    }
                    packs = Some((theme, opened));
                }
                let source = request.source();
                let opened = packs.as_ref().expect("packs initialized above");
                let pack = opened
                    .1
                    .get(usize::from(source))
                    .ok_or(WorkerError::ResponseKind)?
                    .as_ref()
                    .map_err(|error| WorkerError::Profile(error.clone()))?;
                match request {
                    Request::Open { .. } => Ok(Loaded::Metadata(Metadata {
                        artifact: pack.artifact_id().clone(),
                        #[cfg(feature = "graphics-lab")]
                        selected_theme: opened.0,
                        source,
                        manifest: pack.shared_manifest(),
                        file_path: pack.local_path(),
                    })),
                    Request::Frame(request) => {
                        let path = pack.local_path();
                        #[cfg(feature = "graphics-lab")]
                        if matches!(request.verification, FrameVerification::PreferFile)
                            && let Some(path) = path
                        {
                            let range = pack
                                .verify_range(request.spec)
                                .map_err(WorkerError::Asset)?;
                            return Ok(Loaded::Snapshot(range, path));
                        }
                        pack.read_frame(request.spec)
                            .map(|png| Loaded::Frame(png, path))
                            .map_err(WorkerError::Asset)
                    }
                }
            },
            reactor,
        )?;
        worker.source_count = source_count;
        Ok(worker)
    }

    #[cfg(test)]
    fn with_reader(
        reader: impl FnMut(FrameSpec) -> Result<VerifiedPng, WorkerError> + Send + 'static,
    ) -> io::Result<Self> {
        Self::with_notifier(reader, Arc::new(Poller::new()?))
    }

    #[cfg(test)]
    fn with_notifier(
        mut reader: impl FnMut(FrameSpec) -> Result<VerifiedPng, WorkerError> + Send + 'static,
        reactor: Arc<Poller>,
    ) -> io::Result<Self> {
        Self::with_loader(
            move |request| match request {
                Request::Frame(request) => reader(request.spec).map(|png| Loaded::Frame(png, None)),
                Request::Open { .. } => Err(WorkerError::ResponseKind),
            },
            reactor,
        )
    }

    fn with_loader(
        loader: impl FnMut(Request) -> Result<Loaded, WorkerError> + Send + 'static,
        reactor: Arc<Poller>,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared::new(reactor));
        let worker_shared = shared.clone();
        let worker = thread::Builder::new()
            .name("paneskin-assets".into())
            .spawn(move || run(worker_shared, loader))?;
        let wake = worker.thread().clone();
        // Dropping JoinHandle deliberately detaches. Drop must never join a
        // thread that may be blocked in a filesystem operation.
        drop(worker);
        Ok(Self {
            shared,
            wake,
            source_count: 1,
        })
    }

    pub fn try_submit(&self, request: impl Into<Request>) -> Result<(), AccessError> {
        let request = request.into();
        if usize::from(request.source()) >= self.source_count {
            return Err(AccessError::InvalidSource);
        }
        if let Request::Frame(frame) = request
            && !valid_frame(frame.spec)
        {
            return Err(AccessError::InvalidFrame);
        }
        let mut state = self.try_state()?;
        let tag = request.tag();
        advance_tag(&mut state, tag)?;
        state.requests[usize::from(tag.layer)] = Some(request);
        drop(state);
        self.wake.unpark();
        Ok(())
    }

    /// Cancel a layer without scheduling a replacement read. A newer tag also
    /// invalidates an already reading request's eventual completion.
    pub fn try_invalidate(&self, tag: RequestTag) -> Result<(), AccessError> {
        let mut state = self.try_state()?;
        advance_tag(&mut state, tag)
    }

    pub fn try_next(&self) -> Result<Option<Completion>, AccessError> {
        let mut state = self.try_state()?;
        for offset in 0..LAYERS {
            let layer = (state.result_cursor + offset) % LAYERS;
            if let Some(completion) = state.results[layer].take()
                && state.latest[layer] == Some(completion.tag)
            {
                state.result_cursor = (layer + 1) % LAYERS;
                return Ok(Some(completion));
            }
        }
        Ok(None)
    }

    pub fn reserved_bytes(&self) -> usize {
        self.shared.budget.used.load(Ordering::Acquire)
    }

    fn try_state(&self) -> Result<MutexGuard<'_, State>, AccessError> {
        if self.shared.notification_failed.load(Ordering::Acquire) {
            return Err(AccessError::NotificationFailed);
        }
        if self.shared.cancelled.load(Ordering::Acquire)
            || self.shared.finished.load(Ordering::Acquire)
        {
            return Err(AccessError::Stopped);
        }
        match self.shared.state.try_lock() {
            Ok(state) => Ok(state),
            Err(TryLockError::WouldBlock) => {
                // Keep a retry token for the next wait. The worker can briefly
                // reacquire state after publishing; Busy must not consume the
                // only completion notification and strand queued work.
                if notify_reactor(&self.shared) {
                    Err(AccessError::Busy)
                } else {
                    self.wake.unpark();
                    Err(AccessError::NotificationFailed)
                }
            }
            Err(TryLockError::Poisoned(_)) => Err(AccessError::Stopped),
        }
    }
}
impl Drop for AssetWorker {
    fn drop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Release);
        // unpark retains a token if the worker has not yet parked. Unlike a
        // condition-variable notification, cancellation cannot lose its wakeup.
        self.wake.unpark();
    }
}

fn valid_frame(spec: FrameSpec) -> bool {
    spec.length != 0
        && spec.length <= FRAME_BUDGET
        && spec.offset.checked_add(spec.length).is_some()
        && valid_dimensions(spec.width, spec.height)
}

fn advance_tag(state: &mut State, tag: RequestTag) -> Result<(), AccessError> {
    let layer = usize::from(tag.layer);
    if layer >= LAYERS {
        return Err(AccessError::InvalidLayer);
    }
    if state.latest[layer].is_some_and(|latest| tag.order() <= latest.order()) {
        return Err(AccessError::Stale);
    }
    state.latest[layer] = Some(tag);
    state.requests[layer] = None;
    state.results[layer] = None;
    Ok(())
}

struct Finished(Arc<Shared>);
impl Drop for Finished {
    fn drop(&mut self) {
        self.0.finished.store(true, Ordering::Release);
        let _ = notify_reactor(&self.0);
    }
}

fn notify_reactor(shared: &Shared) -> bool {
    handle_notification(shared, shared.reactor.notify())
}

fn handle_notification(shared: &Shared, result: io::Result<()>) -> bool {
    if result.is_err() {
        // Without a functioning notifier a parked reactor cannot be guaranteed
        // to observe the failure. Stop rather than leave an apparently live
        // worker; the next reactor entry receives NotificationFailed.
        shared.notification_failed.store(true, Ordering::Release);
        shared.cancelled.store(true, Ordering::Release);
        false
    } else {
        true
    }
}

fn run(shared: Arc<Shared>, mut loader: impl FnMut(Request) -> Result<Loaded, WorkerError>) {
    let _finished = Finished(shared.clone());
    loop {
        if shared.cancelled.load(Ordering::Acquire) {
            return;
        }
        let request = {
            let Ok(mut state) = shared.state.lock() else {
                return;
            };
            let mut request = None;
            for offset in 0..LAYERS {
                let layer = (state.read_cursor + offset) % LAYERS;
                if let Some(next) = state.requests[layer].take() {
                    state.read_cursor = (layer + 1) % LAYERS;
                    request = Some(next);
                    break;
                }
            }
            request
        };
        let Some(request) = request else {
            thread::park();
            continue;
        };
        if shared.cancelled.load(Ordering::Acquire) {
            return;
        }
        let tag = request.tag();
        let result = match request {
            Request::Open { .. } => loader(request).and_then(|loaded| match loaded {
                Loaded::Metadata(metadata) => Ok(AssetData::Metadata(metadata)),
                _ => Err(WorkerError::ResponseKind),
            }),
            Request::Frame(frame) => {
                if let Some(permit) = shared.budget.reserve(frame.spec.length as usize) {
                    loader(request).and_then(|loaded| match loaded {
                        Loaded::Frame(png, path) => {
                            if png.bytes().len() != permit.bytes
                                || png.dimensions() != (frame.spec.width, frame.spec.height)
                            {
                                return Err(WorkerError::Asset(AssetError::Dimensions));
                            }
                            if matches!(
                                frame.verification,
                                FrameVerification::OpaqueOverlay
                                    | FrameVerification::TransparentOverlay
                            ) {
                                let _decode = shared
                                    .budget
                                    .reserve(OVERLAY_DECODE_BYTES + OVERLAY_RGBA_BYTES)
                                    .ok_or(WorkerError::Budget)?;
                                if !verify_overlay_png(&png, frame.verification) {
                                    return Err(WorkerError::OverlayOpacity);
                                }
                            }
                            Ok(AssetData::Frame(BudgetedFrame {
                                content: FrameContent::Inline(png),
                                file: path.map(|path| (path, frame.spec.offset)),
                                permit,
                            }))
                        }
                        #[cfg(feature = "graphics-lab")]
                        Loaded::Snapshot(range, path)
                            if matches!(frame.verification, FrameVerification::PreferFile)
                                && range.spec == frame.spec =>
                        {
                            Ok(AssetData::Frame(BudgetedFrame {
                                content: FrameContent::Snapshot(range),
                                file: Some((path, frame.spec.offset)),
                                permit,
                            }))
                        }
                        _ => Err(WorkerError::ResponseKind),
                    })
                } else {
                    Err(WorkerError::Budget)
                }
            }
        };
        let published = {
            let Ok(mut state) = shared.state.lock() else {
                return;
            };
            if !shared.cancelled.load(Ordering::Acquire)
                && state.latest[usize::from(tag.layer)] == Some(tag)
            {
                state.results[usize::from(tag.layer)] = Some(Completion { tag, result });
                true
            } else {
                false
            }
        };
        // Publish under the lock, then release it before waking the reactor so
        // its immediate try_next does not contend with completion publication.
        if published && !notify_reactor(&shared) {
            return;
        }
        // A stale/cancelled result drops here, refunding its permit. No further
        // read is needed to release consumer-held reservations.
    }
}

const OVERLAY_MAX_WIDTH: u32 = 256;
const OVERLAY_MAX_HEIGHT: u32 = 96;
const OVERLAY_RGBA_BYTES: usize = (OVERLAY_MAX_WIDTH * OVERLAY_MAX_HEIGHT * 4) as usize;
const OVERLAY_DECODE_BYTES: usize = 128 * 1024;

fn verify_overlay_png(frame: &VerifiedPng, verification: FrameVerification) -> bool {
    let (width, height) = frame.dimensions();
    if width > OVERLAY_MAX_WIDTH || height > OVERLAY_MAX_HEIGHT {
        return false;
    }
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(frame.bytes()),
        png::Limits {
            bytes: OVERLAY_DECODE_BYTES,
        },
    );
    decoder.ignore_checksums(false);
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    if reader.info().animation_control.is_some()
        || reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return false;
    }
    let Some(size) = reader.output_buffer_size() else {
        return false;
    };
    if size != (width * height * 4) as usize {
        return false;
    }
    let mut decoded = vec![0; size];
    if reader.next_frame(&mut decoded).is_err() {
        return false;
    }
    let mut alpha = decoded.as_chunks::<4>().0.iter().map(|pixel| pixel[3]);
    match verification {
        FrameVerification::OpaqueOverlay => alpha.all(|value| value == 255),
        FrameVerification::TransparentOverlay => {
            alpha.clone().any(|value| value == 0) && alpha.any(|value| value > 0)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn request(layer: u8, generation: u64, sequence: u64, length: u64) -> FrameRequest {
        FrameRequest {
            verification: FrameVerification::Header,
            source: 0,
            tag: RequestTag {
                generation,
                sequence,
                layer,
            },
            spec: FrameSpec {
                offset: sequence,
                length,
                sha256: [0; 32],
                width: 1,
                height: 1,
            },
        }
    }
    fn png(spec: FrameSpec) -> VerifiedPng {
        // Tests replace only the verified reader, not the worker admission path.
        VerifiedPng {
            bytes: vec![spec.offset as u8; spec.length as usize],
            width: spec.width,
            height: spec.height,
        }
    }
    fn submit(worker: &AssetWorker, request: impl Into<Request>) {
        let request = request.into();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match worker.try_submit(request) {
                Ok(()) => return,
                Err(AccessError::Busy) if Instant::now() < deadline => thread::yield_now(),
                other => panic!("submission failed: {other:?}"),
            }
        }
    }
    fn invalidate(worker: &AssetWorker, tag: RequestTag) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match worker.try_invalidate(tag) {
                Ok(()) => return,
                Err(AccessError::Busy) if Instant::now() < deadline => thread::yield_now(),
                other => panic!("invalidation failed: {other:?}"),
            }
        }
    }
    fn next(worker: &AssetWorker) -> Completion {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match worker.try_next() {
                Ok(Some(completion)) => return completion,
                Ok(None) | Err(AccessError::Busy) if Instant::now() < deadline => {
                    thread::yield_now()
                }
                other => panic!("completion unavailable: {other:?}"),
            }
        }
    }
    fn frame(completion: Completion) -> BudgetedFrame {
        match completion.result.unwrap() {
            AssetData::Frame(frame) => frame,
            other => panic!("expected frame completion, got {other:?}"),
        }
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn snapshot_frames_keep_full_reservations_but_no_inline_payload() {
        let path: Arc<Path> = Path::new("/private/frames.bin").into();
        let worker = AssetWorker::with_loader(
            move |request| {
                let Request::Frame(frame) = request else {
                    unreachable!()
                };
                Ok(Loaded::Snapshot(
                    super::super::VerifiedRange {
                        spec: frame.spec,
                        header: [7; super::super::PNG_HEADER_BYTES],
                    },
                    path.clone(),
                ))
            },
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap();
        let mut req = request(0, 1, 1, FRAME_BUDGET);
        req.verification = FrameVerification::PreferFile;
        let mut held = Vec::new();
        for _ in 0..4 {
            submit(&worker, req);
            let ready = frame(next(&worker));
            assert!(ready.bytes().is_empty());
            assert_eq!(ready.header(), &[7; super::super::PNG_HEADER_BYTES]);
            assert_eq!(
                ready.file_slice(),
                Some((
                    Path::new("/private/frames.bin"),
                    req.spec.offset,
                    FRAME_BUDGET as u32
                ))
            );
            held.push(ready);
            req.tag.sequence += 1;
        }
        assert_eq!(worker.reserved_bytes(), PAYLOAD_BUDGET);
        submit(&worker, req);
        assert!(matches!(next(&worker).result, Err(WorkerError::Budget)));
        drop(held);
        assert_eq!(worker.reserved_bytes(), 0);
        req.tag.sequence += 1;
        req.verification = FrameVerification::OpaqueOverlay;
        submit(&worker, req);
        assert!(matches!(
            next(&worker).result,
            Err(WorkerError::ResponseKind)
        ));
        assert_eq!(worker.reserved_bytes(), 0);
    }

    #[test]
    fn badge_verification_enforces_alpha_policy_and_releases_decode_budget() {
        fn badge(alpha: u8, corner: u8) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 16, 16);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            let mut pixels = [200, 10, 15, alpha].repeat(16 * 16);
            pixels[3] = corner;
            writer.write_image_data(&pixels).unwrap();
            writer.finish().unwrap();
            bytes
        }
        use FrameVerification::{OpaqueOverlay, TransparentOverlay};
        let images = [badge(255, 255), badge(255, 0), badge(254, 254), badge(0, 0)];
        let lengths = images.each_ref().map(Vec::len);
        let worker = AssetWorker::with_reader(move |spec| {
            Ok(VerifiedPng {
                bytes: images[spec.offset as usize].clone(),
                width: 16,
                height: 16,
            })
        })
        .unwrap();
        for (sequence, (index, verification, accepted)) in [
            (0, OpaqueOverlay, true),
            (1, OpaqueOverlay, false),
            (1, TransparentOverlay, true),
            (0, TransparentOverlay, false),
            (2, TransparentOverlay, false),
            (3, TransparentOverlay, false),
        ]
        .into_iter()
        .enumerate()
        {
            let length = lengths[index];
            let mut req = request(0, 1, sequence as u64 + 1, length as u64);
            req.spec.offset = index as u64;
            req.verification = verification;
            req.spec.width = 16;
            req.spec.height = 16;
            submit(&worker, req);
            let completion = next(&worker);
            if accepted {
                let frame = frame(completion);
                assert_eq!(worker.reserved_bytes(), length);
                drop(frame);
            } else {
                assert!(matches!(
                    completion.result,
                    Err(WorkerError::OverlayOpacity)
                ));
            }
            assert_eq!(worker.reserved_bytes(), 0);
        }
    }

    fn metadata_fixture() -> Metadata {
        Metadata {
            #[cfg(feature = "graphics-lab")]
            selected_theme: None,
            source: 0,
            file_path: None,
            artifact: ArtifactId::parse(&"0".repeat(64)).unwrap(),
            manifest: Arc::new(
                super::super::manifest::Manifest::parse(include_bytes!(
                    "../../../../tests/fixtures/assets/valid.json"
                ))
                .unwrap(),
            ),
        }
    }

    #[test]
    fn open_uses_shared_request_order_and_superseded_metadata_is_dropped() {
        let fixture = metadata_fixture();
        let retained = fixture.manifest.clone();
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_loader(
            move |request| match request {
                Request::Open { .. } => {
                    started.send(()).unwrap();
                    blocked.recv().unwrap();
                    Ok(Loaded::Metadata(fixture.clone()))
                }
                Request::Frame(request) => Ok(Loaded::Frame(png(request.spec), None)),
            },
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap();
        submit(
            &worker,
            Request::Open {
                tag: request(0, 0, 1, 64).tag,
                source: 0,
            },
        );
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(worker.reserved_bytes(), 0);
        // Neither polling nor a replacement submission executes the blocked
        // metadata opener in this thread.
        assert!(matches!(
            worker.try_next(),
            Ok(None) | Err(AccessError::Busy)
        ));
        submit(&worker, request(0, 0, 2, 64));
        assert_eq!(
            worker.try_submit(Request::Open {
                tag: request(0, 0, 1, 64).tag,
                source: 0
            }),
            Err(AccessError::Stale)
        );
        release.send(()).unwrap();
        let completion = next(&worker);
        assert_eq!(completion.tag.sequence, 2);
        assert_eq!(frame(completion).bytes(), &[2; 64]);
        wait_for(|| Arc::strong_count(&retained) == 2);
        assert_eq!(worker.reserved_bytes(), 0);
    }

    #[test]
    fn cancelled_open_discards_metadata_without_waiting_for_another_request() {
        let fixture = metadata_fixture();
        let retained = fixture.manifest.clone();
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let (returned, result_ready) = mpsc::channel();
        let worker = AssetWorker::with_loader(
            move |_| {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                let result = Loaded::Metadata(fixture.clone());
                returned.send(()).unwrap();
                Ok(result)
            },
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap();
        submit(
            &worker,
            Request::Open {
                tag: request(0, 0, 1, 64).tag,
                source: 0,
            },
        );
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        invalidate(&worker, request(0, 1, 0, 64).tag);
        release.send(()).unwrap();
        result_ready.recv_timeout(Duration::from_secs(2)).unwrap();
        wait_for(|| Arc::strong_count(&retained) == 2);
        wait_for(|| matches!(worker.try_next(), Ok(None)));
        assert_eq!(worker.reserved_bytes(), 0);
    }

    #[test]
    fn drop_during_open_does_not_join_and_late_metadata_is_released() {
        let fixture = metadata_fixture();
        let retained = fixture.manifest.clone();
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_loader(
            move |_| {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(Loaded::Metadata(fixture.clone()))
            },
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap();
        let shared = worker.shared.clone();
        submit(
            &worker,
            Request::Open {
                tag: request(0, 0, 1, 64).tag,
                source: 0,
            },
        );
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        let (dropped, returned) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(worker);
            dropped.send(()).unwrap();
        });
        let result = returned.recv_timeout(Duration::from_secs(1));
        release.send(()).unwrap();
        assert!(result.is_ok(), "Drop joined a blocked metadata opener");
        dropper.join().unwrap();
        wait_for(|| shared.finished.load(Ordering::Acquire));
        wait_for(|| Arc::strong_count(&retained) == 1);
        assert_eq!(shared.budget.used.load(Ordering::Acquire), 0);
    }
    fn wait_for(mut predicate: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !predicate() {
            assert!(
                Instant::now() < deadline,
                "worker did not complete a synchronized operation"
            );
            thread::yield_now();
        }
    }

    #[test]
    fn latest_request_replaces_queued_work_and_discards_inflight_completion() {
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_reader(move |spec| {
            started.send(spec.offset).unwrap();
            blocked.recv().unwrap();
            Ok(png(spec))
        })
        .unwrap();
        submit(&worker, request(0, 0, 1, 64));
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
        submit(&worker, request(0, 0, 2, 64));
        submit(&worker, request(0, 0, 3, 64));
        assert_eq!(
            worker.try_submit(request(0, 0, 2, 64)),
            Err(AccessError::Stale)
        );
        release.send(()).unwrap();
        assert_eq!(observed.recv_timeout(Duration::from_secs(2)).unwrap(), 3);
        // The second read is blocked, so no accepted result can exist yet.
        wait_for(|| matches!(worker.try_next(), Ok(None)));
        release.send(()).unwrap();
        let result = next(&worker);
        assert_eq!(result.tag.sequence, 3);
        assert_eq!(frame(result).bytes(), &[3; 64]);
        wait_for(|| worker.reserved_bytes() == 0);
    }

    #[test]
    fn invalidation_cancels_queued_work_and_inflight_result_without_new_read() {
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let worker_calls = calls.clone();
        let worker = AssetWorker::with_reader(move |spec| {
            worker_calls.fetch_add(1, Ordering::Relaxed);
            started.send(()).unwrap();
            blocked.recv().unwrap();
            Ok(png(spec))
        })
        .unwrap();
        submit(&worker, request(0, 0, 1, 64));
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        submit(&worker, request(1, 0, 1, 64));
        invalidate(&worker, request(0, 1, 0, 64).tag);
        invalidate(&worker, request(1, 1, 0, 64).tag);
        release.send(()).unwrap();
        wait_for(|| worker.reserved_bytes() == 0);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        wait_for(|| matches!(worker.try_next(), Ok(None)));
        let mut old_generation = request(0, 0, u64::MAX, 64);
        old_generation.spec.offset = 0;
        assert_eq!(worker.try_submit(old_generation), Err(AccessError::Stale));
        submit(&worker, request(0, 1, 1, 64));
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        release.send(()).unwrap();
        assert_eq!(next(&worker).tag, request(0, 1, 1, 64).tag);
    }

    #[test]
    fn consumer_held_bytes_exhaust_budget_and_release_allows_next_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let worker_calls = calls.clone();
        let worker = AssetWorker::with_reader(move |spec| {
            worker_calls.fetch_add(1, Ordering::Relaxed);
            Ok(png(spec))
        })
        .unwrap();
        let mut held = Vec::new();
        for sequence in 1..=4 {
            submit(&worker, request(0, 0, sequence, FRAME_BUDGET));
            held.push(frame(next(&worker)));
        }
        assert_eq!(worker.reserved_bytes(), PAYLOAD_BUDGET);
        submit(&worker, request(0, 0, 5, FRAME_BUDGET));
        assert!(matches!(next(&worker).result, Err(WorkerError::Budget)));
        assert_eq!(calls.load(Ordering::Relaxed), 4); // admission before reader allocation
        drop(held.remove(0));
        assert_eq!(
            worker.reserved_bytes(),
            PAYLOAD_BUDGET - FRAME_BUDGET as usize
        );
        submit(&worker, request(0, 0, 6, FRAME_BUDGET));
        held.push(frame(next(&worker)));
        assert_eq!(calls.load(Ordering::Relaxed), 5);
        assert_eq!(worker.reserved_bytes(), PAYLOAD_BUDGET);
        drop(held);
        assert_eq!(worker.reserved_bytes(), 0);
    }

    #[test]
    fn read_errors_and_worker_panics_refund_reservations() {
        let worker =
            AssetWorker::with_reader(|_| Err(WorkerError::Asset(AssetError::HashMismatch)))
                .unwrap();
        submit(&worker, request(0, 0, 1, 64));
        assert!(matches!(
            next(&worker).result,
            Err(WorkerError::Asset(AssetError::HashMismatch))
        ));
        assert_eq!(worker.reserved_bytes(), 0);
        let panicking = AssetWorker::with_reader(|_| panic!("injected reader panic")).unwrap();
        submit(&panicking, request(0, 0, 1, 64));
        wait_for(|| matches!(panicking.try_next(), Err(AccessError::Stopped)));
        assert_eq!(panicking.reserved_bytes(), 0);
        assert_eq!(
            panicking.try_submit(request(0, 0, 2, 64)),
            Err(AccessError::Stopped)
        );
    }

    #[test]
    fn payload_and_layer_bounds_precede_reader_and_queue_stays_eight_slots() {
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_reader(move |spec| {
            started.send(()).unwrap();
            blocked.recv().unwrap();
            Ok(png(spec))
        })
        .unwrap();
        assert_eq!(
            worker.try_submit(request(8, 0, 1, 64)),
            Err(AccessError::InvalidLayer)
        );
        assert_eq!(
            worker.try_submit(request(0, 0, 1, FRAME_BUDGET + 1)),
            Err(AccessError::InvalidFrame)
        );
        let mut overflow = request(0, 0, 1, 64);
        overflow.spec.offset = u64::MAX;
        assert_eq!(worker.try_submit(overflow), Err(AccessError::InvalidFrame));
        submit(&worker, request(0, 0, 1, 64));
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        for layer in 0..LAYERS as u8 {
            submit(&worker, request(layer, 0, 2, 64));
        }
        assert_eq!(
            worker
                .shared
                .state
                .lock()
                .unwrap()
                .requests
                .iter()
                .flatten()
                .count(),
            LAYERS
        );
        drop(worker);
        release.send(()).unwrap();
    }

    #[test]
    fn reactor_busy_paths_and_drop_do_not_wait_for_state_lock() {
        let worker = AssetWorker::with_reader(|spec| Ok(png(spec))).unwrap();
        let shared = worker.shared.clone();
        let held = shared.state.lock().unwrap();
        assert_eq!(
            worker.try_submit(request(0, 0, 1, 64)),
            Err(AccessError::Busy)
        );
        assert!(matches!(worker.try_next(), Err(AccessError::Busy)));
        assert_eq!(
            worker.try_invalidate(request(0, 0, 1, 64).tag),
            Err(AccessError::Busy)
        );
        let (dropped, observed) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(worker);
            dropped.send(()).unwrap();
        });
        let returned = observed.recv_timeout(Duration::from_secs(1));
        drop(held);
        assert!(returned.is_ok(), "Drop waited for the state mutex");
        dropper.join().unwrap();
        wait_for(|| shared.finished.load(Ordering::Acquire));
    }

    #[test]
    fn drop_during_read_returns_before_read_and_late_result_refunds_budget() {
        let (started, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_reader(move |spec| {
            started.send(()).unwrap();
            blocked.recv().unwrap();
            Ok(png(spec))
        })
        .unwrap();
        let shared = worker.shared.clone();
        submit(&worker, request(0, 0, 1, 64));
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(worker.reserved_bytes(), 64);
        let (dropped, finished_drop) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(worker);
            dropped.send(()).unwrap();
        });
        let returned = finished_drop.recv_timeout(Duration::from_secs(1));
        // Release regardless of assertion result so a failing test cannot strand
        // its injected reader or cleanup thread.
        release.send(()).unwrap();
        assert!(returned.is_ok(), "Drop joined a blocked filesystem reader");
        dropper.join().unwrap();
        wait_for(|| shared.finished.load(Ordering::Acquire));
        assert_eq!(shared.budget.used.load(Ordering::Acquire), 0);
        assert!(
            shared
                .state
                .lock()
                .unwrap()
                .results
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn idle_worker_stops_while_consumer_keeps_its_payload_and_reservation() {
        let worker = AssetWorker::with_reader(|spec| Ok(png(spec))).unwrap();
        let shared = worker.shared.clone();
        submit(&worker, request(0, 0, 1, 64));
        let frame = frame(next(&worker));
        drop(worker);
        wait_for(|| shared.finished.load(Ordering::Acquire));
        assert_eq!(frame.bytes(), &[1; 64]);
        assert_eq!(shared.budget.used.load(Ordering::Acquire), 64);
        drop(frame);
        assert_eq!(shared.budget.used.load(Ordering::Acquire), 0);
    }

    fn blocked_reactor(
        reactor: &Arc<Poller>,
    ) -> (mpsc::Receiver<io::Result<usize>>, thread::JoinHandle<()>) {
        let reactor = reactor.clone();
        let (done, observed) = mpsc::channel();
        let waiter = thread::spawn(move || {
            let result = reactor.wait(&mut polling::Events::new(), None);
            let _ = done.send(result);
        });
        (observed, waiter)
    }

    fn assert_woke(
        reactor: &Poller,
        observed: mpsc::Receiver<io::Result<usize>>,
        waiter: thread::JoinHandle<()>,
    ) {
        let result = observed.recv_timeout(Duration::from_secs(2));
        if result.is_err() {
            // Release the test waiter before asserting a failed notification.
            reactor.notify().unwrap();
        }
        waiter.join().unwrap();
        assert!(result.expect("reactor wait was never notified").is_ok());
    }

    fn wait_until_stopped(worker: &AssetWorker, reactor: &Poller) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match worker.try_next() {
                Err(AccessError::Stopped) => return,
                Ok(None) | Err(AccessError::Busy) => {}
                other => panic!("unexpected exit state: {other:?}"),
            }
            assert!(
                Instant::now() < deadline,
                "worker exit did not become observable"
            );
            reactor
                .wait_deadline(&mut polling::Events::new(), deadline)
                .unwrap();
            // A timeout must not pass solely because the state changed while
            // the reactor was stranded without a completion/exit notification.
            assert!(
                Instant::now() < deadline,
                "worker exit notification timed out"
            );
        }
    }

    #[test]
    fn completed_read_wakes_indefinitely_waiting_reactor_without_descriptor_events() {
        for open in [false, true] {
            let reactor = Arc::new(Poller::new().unwrap());
            let (started, observed_read) = mpsc::channel();
            let (release, blocked) = mpsc::channel();
            let metadata = metadata_fixture();
            let worker = AssetWorker::with_loader(
                move |request| {
                    started.send(()).unwrap();
                    blocked.recv().unwrap();
                    Ok(match request {
                        Request::Open { .. } => Loaded::Metadata(metadata.clone()),
                        Request::Frame(request) => Loaded::Frame(png(request.spec), None),
                    })
                },
                reactor.clone(),
            )
            .unwrap();
            let request = if open {
                Request::Open {
                    tag: request(0, 0, 1, 64).tag,
                    source: 0,
                }
            } else {
                request(0, 0, 1, 64).into()
            };
            submit(&worker, request);
            observed_read.recv_timeout(Duration::from_secs(2)).unwrap();
            // Submission can legitimately leave Busy retry notifications. The
            // loader is now blocked, so drain those before testing publication.
            reactor
                .wait(&mut polling::Events::new(), Some(Duration::ZERO))
                .unwrap();
            let (observed, waiter) = blocked_reactor(&reactor);
            release.send(()).unwrap();
            assert_woke(&reactor, observed, waiter);
            assert_eq!(next(&worker).tag.sequence, 1);
        }
    }

    #[test]
    fn worker_exit_notifies_reactor_and_panics_become_stopped() {
        let reactor = Arc::new(Poller::new().unwrap());
        let (started, observed_read) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let worker = AssetWorker::with_notifier(
            move |_| {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                panic!("injected read failure");
            },
            reactor.clone(),
        )
        .unwrap();
        let shared = worker.shared.clone();
        let held = shared.state.lock().unwrap();
        let (observed, waiter) = blocked_reactor(&reactor);
        assert_eq!(
            worker.try_submit(request(0, 0, 1, 64)),
            Err(AccessError::Busy)
        );
        drop(held);
        submit(&worker, request(0, 0, 1, 64));
        observed_read.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_woke(&reactor, observed, waiter);
        // Deterministic regression: this wake was the legal Busy retry hint,
        // while the worker is still inside the blocked loader, not exiting.
        assert!(!shared.finished.load(Ordering::Acquire));
        assert!(matches!(worker.try_next(), Ok(None)));
        reactor
            .wait(&mut polling::Events::new(), Some(Duration::ZERO))
            .unwrap();
        let (observed, waiter) = blocked_reactor(&reactor);
        release.send(()).unwrap();
        assert_woke(&reactor, observed, waiter);
        // Poller permits spurious returns. Recheck the authoritative predicate
        // and wait again while panic reporting/unwinding is still in progress.
        wait_until_stopped(&worker, &reactor);
        assert_eq!(worker.reserved_bytes(), 0);
    }

    #[test]
    fn mutex_busy_keeps_reactor_retry_notification_without_idle_polling() {
        let reactor = Arc::new(Poller::new().unwrap());
        let worker = AssetWorker::with_notifier(|spec| Ok(png(spec)), reactor.clone()).unwrap();
        let shared = worker.shared.clone();
        let held = shared.state.lock().unwrap();
        // This worker has never received a request, so neither publication nor
        // exit can provide a notification. Busy must create its own retry token.
        assert!(matches!(worker.try_next(), Err(AccessError::Busy)));
        let (observed, waiter) = blocked_reactor(&reactor);
        assert_woke(&reactor, observed, waiter);
        drop(held);
        submit(&worker, request(0, 0, 1, 64));
        assert_eq!(next(&worker).tag.sequence, 1);
    }

    #[test]
    fn notification_failure_stops_worker_and_is_visible_without_panicking() {
        let worker = AssetWorker::with_reader(|spec| Ok(png(spec))).unwrap();
        assert!(!handle_notification(
            &worker.shared,
            Err(io::Error::other("injected notify failure"))
        ));
        worker.wake.unpark();
        assert!(matches!(
            worker.try_next(),
            Err(AccessError::NotificationFailed)
        ));
        assert_eq!(
            worker.try_submit(request(0, 0, 1, 64)),
            Err(AccessError::NotificationFailed)
        );
        wait_for(|| worker.shared.finished.load(Ordering::Acquire));
    }

    #[test]
    fn construction_does_not_open_missing_store() {
        let id = ArtifactId::parse(&"0".repeat(64)).unwrap();
        let worker = AssetWorker::spawn(
            PathBuf::from("/not-a-real-paneskin-cache-root"),
            id,
            Arc::new(Poller::new().unwrap()),
        )
        .unwrap();
        assert_eq!(worker.reserved_bytes(), 0);
        drop(worker);
    }
}
