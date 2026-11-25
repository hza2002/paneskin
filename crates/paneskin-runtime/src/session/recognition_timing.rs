//! Test-only Session I/O primitive replay. No live adapter or display authority.
use super::*;
use crate::observation::{PredictionView, TerminalObservation};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

#[derive(Clone, Copy, Debug)]
enum App {
    Claude,
    Codex,
}
impl App {
    fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "OpenAI Codex",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unavailable,
    Absent,
    Ambiguous,
    Tentative,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Candidate {
    state: State,
    title_rect: Option<[u16; 4]>,
}
impl Candidate {
    fn state(state: State) -> Self {
        Self {
            state,
            title_rect: None,
        }
    }
}
// All coordinates below are cell indices from the mature model. We never
// reconstruct cells from text_rows or infer widths from Rust string indices.
fn text_end(
    view: &PredictionView<'_>,
    row: u16,
    column: u16,
    text: &str,
    fold: bool,
) -> Option<u16> {
    let mut column = column;
    for ch in text.chars() {
        let cell = view.cell(row, column)?;
        let mut encoded = [0; 4];
        let expected = ch.encode_utf8(&mut encoded);
        if cell.width != 1
            || !(if fold {
                cell.text.eq_ignore_ascii_case(expected)
            } else {
                cell.text == expected
            })
        {
            return None;
        }
        column = column.checked_add(1)?;
    }
    Some(column)
}
fn matches(view: &PredictionView<'_>, row: u16, column: u16, text: &str, fold: bool) -> bool {
    text_end(view, row, column, text, fold).is_some()
}
fn find(view: &PredictionView<'_>, row: u16, text: &str) -> Option<u16> {
    (0..view.columns()).find(|&col| matches(view, row, col, text, true))
}
fn blank(view: &PredictionView<'_>, row: u16, start: u16, nbsp: bool) -> bool {
    (start..view.columns()).all(|col| {
        view.cell(row, col)
            .is_some_and(|c| c.width == 1 && (c.text == " " || (nbsp && c.text == "\u{a0}")))
    })
}
fn first(view: &PredictionView<'_>, row: u16) -> Option<u16> {
    (0..view.columns()).find(|&col| {
        view.cell(row, col)
            .is_some_and(|c| c.width != 1 || c.text != " ")
    })
}
fn has(view: &PredictionView<'_>, text: &str) -> bool {
    (0..view.rows()).any(|row| find(view, row, text).is_some())
}
fn separator(view: &PredictionView<'_>, row: u16) -> bool {
    let mut count = 0;
    for col in 0..view.columns() {
        let Some(cell) = view.cell(row, col) else {
            return false;
        };
        if cell.width != 1 || !matches!(cell.text, " " | "─") {
            return false;
        }
        count += usize::from(cell.text == "─");
    }
    count > 0
}
fn recognize(app: App, model: &TerminalObservation) -> Candidate {
    let Some(view) = model.view() else {
        return Candidate::state(State::Unavailable);
    };
    if !view.alternate() {
        return Candidate::state(State::Absent);
    }
    if has(&view, "Accessing workspace:") || has(&view, "Yes, I trust this folder") {
        return Candidate::state(State::Absent);
    }
    let menu = has(&view, "transcript")
        && has(&view, "close")
        && (0..view.rows()).any(|row| {
            find(&view, row, "shortcuts").is_some() && find(&view, row, "for shortcuts").is_none()
        });
    if menu {
        return Candidate::state(State::Absent);
    }
    let mut header = None;
    for row in 0..view.rows() {
        let candidate = match app {
            App::Codex => first(&view, row).and_then(|col| {
                text_end(&view, row, col, ">_ OpenAI Codex (v0.167.1)", false)
                    .is_some_and(|end| blank(&view, row, end, false))
                    .then_some([col + 3, row, 12, 1])
            }),
            App::Claude => text_end(&view, row, 0, " ▐▛███▛█   Claude Code v2.1.311", false)
                .is_some_and(|end| blank(&view, row, end, false))
                .then_some([11, row, 11, 1]),
        };
        if let Some(rect) = candidate {
            if header.is_some() {
                return Candidate::state(State::Ambiguous);
            }
            header = Some(rect);
        }
    }
    let Some(rect) = header else {
        return Candidate::state(State::Absent);
    };
    let row = rect[1];
    if row >= 8 {
        return Candidate::state(State::Absent);
    }
    let context = match app {
        App::Codex => {
            let directory = (row + 1..(row + 5).min(view.rows())).any(|r| {
                first(&view, r).is_some_and(|col| {
                    matches(&view, r, col, "/", false)
                        && (col + 1..view.columns()).any(|c| matches(&view, r, c, "/", false))
                })
            });
            let prompt = (view.rows().saturating_sub(6)..view.rows()).any(|r| {
                first(&view, r)
                    .is_some_and(|col| matches(&view, r, col, "› Ask Codex to do anything", false))
            });
            directory && prompt && find(&view, view.rows() - 1, "? for shortcuts").is_some()
        }
        App::Claude => {
            let logo = row + 2 < view.rows()
                && matches(&view, row + 1, 0, "▝▜██████▀", false)
                && matches(&view, row + 2, 0, " ▝▝   ▝▝", false)
                && matches(&view, row + 2, 11, "/", false);
            let prompt = (view.rows().saturating_sub(6)..view.rows()).any(|r| {
                r > 0
                    && r + 1 < view.rows()
                    && matches(&view, r, 0, "❯", false)
                    && blank(&view, r, 1, true)
                    && separator(&view, r - 1)
                    && separator(&view, r + 1)
            });
            logo && prompt && find(&view, view.rows() - 1, "shift+tab to cycle").is_some()
        }
    };
    if context
        && (!model.is_ground()
            || model.synchronized_update() != crate::framing::SynchronizedUpdate::Disabled)
    {
        Candidate::state(State::Unavailable)
    } else if context {
        Candidate {
            state: State::Tentative,
            title_rect: Some(rect),
        }
    } else {
        Candidate::state(State::Absent)
    }
}
#[derive(Clone, Copy, Debug)]
enum Point {
    ReceivedOriginal,
    WrittenApplication,
    Resize,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Counts {
    received_original_bytes: u64,
    written_application_bytes: u64,
}
#[derive(Clone, Copy, Debug)]
struct Sample {
    step: usize,
    point: Point,
    counts: Counts,
    epoch: u64,
    received: Candidate,
    written: Candidate,
}
struct Replay {
    app: App,
    observation: OutputObservation,
    counts: Counts,
    queue: VecDeque<u8>,
    writer: TerminalWriter,
    source: UnixStream,
    input: UnixStream,
    sink: UnixStream,
    output: UnixStream,
    displayed: Vec<u8>,
    samples: Vec<Sample>,
    read_elapsed: Duration,
    write_elapsed: Duration,
}
fn sample(
    app: App,
    observation: &OutputObservation,
    counts: Counts,
    point: Point,
    samples: &mut Vec<Sample>,
) {
    assert!(samples.len() < 8192, "bounded timing trace");
    let unavailable = Candidate::state(State::Unavailable);
    samples.push(Sample {
        step: samples.len(),
        point,
        counts,
        epoch: observation.received.status().epoch,
        received: if matches!(point, Point::Resize) {
            unavailable
        } else {
            recognize(app, &observation.received)
        },
        written: if matches!(point, Point::Resize) {
            unavailable
        } else {
            recognize(app, &observation.committed)
        },
    });
}
impl Replay {
    fn new(app: App, rows: u16, columns: u16) -> Self {
        let (source, input) = UnixStream::pair().unwrap();
        let (sink, output) = UnixStream::pair().unwrap();
        source
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        input.set_nonblocking(true).unwrap();
        sink.set_nonblocking(true).unwrap();
        output
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        Self {
            app,
            observation: OutputObservation {
                received: TerminalObservation::new(rows, columns),
                committed: TerminalObservation::new(rows, columns),
            },
            counts: Counts::default(),
            queue: VecDeque::with_capacity(CAPACITY),
            writer: TerminalWriter::default(),
            source,
            input,
            sink,
            output,
            displayed: Vec::new(),
            samples: Vec::new(),
            read_elapsed: Duration::ZERO,
            write_elapsed: Duration::ZERO,
        }
    }
    fn receive(&mut self, data: &[u8], immediate: bool) {
        for chunk in data.chunks(1024) {
            self.source.write_all(chunk).unwrap();
            let mut received = 0;
            while received < chunk.len() {
                let before = self.counts.received_original_bytes;
                let Self {
                    app,
                    observation,
                    counts,
                    queue,
                    samples,
                    read_elapsed,
                    ..
                } = self;
                let n = read_queue(self.input.as_raw_fd(), queue, |bytes| {
                    counts.received_original_bytes += bytes.len() as u64;
                    observation
                        .received
                        .advance_with_clock(bytes, || *read_elapsed);
                    sample(*app, observation, *counts, Point::ReceivedOriginal, samples);
                })
                .unwrap()
                .expect("source packet was queued");
                assert!(n > 0);
                assert_eq!(self.counts.received_original_bytes - before, n as u64);
                received += n;
                assert_eq!(
                    self.observation.received.status().observed_bytes,
                    self.counts.received_original_bytes
                );
                if immediate {
                    self.drain(usize::MAX);
                }
            }
        }
    }
    fn write_once(&mut self, limit: usize) {
        let before = self.counts.written_application_bytes;
        let Self {
            app,
            observation,
            counts,
            queue,
            writer,
            samples,
            write_elapsed,
            ..
        } = self;
        writer
            .write_once(
                queue,
                GraphicsAdmission::Closed,
                |bytes| raw_write(self.sink.as_raw_fd(), &bytes[..bytes.len().min(limit)]),
                |bytes| {
                    counts.written_application_bytes += bytes.len() as u64;
                    observation
                        .committed
                        .advance_with_clock(bytes, || *write_elapsed);
                    sample(
                        *app,
                        observation,
                        *counts,
                        Point::WrittenApplication,
                        samples,
                    );
                },
            )
            .result()
            .unwrap();
        let written = (self.counts.written_application_bytes - before) as usize;
        assert!(written > 0, "controlled sink should accept bytes");
        let mut actual = vec![0; written];
        self.output.read_exact(&mut actual).unwrap();
        self.displayed.extend(actual);
        assert_eq!(
            self.observation.committed.status().observed_bytes,
            self.counts.written_application_bytes
        );
    }
    fn drain(&mut self, limit: usize) {
        while !self.queue.is_empty() {
            self.write_once(limit);
        }
    }
    fn blocked(&mut self, kind: io::ErrorKind) {
        let before = self.counts;
        let length = self.queue.len();
        self.writer
            .write_once(
                &mut self.queue,
                GraphicsAdmission::Closed,
                |_| Err(kind.into()),
                |_| panic!("failed write cannot advance observers"),
            )
            .result()
            .unwrap();
        assert_eq!(self.counts, before);
        assert_eq!(self.queue.len(), length);
    }
    fn resize(&mut self, rows: u16, columns: u16) {
        self.observation.resize(rows, columns);
        sample(
            self.app,
            &self.observation,
            self.counts,
            Point::Resize,
            &mut self.samples,
        );
    }
}
fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixture(app: App, case: &str, immediate: bool, end: usize) -> (Replay, Vec<u8>, String) {
    let path = root()
        .join("docs/evidence/cli-observation-fixtures")
        .join(app.name())
        .join(format!("{case}.events.json"));
    let raw = std::fs::read(path).unwrap();
    let sha = format!("{:x}", Sha256::digest(&raw));
    let events: Vec<Value> = serde_json::from_slice(&raw).unwrap();
    let mut replay = None;
    let mut original = Vec::new();
    for event in events.iter().take(end) {
        match event["kind"].as_str().unwrap() {
            "resize" => {
                let rows = event["rows"].as_u64().unwrap() as u16;
                let cols = event["columns"].as_u64().unwrap() as u16;
                if let Some(replay) = &mut replay {
                    Replay::resize(replay, rows, cols);
                } else {
                    replay = Some(Replay::new(app, rows, cols));
                }
            }
            "output" => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(event["base64"].as_str().unwrap())
                    .unwrap();
                original.extend_from_slice(&bytes);
                assert!(original.len() < CAPACITY);
                let replay = replay.as_mut().unwrap();
                replay.receive(&bytes, immediate);
                if !immediate {
                    replay.blocked(io::ErrorKind::WouldBlock);
                }
            }
            "scripted_action" | "synthetic_terminal_reply" | "stop" => {}
            _ => panic!("unsupported fixture event"),
        }
    }
    (replay.unwrap(), original, sha)
}
fn sample_json(sample: &Sample) -> Value {
    json!({
        "step": sample.step,
        "point": format!("{:?}", sample.point),
        "received_original_bytes": sample.counts.received_original_bytes,
        "written_application_bytes": sample.counts.written_application_bytes,
        "geometry_epoch": sample.epoch,
        "received_candidate": format!("{:?}", sample.received.state),
        "received_title_rect": sample.received.title_rect,
        "written_candidate": format!("{:?}", sample.written.state),
        "written_title_rect": sample.written.title_rect,
        "target_authority": false,
    })
}
fn summary(replay: &Replay, case: &str, schedule: &str, source_sha: &str) -> Value {
    let provenance: Value = serde_json::from_slice(
        &std::fs::read(root().join("docs/evidence/source-provenance-2026-11-12/results.json"))
            .unwrap(),
    )
    .unwrap();
    let source_case = provenance["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["application"] == replay.app.name() && value["case"] == case)
        .unwrap();
    assert_eq!(source_case["source_events_sha256"], source_sha);
    let first = replay
        .samples
        .iter()
        .find(|sample| sample.received.state == State::Tentative);
    let mut possibilities = Vec::new();
    if let Some(sample) = first {
        for finding in source_case["provenance"]["matches"].as_array().unwrap() {
            if finding["needle"] != replay.app.title() {
                continue;
            }
            let start = finding["source_range"]["start"].as_u64().unwrap();
            let end = finding["source_range"]["end_exclusive"].as_u64().unwrap();
            if end > sample.counts.received_original_bytes {
                continue;
            }
            let relation = if end <= sample.counts.written_application_bytes {
                "fully_written"
            } else if start >= sample.counts.written_application_bytes {
                "not_started"
            } else {
                "partially_written"
            };
            possibilities.push(json!({
                "source_range": finding["source_range"],
                "relation_to_transparent_written_prefix": relation,
                "header_attribution_proven": false,
            }));
        }
    }
    let transitions: Vec<_> = replay
        .samples
        .iter()
        .enumerate()
        .filter(|(index, sample)| {
            *index == 0 || matches!(sample.point, Point::Resize) || {
                let previous = &replay.samples[index - 1];
                previous.received != sample.received || previous.written != sample.written
            }
        })
        .map(|(_, sample)| sample_json(sample))
        .collect();
    json!({
        "application": replay.app.name(),
        "case": case,
        "source_events_sha256": source_sha,
        "schedule": schedule,
        "io_steps": replay.samples.len(),
        "final_received_original_bytes": replay.counts.received_original_bytes,
        "final_written_application_bytes": replay.counts.written_application_bytes,
        "first_received_tentative": first.map(sample_json),
        "first_written_tentative": replay.samples.iter()
            .find(|sample| sample.written.state == State::Tentative).map(sample_json),
        "possible_historical_brand_ranges_at_first_received_tentative": possibilities,
        "state_transitions": transitions,
        "source_binding": "unknown",
        "writer_count_semantics": "transparent application bytes only; not a permanent source frontier",
    })
}
#[test]
fn controlled_real_fixture_recognition_timing() {
    let mut rows = Vec::new();
    for (app, case) in [
        (App::Claude, "main-resize-exit"),
        (App::Codex, "main-menu-resize-exit"),
    ] {
        for immediate in [true, false] {
            let (mut replay, original, sha) = fixture(app, case, immediate, usize::MAX);
            if !immediate {
                assert_eq!(replay.counts.written_application_bytes, 0);
            }
            replay.drain(1024);
            assert_eq!(replay.displayed, original);
            assert_eq!(replay.counts.received_original_bytes, original.len() as u64);
            assert_eq!(
                replay.counts.written_application_bytes,
                original.len() as u64
            );
            assert!(
                replay
                    .samples
                    .iter()
                    .any(|sample| sample.received.state == State::Tentative),
                "recorded profile must actually be recognized: {:?}, immediate={} final_received={:?} ground={} sync={:?}",
                app,
                immediate,
                replay.observation.received.status(),
                replay.observation.received.is_ground(),
                replay.observation.received.synchronized_update()
            );
            for sample in &replay.samples {
                assert!(
                    sample.counts.written_application_bytes
                        <= sample.counts.received_original_bytes
                );
            }
            rows.push(summary(
                &replay,
                case,
                if immediate {
                    "drain_after_each_controlled_read"
                } else {
                    "hold_all_output_until_recording_end"
                },
                &sha,
            ));
        }
    }
    let report = json!({
        "scope": "Session I/O primitives controlled replay, not live Session",
        "input": "reviewed TUI output only; no running TUI/terminal feedback",
        "read_packet_limit": 1024,
        "clock": "injected zero elapsed; not a latency measurement",
        "source_binding": "unknown",
        "candidate_meaning": "tentative predicted profile only; initial/parser/Unicode uncertainty is retained",
        "target_authority": false,
        "graphics_or_replacement": false,
        "rows": rows,
    });
    println!(
        "recognition timing: {}",
        json!({"replays":4,"target_authority":false})
    );
    if let Some(path) = std::env::var_os("PANESKIN_RECOGNITION_TIMING_RESULT") {
        use std::os::unix::fs::OpenOptionsExt;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap();
        serde_json::to_writer_pretty(&mut output, &report).unwrap();
        output.write_all(b"\n").unwrap();
    }
}
#[test]
fn protected_menu_and_transcript_brands_are_not_candidates() {
    let (menu, _, _) = fixture(App::Codex, "main-menu-resize-exit", true, 127);
    assert_eq!(
        recognize(App::Codex, &menu.observation.received).state,
        State::Absent
    );
    let (body, _, _) = fixture(App::Codex, "brand-reply", true, 208);
    assert_eq!(
        recognize(App::Codex, &body.observation.received).state,
        State::Absent
    );
    let (trust, _, _) = fixture(App::Claude, "main-resize-exit", true, 13);
    assert_ne!(
        recognize(App::Claude, &trust.observation.received).state,
        State::Tentative
    );
}
#[test]
fn actual_partial_writes_and_failed_attempts_preserve_independent_counts() {
    let mut replay = Replay::new(App::Codex, 24, 80);
    replay.receive(b"AB", false);
    replay.blocked(io::ErrorKind::WouldBlock);
    replay.blocked(io::ErrorKind::Interrupted);
    let counts = replay.counts;
    let queued = replay.queue.clone();
    for zero in [true, false] {
        let error = replay
            .writer
            .write_once(
                &mut replay.queue,
                GraphicsAdmission::Closed,
                |_| {
                    if zero {
                        Ok(0)
                    } else {
                        Err(io::ErrorKind::BrokenPipe.into())
                    }
                },
                |_| panic!("no successful bytes"),
            )
            .result()
            .unwrap_err();
        assert_eq!(
            error.kind(),
            if zero {
                io::ErrorKind::WriteZero
            } else {
                io::ErrorKind::BrokenPipe
            }
        );
        assert_eq!(replay.counts, counts);
        assert_eq!(replay.queue, queued);
    }
    assert_eq!(
        read_queue(replay.input.as_raw_fd(), &mut replay.queue, |_| panic!(
            "empty source"
        ))
        .unwrap(),
        None
    );
    replay.write_once(1);
    assert_eq!(replay.counts.written_application_bytes, 1);
    assert_eq!(replay.queue, VecDeque::from(b"B".to_vec()));
    replay.write_once(1);
    assert_eq!(replay.displayed, b"AB");
    assert_eq!(
        replay.counts,
        Counts {
            received_original_bytes: 2,
            written_application_bytes: 2
        }
    );
}
#[test]
fn prediction_disable_does_not_disable_byte_accounting() {
    let mut replay = Replay::new(App::Codex, 24, 80);
    replay.read_elapsed = crate::observation::MAX_ADVANCE_TIME;
    replay.write_elapsed = crate::observation::MAX_ADVANCE_TIME;
    replay.receive(b"A", true);
    assert!(replay.observation.received.view().is_none());
    assert!(replay.observation.committed.view().is_none());
    replay.read_elapsed = Duration::ZERO;
    replay.write_elapsed = Duration::ZERO;
    replay.receive(b"BC", true);
    assert_eq!(
        replay.counts,
        Counts {
            received_original_bytes: 3,
            written_application_bytes: 3
        }
    );
    assert_eq!(replay.displayed, b"ABC");
    let first = replay.samples.first().unwrap();
    assert!(matches!(first.point, Point::ReceivedOriginal));
    assert_eq!(first.counts.written_application_bytes, 0);
    assert_eq!(first.received.state, State::Unavailable);
    assert_eq!(first.written.state, State::Absent);
    // The first receive precedes the first write, so only its received model
    // has been disabled at that instant. Both are gone after that write.
    let disabled_samples: Vec<_> = replay
        .samples
        .iter()
        .filter(|sample| sample.counts.written_application_bytes > 0)
        .collect();
    assert!(!disabled_samples.is_empty());
    assert!(
        disabled_samples
            .iter()
            .all(|sample| sample.received.state == State::Unavailable
                && sample.written.state == State::Unavailable)
    );
}
#[test]
fn mature_cell_widths_and_resize_are_not_string_indices_or_authority() {
    let mut model = TerminalObservation::new(8, 40);
    model.advance_with_clock("中 X e\u{301}".as_bytes(), || Duration::ZERO);
    let view = model.view().unwrap();
    assert_eq!(find(&view, 0, "X"), Some(3));
    assert_eq!(view.cell(0, 0).unwrap().width, 2);
    assert_eq!(view.cell(0, 1).unwrap().width, 0);
    assert!(!matches(&view, 0, 5, "e", false));
    let mut replay = Replay::new(App::Codex, 24, 80);
    replay.receive(b"abc", false);
    let counts = replay.counts;
    replay.resize(30, 100);
    let sample = replay.samples.last().unwrap();
    assert_eq!(sample.counts, counts);
    assert_eq!(sample.epoch, 1);
    assert_eq!(sample.received.state, State::Unavailable);
    assert_eq!(sample.written.state, State::Unavailable);
}
