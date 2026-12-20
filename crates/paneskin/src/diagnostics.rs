//! Private, bounded session diagnostics. Only typed metadata enters this logger.
//!
//! Filesystem work happens on the worker. There is no global subscriber and no
//! writer to stdout/stderr. Shutdown waits at most one second after application exit.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::process::{Resource, getrlimit};
use tracing::Dispatch;

const QUEUE_RECORDS: usize = 128;
pub(crate) const RECORD_BYTES: usize = 4096;
pub(crate) const SEGMENT_BYTES: u64 = 512 * 1024;
const MAX_SESSIONS: usize = 32;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct State {
    failed: AtomicBool,
    record_limited: AtomicBool,
    file_limited: AtomicBool,
    written: AtomicBool,
    dropped: AtomicU64,
}

pub(crate) struct Report {
    pub(crate) session_id: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) dropped: u64,
    pub(crate) failed: bool,
    pub(crate) timed_out: bool,
    pub(crate) record_limited: bool,
    pub(crate) file_limited: bool,
}

pub(crate) struct Diagnostics {
    dispatch: Option<Dispatch>,
    done: Receiver<()>,
    state: Arc<State>,
    path: Option<PathBuf>,
    session_id: String,
    sequence: AtomicU64,
}

pub(crate) fn default_log_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "paneskin")
        .map(|dirs| dirs.data_local_dir().join("logs"))
}

impl Diagnostics {
    pub(crate) fn start() -> Self {
        Self::start_in(default_log_dir())
    }

    fn start_in(directory: Option<PathBuf>) -> Self {
        let session_id = format!(
            "{:020}-{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            std::process::id(),
            NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
        );
        let state = Arc::new(State::default());
        let path = directory
            .as_ref()
            .map(|dir| dir.join(format!("session-{session_id}.0.jsonl")));
        let (sender, receiver) = mpsc::sync_channel(QUEUE_RECORDS);
        let (done_sender, done) = mpsc::sync_channel(1);
        let worker_state = state.clone();
        let worker_id = session_id.clone();
        let spawned = std::thread::Builder::new()
            .name("paneskin-logs".into())
            .spawn(move || {
                worker(directory, worker_id, receiver, &worker_state);
                let _ = done_sender.send(());
            });
        let dispatch = if spawned.is_ok() {
            let writer = QueueWriter {
                sender,
                state: state.clone(),
            };
            let subscriber = tracing_subscriber::fmt()
                .json()
                .flatten_event(true)
                .with_ansi(false)
                .with_target(false)
                .with_current_span(false)
                .with_span_list(false)
                .with_writer(move || writer.clone())
                .finish();
            Some(Dispatch::new(subscriber))
        } else {
            state.failed.store(true, Ordering::Relaxed);
            None
        };
        Self {
            dispatch,
            done,
            state,
            path,
            session_id,
            sequence: AtomicU64::new(0),
        }
    }

    fn with_sequence(&self, emit: impl FnOnce(u64)) {
        let Some(dispatch) = &self.dispatch else {
            return;
        };
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        tracing::dispatcher::with_default(dispatch, || emit(sequence));
    }

    pub(crate) fn session_started(&self) {
        self.record("session_started", None, None, None);
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn themed_session_started(
        &self,
        adapter: &'static str,
        theme: Option<&'static str>,
        surface: &'static str,
    ) {
        self.with_sequence(|sequence| {
            tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                event = "session_started", adapter, theme, surface);
        });
    }

    pub(crate) fn session_finished(
        &self,
        code: Option<i32>,
        signal: Option<i32>,
        terminal_hangup: bool,
    ) {
        self.with_sequence(|sequence| {
            tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                event = "session_finished", exit_code = code, signal,
                terminal_hangup = terminal_hangup.then_some(true));
        });
    }

    pub(crate) fn session_failed(&self, error: &io::Error) {
        self.record("session_failed", None, None, Some(error));
    }

    pub(crate) fn session_warning(
        &self,
        code: &'static str,
        next: &str,
        error: Option<&io::Error>,
    ) {
        self.record("session_warning", Some(code), Some(next), error);
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn theme_finished(
        &self,
        summary: &paneskin_runtime::OwnedSummary,
        theme: Option<&'static str>,
        surface: &'static str,
        terminal_acknowledgments: bool,
    ) {
        self.with_sequence(|sequence| {
            tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                event = "owned_preview_finished", theme, surface, terminal_acknowledgments,
                initial_rows = summary.initial_rows,
                initial_columns = summary.initial_columns,
                cell_width_px = summary.cell_width_px,
                cell_height_px = summary.cell_height_px,
                candidate_observed = summary.candidate_observed,
                fit_observed = summary.fit_observed,
                trust_observed = summary.trust_observed,
                probe_submitted = summary.probe_submitted,
                revoke_reason = summary.revoke_reason,
                metadata_loaded = summary.metadata_loaded,
                frame_ready = summary.frame_ready,
                animation_trial = summary.animation_trial,
                query_acknowledged = summary.query_acknowledged,
                allocation_acknowledged = summary.allocation_acknowledged,
                placement_acknowledged = summary.placement_acknowledged,
                badge_placements_acknowledged = summary.badge_placements_acknowledged,
                title_placements_acknowledged = summary.title_placements_acknowledged,
                badge_failure = summary.badge_failure.map(|failure| failure.stage()),
                badge_outcome = summary.badge_failure.and_then(|failure| failure.outcome()),
                title_failure = summary.title_failure.map(|failure| failure.stage()),
                title_outcome = summary.title_failure.and_then(|failure| failure.outcome()),
                title_required_columns = summary.title_width_rejected.map(|(required, _)| required),
                title_available_columns = summary.title_width_rejected.map(|(_, available)| available),
                copy_updates_acknowledged = summary.copy_updates_acknowledged,
                frame_updates_acknowledged = summary.frame_updates_acknowledged,
                frame_uploads_acknowledged = summary.frame_uploads_acknowledged,
                first_frame_selection_ms = summary.first_frame_selection_ms,
                last_frame_selection_ms = summary.last_frame_selection_ms,
                first_idle_sample_ms = summary.first_idle_sample_ms,
                preserved_output_batches = summary.preserved_output_batches,
                placements_acknowledged = summary.placements_acknowledged,
                removal_acknowledged = summary.removal_acknowledged,
                removal_barrier_observed = summary.removal_barrier_observed,
                tmux_placements_submitted = summary.tmux_placements_submitted,
                tmux_copy_updates_submitted = summary.tmux_copy_updates_submitted,
                tmux_badge_placements_submitted = summary.tmux_badge_placements_submitted,
                tmux_title_placements_submitted = summary.tmux_title_placements_submitted,
                tmux_frames_submitted = summary.tmux_frames_submitted,
                tmux_replays_submitted = summary.tmux_replays_submitted,
                tmux_removals_submitted = summary.tmux_removals_submitted,
                tmux_route_lost = summary.tmux_route_lost,
                elapsed_ms = summary.elapsed_ms,
                primary_screen_observed = summary.primary_screen_observed,
                first_alternate_screen_ms = summary.first_alternate_screen_ms,
                first_tmux_placement_ms = summary.first_tmux_placement_ms,
                first_tmux_removal_ms = summary.first_tmux_removal_ms,
                first_tmux_recovery_ms = summary.first_tmux_recovery_ms,
                transitions_dropped = summary.transitions_dropped(),
                visible_pixels_verified = false);
            if let (Some((width_px, height_px)), Some((columns, rows))) =
                (summary.last_hero_pixels, summary.last_hero_cells)
            {
                let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
                tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                    event = "owned_hero_placement", surface, width_px, height_px, columns, rows);
            }
            for stats in summary.capture_rejections() {
                let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
                tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                    event = "tmux_capture_rejections", reason = stats.reason, count = stats.count,
                    first_ms = stats.first_ms, last_ms = stats.last_ms);
            }
            for (elapsed_ms, state, detail) in summary.transitions() {
                let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
                tracing::info!(schema_version = 1, session_id = %self.session_id, sequence,
                    event = "owned_preview_transition", surface, elapsed_ms, state, detail);
            }
        });
    }

    pub(crate) fn command_result(
        &self,
        action: &'static str,
        theme: &'static str,
        code: &'static str,
        detail: Option<&str>,
    ) {
        self.with_sequence(|sequence| {
            // JSON escaping can expand each control byte up to six times.
            let detail = detail.map(|text| text.chars().take(512).collect::<String>());
            macro_rules! emit {
                ($level:expr) => {
                    tracing::event!($level, schema_version = 1, session_id = %self.session_id,
                        sequence, event = "command_result", action, theme, code,
                        detail = detail.as_deref());
                };
            }
            if detail.is_some() {
                emit!(tracing::Level::ERROR);
            } else {
                emit!(tracing::Level::INFO);
            }
        });
    }

    fn record(
        &self,
        event: &'static str,
        code: Option<&'static str>,
        next: Option<&str>,
        error: Option<&io::Error>,
    ) {
        self.with_sequence(|sequence| {
            // Keep only static labels and typed fields. Error text can contain application data.
            let context = error
                .and_then(io::Error::get_ref)
                .and_then(|source| source.downcast_ref::<paneskin_runtime::SessionIoError>());
            let operation = context.map(|e| e.operation);
            let monitor = context.and_then(|e| e.monitor_status);
            let source = context.map(|e| &e.source).or(error);
            let error_kind = source.map(|e| format!("{:?}", e.kind()));
            let os_code = source.and_then(io::Error::raw_os_error);
            macro_rules! emit {
                ($level:expr) => {
                    tracing::event!($level, schema_version = 1, session_id = %self.session_id,
                        sequence, event, code, next, operation,
                        error_kind = error_kind.as_deref(), os_code,
                        monitor_exit_code = monitor.and_then(|status| status.code()),
                        monitor_signal = monitor.and_then(|status| status.signal()));
                };
            }
            if code.is_some() {
                emit!(tracing::Level::WARN);
            } else if error.is_some() {
                emit!(tracing::Level::ERROR);
            } else {
                emit!(tracing::Level::INFO);
            }
        });
    }

    pub(crate) fn finish(mut self) -> Report {
        self.dispatch.take();
        let completion = self.done.recv_timeout(SHUTDOWN_WAIT);
        Report {
            session_id: self.session_id,
            path: self
                .state
                .written
                .load(Ordering::Acquire)
                .then(|| self.path.clone())
                .flatten(),
            dropped: self.state.dropped.load(Ordering::Relaxed),
            failed: completion.is_err() || self.state.failed.load(Ordering::Relaxed),
            timed_out: matches!(completion, Err(mpsc::RecvTimeoutError::Timeout)),
            record_limited: self.state.record_limited.load(Ordering::Relaxed),
            file_limited: self.state.file_limited.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone)]
struct QueueWriter {
    sender: SyncSender<Vec<u8>>,
    state: Arc<State>,
}

impl Write for QueueWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > RECORD_BYTES {
            self.state.dropped.fetch_add(1, Ordering::Relaxed);
            self.state.record_limited.store(true, Ordering::Relaxed);
            return Ok(bytes.len());
        }
        match self.sender.try_send(bytes.to_vec()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.state.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.state.dropped.fetch_add(1, Ordering::Relaxed);
                self.state.failed.store(true, Ordering::Relaxed);
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn worker(
    directory: Option<PathBuf>,
    session_id: String,
    records: Receiver<Vec<u8>>,
    state: &State,
) {
    let mut storage = directory
        .ok_or_else(|| io::Error::other("no log directory"))
        .and_then(|dir| Storage::open(dir, session_id));
    if storage.is_err() {
        state.failed.store(true, Ordering::Relaxed);
    }
    // Keep the lease until shutdown, but stop writing after the first
    // error. Continue draining the bounded queue and count unsaved records.
    let mut writable = storage.as_mut().ok();
    for record in records {
        if let Some(log) = &mut writable {
            match log.write(&record) {
                Ok(()) => {
                    state.written.store(true, Ordering::Release);
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                    state.file_limited.store(true, Ordering::Relaxed);
                }
                Err(_) => state.failed.store(true, Ordering::Relaxed),
            }
            writable = None;
        }
        state.dropped.fetch_add(1, Ordering::Relaxed);
    }
    if let Ok(storage) = &mut storage
        && storage.file.flush().is_err()
    {
        state.failed.store(true, Ordering::Relaxed);
    }
}

struct Storage {
    directory: PathBuf,
    prefix: String,
    _lease: File,
    file: File,
    segment: u8,
    bytes: u64,
    file_limit: Option<u64>,
}

impl Storage {
    fn open(directory: PathBuf, session_id: String) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        if fs::symlink_metadata(&directory)?.file_type().is_symlink() {
            return Err(io::Error::other("log directory must not be a symlink"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        let catalog = private_file(&directory.join(".catalog.lock"), false)?;
        catalog.lock()?;
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(prefix) = name.strip_suffix(".lock")
                && valid_prefix(prefix)
                && entry.file_type()?.is_file()
            {
                sessions.push(prefix.to_owned());
            }
        }
        sessions.sort();
        while sessions.len() >= MAX_SESSIONS {
            let mut removed = false;
            for index in 0..sessions.len() {
                let prefix = &sessions[index];
                let lease = private_file(&directory.join(format!("{prefix}.lock")), false)?;
                if lease.try_lock().is_err() {
                    continue;
                }
                for segment in 0..2 {
                    let path = directory.join(format!("{prefix}.{segment}.jsonl"));
                    match fs::remove_file(path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                fs::remove_file(directory.join(format!("{prefix}.lock")))?;
                sessions.remove(index);
                removed = true;
                break;
            }
            if !removed {
                return Err(io::Error::other("all log retention slots active"));
            }
        }
        let prefix = format!("session-{session_id}");
        let lease_path = directory.join(format!("{prefix}.lock"));
        let lease = private_file(&lease_path, true)?;
        lease.lock()?;
        let file = private_file(&directory.join(format!("{prefix}.0.jsonl")), true)?;
        drop(catalog);
        Ok(Self {
            directory,
            prefix,
            _lease: lease,
            file,
            segment: 0,
            bytes: 0,
            file_limit: getrlimit(Resource::Fsize).current,
        })
    }

    fn write(&mut self, record: &[u8]) -> io::Result<()> {
        if self.bytes + record.len() as u64 > SEGMENT_BYTES {
            self.segment ^= 1;
            let path = self
                .directory
                .join(format!("{}.{}.jsonl", self.prefix, self.segment));
            self.file = private_file(&path, false)?;
            self.file.set_len(0)?;
            self.bytes = 0;
        }
        // A write beyond RLIMIT_FSIZE can deliver SIGXFSZ to the whole
        // process. Stop before a partial JSON line, even in the log worker.
        let end = self.bytes + record.len() as u64;
        if self.file_limit.is_some_and(|limit| end > limit) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.file.write_all(record)?;
        self.bytes = end;
        Ok(())
    }
}

pub(crate) fn valid_prefix(prefix: &str) -> bool {
    prefix.strip_prefix("session-").is_some_and(|id| {
        !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-')
    })
}

fn private_file(path: &Path, create_new: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create_new {
        options.create_new(true);
    } else {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_metadata_is_json_and_contains_no_process_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Diagnostics::start_in(Some(dir.path().into()));
        logs.session_started();
        logs.session_failed(&io::Error::from_raw_os_error(libc::ENOENT));
        logs.session_finished(Some(23), None, false);
        let report = logs.finish();
        assert!(!report.failed);
        let content = fs::read_to_string(report.path.unwrap()).unwrap();
        assert_eq!(content.lines().count(), 3);
        for (sequence, line) in content.lines().enumerate() {
            let record: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(record["schema_version"], 1);
            assert_eq!(record["sequence"], sequence as u64);
            assert!(record["session_id"].is_string());
            assert!(record["event"].is_string());
        }
        let records: Vec<serde_json::Value> = content
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[0]["level"], "INFO");
        assert!(records[0].get("error_kind").is_none());
        assert_eq!(records[1]["level"], "ERROR");
        assert_eq!(records[1]["error_kind"], "NotFound");
        assert_eq!(records[1]["os_code"], libc::ENOENT);
        assert!(content.contains("session_started") && content.contains("session_failed"));
        assert!(
            !content.contains("argv")
                && !content.contains("environment")
                && !content.contains("message")
        );
    }

    #[test]
    fn session_errors_keep_operation_errno_and_monitor_status_without_error_text() {
        use paneskin_runtime::SessionIoError;
        use std::process::ExitStatus;

        let dir = tempfile::tempdir().unwrap();
        let logs = Diagnostics::start_in(Some(dir.path().into()));
        for raw in [libc::SIGHUP, 23 << 8] {
            logs.session_failed(&io::Error::other(SessionIoError {
                operation: "receive application status",
                source: io::Error::other("PRIVATE_ERROR_SENTINEL"),
                monitor_status: Some(ExitStatus::from_raw(raw)),
                restore_error: None,
            }));
        }
        logs.session_warning(
            "PS_TERMINAL_RESTORE_FAILED",
            crate::RESTORE_ACTION,
            Some(&io::Error::other(SessionIoError {
                operation: "restore terminal",
                source: io::Error::from_raw_os_error(libc::EIO),
                monitor_status: None,
                restore_error: None,
            })),
        );
        logs.session_warning(
            "PS_GRAPHICS_UNAVAILABLE",
            "check terminal capabilities",
            None,
        );
        let content = fs::read_to_string(logs.finish().path.unwrap()).unwrap();
        assert!(!content.contains("PRIVATE_ERROR_SENTINEL"));
        let records: Vec<serde_json::Value> = content
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[0]["operation"], "receive application status");
        assert_eq!(records[2]["next"], crate::RESTORE_ACTION);
        assert_eq!(records[0]["monitor_signal"], libc::SIGHUP);
        assert!(records[0].get("monitor_exit_code").is_none());
        assert_eq!(records[1]["monitor_exit_code"], 23);
        assert!(records[1].get("monitor_signal").is_none());
        assert_eq!(records[2]["level"], "WARN");
        assert_eq!(records[2]["code"], "PS_TERMINAL_RESTORE_FAILED");
        assert_eq!(records[2]["operation"], "restore terminal");
        assert_eq!(records[2]["os_code"], libc::EIO);
        assert_eq!(records[3]["level"], "WARN");
        assert!(records[3].get("error_kind").is_none());
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn tmux_stats_identify_submissions_and_ack_policy() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Diagnostics::start_in(Some(dir.path().into()));
        let mut summary = paneskin_runtime::OwnedSummary::default();
        summary.tmux_placements_submitted = 2;
        summary.tmux_copy_updates_submitted = 12;
        summary.tmux_badge_placements_submitted = 3;
        summary.tmux_title_placements_submitted = 1;
        summary.animation_trial = true;
        summary.tmux_frames_submitted = 50;
        summary.tmux_replays_submitted = 1;
        summary.tmux_removals_submitted = 2;
        summary.tmux_route_lost = true;
        summary.badge_failure = Some(paneskin_runtime::OverlayFailure::ImageLease);
        logs.theme_finished(&summary, Some("test-theme"), "tmux", false);
        let content = fs::read_to_string(logs.finish().path.unwrap()).unwrap();
        let record: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(record["event"], "owned_preview_finished");
        assert_eq!(record["theme"], "test-theme");
        assert_eq!(record["surface"], "tmux");
        assert_eq!(record["terminal_acknowledgments"], false);
        assert_eq!(record["tmux_placements_submitted"], 2);
        assert_eq!(record["tmux_copy_updates_submitted"], 12);
        assert_eq!(record["tmux_badge_placements_submitted"], 3);
        assert_eq!(record["tmux_title_placements_submitted"], 1);
        assert_eq!(record["animation_trial"], true);
        assert_eq!(record["tmux_frames_submitted"], 50);
        assert_eq!(record["tmux_replays_submitted"], 1);
        assert_eq!(record["tmux_removals_submitted"], 2);
        assert_eq!(record["tmux_route_lost"], true);
        assert_eq!(record["badge_failure"], "image_lease");
        assert!(record.get("badge_outcome").is_none());
    }

    #[test]
    fn saturated_queue_drops_without_waiting_and_bounds_record_size() {
        let state = Arc::new(State::default());
        let (sender, _receiver) = mpsc::sync_channel(1);
        let mut writer = QueueWriter {
            sender,
            state: state.clone(),
        };
        writer.write_all(b"first\n").unwrap();
        writer.write_all(b"second\n").unwrap();
        writer.write_all(&vec![0; RECORD_BYTES + 1]).unwrap();
        assert_eq!(state.dropped.load(Ordering::Relaxed), 2);
        assert!(state.record_limited.load(Ordering::Relaxed));
    }

    #[test]
    fn filesystem_failure_is_reported_after_session() {
        let dir = tempfile::tempdir().unwrap();
        let not_a_directory = dir.path().join("file");
        fs::write(&not_a_directory, b"existing").unwrap();
        let logs = Diagnostics::start_in(Some(not_a_directory));
        logs.session_started();
        let report = logs.finish();
        assert!(report.failed);
        assert!(!report.timed_out);
        assert!(report.path.is_none());
    }

    #[test]
    fn active_retention_slots_fail_open_without_deleting_active_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let active: Vec<_> = (0..MAX_SESSIONS)
            .map(|id| Storage::open(dir.path().into(), format!("{id:04}-1-0")).unwrap())
            .collect();
        let logs = Diagnostics::start_in(Some(dir.path().into()));
        logs.session_started();
        let report = logs.finish();
        assert!(report.failed);
        assert!(report.path.is_none());
        for storage in active {
            assert!(dir.path().join(format!("{}.lock", storage.prefix)).exists());
        }
    }

    #[test]
    fn blocked_filesystem_worker_cannot_block_start_or_shutdown_indefinitely() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = private_file(&dir.path().join(".catalog.lock"), false).unwrap();
        catalog.lock().unwrap();
        let logs = Diagnostics::start_in(Some(dir.path().into()));
        logs.session_started();
        let started = std::time::Instant::now();
        let report = logs.finish();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(report.failed);
        assert!(report.timed_out);
        assert!(report.path.is_none());
        drop(catalog);
    }

    #[test]
    fn rotation_and_retention_are_bounded_and_active_logs_survive() {
        let dir = tempfile::tempdir().unwrap();
        let active = Storage::open(dir.path().into(), "0000-1-0".into()).unwrap();
        for id in 1..MAX_SESSIONS + 4 {
            let mut storage = Storage::open(dir.path().into(), format!("{id:04}-1-0")).unwrap();
            let record = vec![b'x'; RECORD_BYTES];
            for _ in 0..(SEGMENT_BYTES as usize / RECORD_BYTES * 3) {
                storage.write(&record).unwrap();
            }
        }
        assert!(dir.path().join(format!("{}.lock", active.prefix)).exists());
        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".lock")
                    && !e.file_name().to_string_lossy().starts_with('.'))
                .count(),
            MAX_SESSIONS
        );
        let bytes: u64 = entries
            .iter()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl"))
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert!(bytes <= MAX_SESSIONS as u64 * 2 * SEGMENT_BYTES);
        for entry in entries {
            if entry.path().extension().is_some_and(|x| x == "jsonl") {
                assert!(entry.metadata().unwrap().len() <= SEGMENT_BYTES);
            }
        }
    }
}
