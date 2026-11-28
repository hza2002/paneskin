//! Sparse model-cell source tags. Never terminal truth or display authorization.
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    num::NonZeroU16,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

#[path = "../../../../crates/paneskin-runtime/src/framing.rs"]
mod framing;

const MAX_INPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_CELLS: usize = 20_000;
const MAX_TITLE: usize = 32;
const FRAMING_SOURCE: &[u8] = include_bytes!("../../../../crates/paneskin-runtime/src/framing.rs");
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug)]
enum Action {
    Print(char),
    Keep,
    El(u16),
    Repeat,
    Other,
}
#[derive(Default)]
struct Trace {
    action: Option<Action>,
    multiple: bool,
    max_repeat: u16,
}
impl Trace {
    fn put(&mut self, action: Action) {
        if self.action.is_some() {
            self.multiple = true;
        }
        self.action = Some(action);
    }
}
impl vte::Perform for Trace {
    fn print(&mut self, c: char) {
        self.put(Action::Print(c));
    }
    fn execute(&mut self, b: u8) {
        self.put(if matches!(b, 7 | 8 | 9 | 13) {
            Action::Keep
        } else {
            Action::Other
        });
    }
    fn esc_dispatch(&mut self, intermediate: &[u8], ignore: bool, b: u8) {
        self.put(
            if !ignore && intermediate.is_empty() && matches!(b, b'7' | b'8' | b'=' | b'>') {
                Action::Keep
            } else {
                Action::Other
            },
        );
    }
    fn csi_dispatch(&mut self, params: &vte::Params, intermediate: &[u8], ignore: bool, c: char) {
        let first = params
            .iter()
            .next()
            .and_then(|p| p.first())
            .copied()
            .unwrap_or(0);
        // Match vt100's work independently of semantic uncertainty. Its
        // Perform implementation ignores the parser's ignore flag here.
        if intermediate.is_empty() && c == 'b' {
            self.max_repeat = first.max(1);
        }
        let action = if ignore {
            Action::Other
        } else if intermediate.is_empty() {
            match c {
                'A' | 'B' | 'C' | 'D' | 'E' | 'F' | 'G' | 'H' | 'f' | 'd' | '`' | 'm' | 'n'
                | 'c' => Action::Keep,
                'K' if first <= 2 => Action::El(first),
                'b' => Action::Repeat,
                _ => Action::Other,
            }
        } else if (matches!(intermediate, b"?" | b">") && matches!(c, 'n' | 'c'))
            || (matches!(intermediate, b"?" | b">" | b"<") && c == 'u')
            || (intermediate == b" " && c == 'q' && {
                let mut values = params.iter();
                matches!(values.next(), Some([0..=6])) && values.next().is_none()
            })
            || (matches!(intermediate, b"?$" | b"$") && c == 'p')
            || (intermediate == b">" && c == 'm' && first == 4)
            || (intermediate == b"?"
                && matches!(c, 'h' | 'l')
                && params.iter().all(|p| {
                    matches!(
                        p,
                        [1 | 9
                            | 25
                            | 1000
                            | 1002
                            | 1003
                            | 1004
                            | 1005
                            | 1006
                            | 1007
                            | 1015
                            | 2004
                            | 2026]
                    )
                }))
        {
            Action::Keep
        } else {
            Action::Other
        };
        self.put(action);
    }
    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {
        // Even a model-ignored OSC does not prove terminal harmlessness. This
        // narrow experiment therefore whitelists no OSC selectors.
        self.put(Action::Other);
    }
    fn hook(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.put(Action::Other);
    }
    fn put(&mut self, _: u8) {
        self.put(Action::Other);
    }
    fn unhook(&mut self) {
        self.put(Action::Other);
    }
}

#[derive(Default)]
struct Callbacks {
    scroll: bool,
}
impl vt100::Callbacks for Callbacks {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, _: bool) {
        self.scroll = true;
    }
}
#[derive(Clone, Copy)]
struct Rect {
    x: u16,
    y: u16,
    width: u16,
}
struct Sparse {
    model: vt100::Parser<Callbacks>,
    syntax: vte::Parser,
    boundary: framing::StreamBoundary,
    rect: Rect,
    tags: Vec<Option<usize>>,
    clears: usize,
    epoch: usize,
}
fn geometry(rows: u16, columns: u16) -> Result<(NonZeroU16, NonZeroU16)> {
    if rows > 200 || columns > 500 || usize::from(rows) * usize::from(columns) > MAX_CELLS {
        return Err("geometry limit");
    }
    Ok((
        NonZeroU16::new(rows).ok_or("zero rows")?,
        NonZeroU16::new(columns).ok_or("zero columns")?,
    ))
}
impl Sparse {
    fn new(rows: u16, columns: u16, rect: Rect) -> Result<Self> {
        let (rows, columns) = geometry(rows, columns)?;
        if rect.width == 0 || usize::from(rect.width) > MAX_TITLE {
            return Err("title limit");
        }
        Ok(Self {
            model: vt100::Parser::new_with_callbacks(rows, columns, 0, Callbacks::default()),
            syntax: vte::Parser::new(),
            boundary: framing::StreamBoundary::new(),
            rect,
            tags: vec![None; usize::from(rect.width)],
            clears: 0,
            epoch: 0,
        })
    }
    fn clear(&mut self) {
        self.tags.fill(None);
        self.clears += 1;
    }
    fn clear_row(&mut self, row: u16) {
        if row == self.rect.y {
            self.clear();
        }
    }
    fn resize(&mut self, rows: u16, columns: u16) -> Result<()> {
        self.clear();
        self.epoch += 1;
        let (rows, columns) = geometry(rows, columns)?;
        self.model.set_size(rows, columns);
        Ok(())
    }
    fn advance(&mut self, byte: u8, offset: usize) -> Result<()> {
        let before = self.model.screen().cursor_position();
        let alternate = self.model.screen().alternate_screen();
        let before_wide = self
            .model
            .screen()
            .cell(before.0, before.1)
            .is_some_and(|c| c.is_wide() || c.is_wide_continuation())
            || before
                .1
                .checked_sub(1)
                .and_then(|x| self.model.screen().cell(before.0, x))
                .is_some_and(|c| c.is_wide());
        let was_ground = self.boundary.is_ground();
        self.boundary.advance(&[byte]);
        let mut trace = Trace::default();
        self.syntax.advance(&mut trace, &[byte]);
        if trace.max_repeat > 256 {
            self.clear();
            return Err("REP admission limit");
        }
        self.model.callbacks_mut().scroll = false;
        self.model.process(&[byte]);
        let after = self.model.screen().cursor_position();
        if self.model.callbacks().scroll
            || alternate != self.model.screen().alternate_screen()
            || trace.multiple
        {
            self.clear();
            return Ok(());
        }
        match trace.action {
            Some(Action::Keep) => {}
            Some(Action::El(mode)) => {
                if before.0 == self.rect.y {
                    for (i, tag) in self.tags.iter_mut().enumerate() {
                        let column = usize::from(self.rect.x) + i;
                        if mode == 2
                            || (mode == 0 && column >= usize::from(before.1))
                            || (mode == 1 && column <= usize::from(before.1))
                        {
                            *tag = None;
                        }
                    }
                }
            }
            Some(Action::Print(c))
                if c.is_ascii()
                    && (b' '..=b'~').contains(&byte)
                    && c as u32 == u32::from(byte)
                    && self.boundary.is_ground() =>
            {
                if before_wide {
                    self.clear_row(before.0);
                }
                let simple = before.0 == after.0
                    && before.1.checked_add(1) == Some(after.1)
                    && self
                        .model
                        .screen()
                        .cell(before.0, before.1)
                        .is_some_and(|cell| {
                            !cell.is_wide()
                                && !cell.is_wide_continuation()
                                && cell.contents().as_bytes() == [byte]
                        });
                if !simple {
                    self.clear();
                } else if before.0 == self.rect.y
                    && before.1 >= self.rect.x
                    && let Some(tag) = self.tags.get_mut(usize::from(before.1 - self.rect.x))
                {
                    *tag = Some(offset);
                }
            }
            Some(Action::Print(_)) => {
                // Pinned vt100 0.18.1 text(): positive width is capped at two;
                // col_wrap returns at or before cols - width. Zero-width
                // append/widen and text_cleanup also stay on the original row.
                // Cursor equality alone is insufficient at a scroll boundary.
                let local_other_row = before.0 != self.rect.y
                    && before
                        .1
                        .checked_add(2)
                        .is_some_and(|column| column <= self.model.screen().size().1.get())
                    && before.0 == after.0
                    && after
                        .1
                        .checked_sub(before.1)
                        .is_some_and(|delta| delta <= 2)
                    && self.boundary.is_ground();
                if !local_other_row {
                    self.clear();
                }
            }
            Some(Action::Other | Action::Repeat) => self.clear(),
            // An opaque control can finish without any vte callback. The
            // independently reviewed framer only vetoes; it never grants tags.
            None if !was_ground && self.boundary.is_ground() => self.clear(),
            None => {}
        }
        Ok(())
    }
    fn range(&self, expected: &[u8]) -> Option<(usize, usize)> {
        if !self.boundary.is_ground() || expected.len() != self.tags.len() {
            return None;
        }
        for (i, byte) in expected.iter().enumerate() {
            let column = self.rect.x.checked_add(i as u16)?;
            let cell = self.model.screen().cell(self.rect.y, column)?;
            if cell.is_wide()
                || cell.is_wide_continuation()
                || cell.contents().as_bytes() != [*byte]
            {
                return None;
            }
        }
        let start = self.tags.first().copied().flatten()?;
        self.tags
            .iter()
            .enumerate()
            .all(|(i, tag)| *tag == start.checked_add(i))
            .then_some((start, start + self.tags.len()))
    }
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let mut value = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| "open input")?
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut value)
        .map_err(|_| "read input")?;
    if value.len() > MAX_INPUT {
        return Err("input size");
    }
    Ok(value)
}
fn parse(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|_| "JSON input")
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn number(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|x| usize::try_from(x).ok())
        .ok_or("integer")
}
fn dimension(v: &Value) -> Result<u16> {
    u16::try_from(number(v)?).map_err(|_| "dimension")
}
fn decode(event: &Value) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(event["base64"].as_str().ok_or("base64 field")?)
        .map_err(|_| "base64")
}

// Reproduce Python's recorded prefix JSON whitespace without reparsing numbers
// or reordering object keys. Values in these event files are ASCII/base64.
fn prefix_bytes(raw: &[u8], end: usize) -> Result<Vec<u8>> {
    let values: Vec<Box<serde_json::value::RawValue>> =
        serde_json::from_slice(raw).map_err(|_| "raw events")?;
    let mut out = Vec::new();
    out.push(b'[');
    for (i, value) in values.iter().take(end + 1).enumerate() {
        if i > 0 {
            out.extend_from_slice(b", ");
        }
        let mut string = false;
        let mut escape = false;
        for byte in value.get().bytes() {
            if string {
                out.push(byte);
                if escape {
                    escape = false;
                } else if byte == b'\\' {
                    escape = true;
                } else if byte == b'"' {
                    string = false;
                }
            } else if byte == b'"' {
                string = true;
                out.push(byte);
            } else if !byte.is_ascii_whitespace() {
                out.push(byte);
                if matches!(byte, b',' | b':') {
                    out.push(b' ');
                }
            }
        }
    }
    out.push(b']');
    Ok(out)
}
fn replay(
    events: &[Value],
    end: usize,
    include_end: bool,
    rect: Rect,
) -> Result<(Sparse, Vec<u8>)> {
    if events.len() > 20_000 {
        return Err("events limit");
    }
    let full: Vec<u8> = events
        .iter()
        .filter(|e| e["kind"] == "output")
        .map(decode)
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    if full.len() > MAX_OUTPUT || std::str::from_utf8(&full).is_err() {
        return Err("whole-case UTF8/output admission");
    }
    let mut state: Option<Sparse> = None;
    let mut source = Vec::new();
    for (index, event) in events.iter().enumerate() {
        if index > end || (index == end && !include_end) {
            break;
        }
        match event["kind"].as_str() {
            Some("resize") => {
                let rows = dimension(&event["rows"])?;
                let columns = dimension(&event["columns"])?;
                if let Some(state) = &mut state {
                    state.resize(rows, columns)?;
                } else {
                    state = Some(Sparse::new(rows, columns, rect)?);
                }
            }
            Some("output") => {
                let data = decode(event)?;
                for byte in data {
                    let offset = source.len();
                    source.push(byte);
                    state
                        .as_mut()
                        .ok_or("output before geometry")?
                        .advance(byte, offset)?;
                }
            }
            Some("scripted_action" | "synthetic_terminal_reply" | "stop") => {}
            _ => return Err("event kind"),
        }
    }
    if std::str::from_utf8(&source).is_err() {
        return Err("incomplete/invalid prefix UTF8");
    }
    Ok((state.ok_or("missing geometry")?, source))
}
fn run(repo: &Path) -> Result<Value> {
    let evidence = repo.join("docs/evidence");
    if sha(&read(&repo.join("crates/paneskin-runtime/src/framing.rs"))?) != sha(FRAMING_SOURCE) {
        return Err("compiled/repository framing source mismatch");
    }
    let candidate_raw = read(&evidence.join("adapter-candidates-2026-11-12/results.json"))?;
    let verification = parse(&read(
        &evidence.join("adapter-candidates-2026-11-12/verification.json"),
    )?)?;
    if verification["results_sha256"] != sha(&candidate_raw) {
        return Err("candidate identity");
    }
    let candidates = parse(&candidate_raw)?;
    let provenance_raw = read(&evidence.join("source-provenance-2026-11-12/results.json"))?;
    let provenance = parse(&provenance_raw)?;
    let mut records = Vec::new();
    for record in candidates["records"]
        .as_array()
        .ok_or("candidate records")?
    {
        let identity = &record["source"];
        let app = identity["application"].as_str().ok_or("application")?;
        let case = identity["case"].as_str().ok_or("case")?;
        if !matches!(app, "claude" | "codex")
            || !case.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("source path");
        }
        let recognized = &record[app];
        if recognized["status"] != "tentative" {
            continue;
        }
        let title = recognized["candidates"]
            .as_array()
            .ok_or("candidate list")?
            .iter()
            .find(|v| v["role"] == "title")
            .ok_or("title candidate")?;
        let text = title["text"].as_str().ok_or("title text")?;
        if !matches!(text, "Claude Code" | "OpenAI Codex") {
            return Err("title profile");
        }
        let r = title["rect"].as_array().ok_or("rect")?;
        if r.len() != 4 || r[3] != 1 || number(&r[2])? != text.len() {
            return Err("one-row ASCII rect");
        }
        let rect = Rect {
            x: dimension(&r[0])?,
            y: dimension(&r[1])?,
            width: dimension(&r[2])?,
        };
        let fixture = evidence
            .join("cli-observation-fixtures")
            .join(app)
            .join(format!("{case}.events.json"));
        let raw = read(&fixture)?;
        if identity["events_sha256"] != sha(&raw) {
            return Err("candidate fixture identity");
        }
        let source_case = provenance["cases"]
            .as_array()
            .ok_or("provenance cases")?
            .iter()
            .find(|v| v["application"] == app && v["case"] == case)
            .ok_or("provenance case")?;
        if source_case["source_events_sha256"] != sha(&raw) {
            return Err("provenance fixture identity");
        }
        let events: Vec<Value> = serde_json::from_slice(&raw).map_err(|_| "events JSON")?;
        let endpoint = number(&identity["source_event_index"])?;
        let phase = identity["phase"].as_str().ok_or("phase")?;
        if phase == "prefix_final" {
            if identity["prefix_events_sha256"] != sha(&prefix_bytes(&raw, endpoint)?) {
                return Err("prefix identity");
            }
        } else {
            let report_raw = read(
                &evidence
                    .join("cli-observation-fixtures/replay")
                    .join(format!("results-{app}"))
                    .join(case)
                    .join("original.json"),
            )?;
            if identity["prediction_sha256"] != sha(&report_raw) {
                return Err("prediction identity");
            }
            let report = parse(&report_raw)?;
            let checkpoint = &report["checkpoints"][number(&identity["checkpoint_index"])?];
            if checkpoint["event_index"] != identity["source_event_index"]
                || checkpoint["phase"] != phase
            {
                return Err("checkpoint identity");
            }
        }
        let matches = source_case["provenance"]["matches"]
            .as_array()
            .ok_or("direct ranges")?;
        let outcome = replay(
            &events,
            endpoint,
            phase != "before_resize" && phase != "before_scripted_action",
            rect,
        );
        let mut row = json!({"source":identity,"title":title,"scope":"pinned-model sparse cell provenance","terminal_truth":false,"target_authority":false,"writer_commit_observed":false});
        match outcome {
            Err(reason) => {
                row["status"] = json!("unavailable");
                row["reason"] = json!(reason);
            }
            Ok((state, source)) => {
                row["output_prefix_bytes"] = json!(source.len());
                row["tag_clear_operations"] = json!(state.clears);
                row["framer_ground_veto_passed"] = json!(state.boundary.is_ground());
                row["observed_sync_mode_not_authority"] =
                    json!(format!("{:?}", state.boundary.synchronized_update()));
                if identity["geometry_epoch"] != state.epoch
                    || record["viewport"][0] != state.model.screen().size().1.get()
                    || record["viewport"][1] != state.model.screen().size().0.get()
                {
                    return Err("geometry lineage mismatch");
                }
                let range = state.range(text.as_bytes());
                let finding = range.and_then(|(start, end)| {
                    matches.iter().find(|m| {
                        m["needle"] == text
                            && m["source_range"]["start"] == start
                            && m["source_range"]["end_exclusive"] == end
                            && source.get(start..end) == Some(text.as_bytes())
                    })
                });
                if let Some(finding) = finding {
                    row["status"] = json!("mapped");
                    row["direct_source_match"] = (*finding).clone();
                } else {
                    row["status"] = json!("unknown");
                    row["reason"] =
                        json!("current cells lack a contiguous exact verified direct range");
                }
            }
        }
        records.push(row);
    }
    if records.len() != 17 {
        return Err("expected frozen 17 title candidates");
    }
    Ok(
        json!({"scope":"fixture-only sparse model-cell provenance","target_rectangles_known_in_hindsight":true,"live_candidate_registration_observed":false,"live_source_binding_implemented":false,"first_frame_replacement_proven":false,"candidate_results_sha256":sha(&candidate_raw),"direct_provenance_results_sha256":sha(&provenance_raw),"framing_source_sha256":sha(FRAMING_SOURCE),"terminal_truth":false,"target_authority":false,"writer_commit_observed":false,"records":records}),
    )
}
fn received_prefix(events: &[Value], mut remaining: usize) -> Result<Vec<Value>> {
    if events.len() > 20_000 || remaining == 0 || remaining > MAX_OUTPUT {
        return Err("cut limits");
    }
    let mut prefix = Vec::new();
    for event in events {
        if event["kind"] != "output" {
            prefix.push(event.clone());
            continue;
        }
        let data = decode(event)?;
        let count = data.len().min(remaining);
        prefix.push(json!({
            "kind": "output",
            "base64": base64::engine::general_purpose::STANDARD.encode(&data[..count]),
        }));
        remaining -= count;
        if remaining == 0 {
            return Ok(prefix);
        }
    }
    Err("cut exceeds received bytes")
}

fn write_relation((start, end): (usize, usize), written: usize) -> &'static str {
    if written <= start {
        "not_started"
    } else if written >= end {
        "fully_written"
    } else {
        "partially_written"
    }
}

fn cut_range(state: &Sparse, source: &[u8], title: &[u8]) -> Option<(usize, usize)> {
    let (start, end) = state.range(title)?;
    (source.get(start..end)? == title).then_some((start, end))
}

fn run_cuts(repo: &Path) -> Result<Value> {
    let evidence = repo.join("docs/evidence");
    let timing = read(&evidence.join("recognition-timing-2026-11-12/results.json"))?;
    let timing_hash = sha(&timing);
    if timing_hash != "229bb380df489dc70bddcd83150506428407441a71274307ce61c228174881ca" {
        return Err("timing input hash");
    }
    let input = parse(&timing)?;
    let rows = input["rows"].as_array().ok_or("timing rows")?;
    let mut records = Vec::new();
    for row in rows {
        let (app, case, title) = match (row["application"].as_str(), row["case"].as_str()) {
            (Some("claude"), Some("main-resize-exit")) => {
                ("claude", "main-resize-exit", "Claude Code")
            }
            (Some("codex"), Some("main-menu-resize-exit")) => {
                ("codex", "main-menu-resize-exit", "OpenAI Codex")
            }
            _ => return Err("timing profile"),
        };
        let cut = &row["first_received_tentative"];
        if cut["point"] != "ReceivedOriginal" || cut["received_candidate"] != "Tentative" {
            return Err("timing cut");
        }
        let rect = &cut["received_title_rect"];
        let rect = Rect {
            x: dimension(&rect[0])?,
            y: dimension(&rect[1])?,
            width: dimension(&rect[2])?,
        };
        if rect.width as usize != title.len() || cut["received_title_rect"][3] != 1 {
            return Err("title shape");
        }
        let received = number(&cut["received_original_bytes"])?;
        let written = number(&cut["written_application_bytes"])?;
        if written > received {
            return Err("write frontier exceeds receipt");
        }
        let raw = read(
            &evidence
                .join("cli-observation-fixtures")
                .join(app)
                .join(format!("{case}.events.json")),
        )?;
        let source_hash = sha(&raw);
        if row["source_events_sha256"] != source_hash {
            return Err("source input hash");
        }
        let events = parse(&raw)?;
        let prefix = received_prefix(events.as_array().ok_or("event array")?, received)?;
        let (state, source) = replay(&prefix, prefix.len() - 1, true, rect)?;
        let (rows, columns) = state.model.screen().size();
        if state.epoch != number(&cut["geometry_epoch"])?
            || source.len() != received
            || rect.y >= rows.get()
            || rect
                .x
                .checked_add(rect.width)
                .is_none_or(|end| end > columns.get())
        {
            return Err("cut geometry or size mismatch");
        }
        let title_matches = title.bytes().enumerate().all(|(i, byte)| {
            state
                .model
                .screen()
                .cell(rect.y, rect.x + i as u16)
                .is_some_and(|cell| {
                    !cell.is_wide()
                        && !cell.is_wide_continuation()
                        && cell.contents().as_bytes() == [byte]
                })
        });
        let range = title_matches
            .then(|| cut_range(&state, &source, title.as_bytes()))
            .flatten();
        records.push(json!({
            "application": app,
            "schedule": row["schedule"],
            "source_events_sha256": source_hash,
            "received_original_bytes": received,
            "written_application_bytes": written,
            "epoch": state.epoch,
            "viewport": [columns.get(), rows.get()],
            "title_rect": cut["received_title_rect"],
            "model_title_matches": title_matches,
            "status": if range.is_some() { "mapped" } else { "unknown" },
            "source_range": range.map(|(start,end)| json!({"start":start,"end_exclusive":end})),
            "relation": range.map(|range| write_relation(range, written)),
        }));
    }
    Ok(json!({
        "records": records,
        "timing_sha256": timing_hash,
        "scope": "offline prefix proof at recorded recognition cuts",
        "target_authority": false,
    }))
}

fn run_owned_startup_cuts(repo: &Path) -> Result<Value> {
    let mut records = Vec::new();
    let fixtures = repo.join("docs/evidence/owned-preview-2026-11-25");
    for (id, title, x, event) in [
        ("codex-0.172.0", "OpenAI Codex", 5, 12),
        ("claude-2.1.326", "Claude Code", 11, 7),
    ] {
        // The entry crate verifies the first semantic recognition cuts.
        let raw = read(&fixtures.join(format!("{id}-startup.events.json")))?;
        let events = parse(&raw)?;
        let events = events.as_array().ok_or("event array")?;
        let rect = Rect {
            x,
            y: 1,
            width: title.len() as u16,
        };
        let (state, source) = replay(events, event, true, rect)?;
        let received = source.len();
        let written = received - decode(&events[event])?.len();
        let range = cut_range(&state, &source, title.as_bytes());
        let title_matches = title.bytes().enumerate().all(|(i, byte)| {
            state
                .model
                .screen()
                .cell(rect.y, rect.x + i as u16)
                .is_some_and(|cell| {
                    !cell.is_wide()
                        && !cell.is_wide_continuation()
                        && (cell.contents().as_bytes() == [byte]
                            || (byte == b' ' && cell.contents().is_empty()))
                })
        });
        if !title_matches {
            return Err("title cells differ");
        }
        records.push(json!({
            "application": id,
            "source_events_sha256": sha(&raw),
            "recognition_event": event,
            "received_original_bytes": received,
            "written_application_bytes": written,
            "title_rect": [x, 1, title.len(), 1],
            "model_title_matches": title_matches,
            "status": if range.is_some() { "mapped" } else { "unknown" },
            "source_range": range.map(|(start,end)| json!({"start":start,"end_exclusive":end})),
            "relation": range.map(|range| write_relation(range, written)),
            // A direct-byte occurrence can appear inside OSC or have been
            // overwritten. Only the source range above owns the visible cells.
            "raw_title_byte_offsets": source.windows(title.len()).enumerate()
                .filter_map(|(offset, bytes)| (bytes == title.as_bytes()).then_some(offset))
                .collect::<Vec<_>>(),
        }));
    }
    Ok(json!({
        "records": records,
        "scope": "offline prefix proof at first owned-startup recognition with prior reads drained",
        "target_authority": false,
    }))
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let mode: Option<fn(&Path) -> Result<Value>> = match args.first().and_then(|arg| arg.to_str()) {
        Some("--recognition-cuts") => Some(run_cuts),
        Some("--owned-startup-cuts") => Some(run_owned_startup_cuts),
        _ => None,
    };
    if mode.is_some() {
        args.remove(0);
    }
    if args.len() != 2 {
        return Err(
            "usage: candidate-provenance [--recognition-cuts|--owned-startup-cuts] REPOSITORY NEW_RESULT_JSON".into(),
        );
    }
    let repo = Path::new(&args[0]);
    let result = mode.unwrap_or(run)(repo)?;
    let bytes = serde_json::to_vec_pretty(&result)?;
    if bytes.len() > MAX_INPUT {
        return Err("result limit".into());
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&args[1])?;
    output.write_all(&bytes)?;
    output.write_all(b"\n")?;
    let rows = result["records"].as_array().unwrap();
    println!(
        "{}",
        json!({"candidates":rows.len(),"mapped":rows.iter().filter(|v| v["status"] == "mapped").count(),"unknown":rows.iter().filter(|v| v["status"] == "unknown").count(),"unavailable":rows.iter().filter(|v| v["status"] == "unavailable").count(),"target_authority":false})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const TITLE: &[u8] = b"OpenAI Codex";
    #[test]
    fn recognition_cut_stops_inside_payload_and_before_later_geometry() {
        let output = |bytes: &[u8]| {
            json!({
                "kind":"output",
                "base64":base64::engine::general_purpose::STANDARD.encode(bytes)
            })
        };
        let input = header();
        let mut with_future = input.clone();
        with_future.extend_from_slice(b"\x1b[2;6HO");
        let events = [
            json!({"kind":"resize","rows":8,"columns":80}),
            output(&with_future),
            json!({"kind":"resize","rows":10,"columns":90}),
            output(b"\xff"),
        ];
        for end in [input.len(), with_future.len()] {
            let prefix = received_prefix(&events, end).unwrap();
            let (model, bytes) = replay(&prefix, prefix.len() - 1, true, state().rect).unwrap();
            assert_eq!(model.epoch, 0);
            assert_eq!(bytes, with_future[..end]);
            let range = cut_range(&model, &bytes, TITLE);
            if end == input.len() {
                let (start, end) = range.unwrap();
                assert_eq!(write_relation((start, end), start), "not_started");
                assert_eq!(write_relation((start, end), start + 1), "partially_written");
                assert_eq!(write_relation((start, end), end), "fully_written");
            } else {
                assert_eq!(range, None);
            }
        }
    }

    fn state() -> Sparse {
        Sparse::new(
            8,
            80,
            Rect {
                x: 5,
                y: 1,
                width: TITLE.len() as u16,
            },
        )
        .unwrap()
    }
    fn feed(state: &mut Sparse, bytes: &[u8], offset: usize) {
        for (index, &byte) in bytes.iter().enumerate() {
            state.advance(byte, offset + index).unwrap();
        }
    }
    fn header() -> Vec<u8> {
        let mut bytes = b"\x1b[2;6H".to_vec();
        bytes.extend_from_slice(TITLE);
        bytes
    }
    #[test]
    fn same_named_body_does_not_steal_header_origin() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let expected = model.range(TITLE).unwrap();
        let mut body = b"\x1b[5;6H".to_vec();
        body.extend_from_slice(TITLE);
        feed(&mut model, &body, input.len());
        assert_eq!(model.range(TITLE), Some(expected));
        assert_eq!(&input[expected.0..expected.1], TITLE);
    }
    #[test]
    fn rewriting_same_letter_changes_tag_even_without_text_difference() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let update = b"\x1b[2;6HO";
        feed(&mut model, update, input.len());
        assert_eq!(model.model.screen().cell(1, 5).unwrap().contents(), "O");
        assert_eq!(model.tags[0], Some(input.len() + update.len() - 1));
        assert_eq!(model.range(TITLE), None);
    }
    #[test]
    fn erase_then_full_restore_maps_only_new_run() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let old = model.range(TITLE).unwrap();
        let erase = b"\x1b[2;1H\x1b[2K";
        feed(&mut model, erase, input.len());
        assert_eq!(model.range(TITLE), None);
        feed(&mut model, &input, input.len() + erase.len());
        let restored = model.range(TITLE).unwrap();
        assert_ne!(restored, old);
        assert_eq!(restored.1 - restored.0, TITLE.len());
    }
    #[test]
    fn changed_then_restored_cell_does_not_revive_old_tags() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let update = b"\x1b[2;6HY\x1b[2;6HO";
        feed(&mut model, update, input.len());
        assert_eq!(model.model.screen().cell(1, 5).unwrap().contents(), "O");
        assert_eq!(model.range(TITLE), None);
    }
    #[test]
    fn line_erase_only_invalidates_the_intersecting_sparse_cells() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let expected = model.range(TITLE);
        let suffix = b"\x1b[K\x1b[5;1H\x1b[2K";
        feed(&mut model, suffix, input.len());
        assert_eq!(model.range(TITLE), expected);
        feed(&mut model, b"\x1b[2;10H\x1b[K", input.len() + suffix.len());
        assert!(model.tags[..4].iter().all(Option::is_some));
        assert!(model.tags[4..].iter().all(Option::is_none));
        assert_eq!(model.range(TITLE), None);
    }
    #[test]
    fn sgr_cursor_and_interior_other_row_unicode_preserve() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        let expected = model.range(TITLE);
        let safe = b"\x1b[31m\x1b[5;1Hfooter\x1b[0m";
        feed(&mut model, safe, input.len());
        assert_eq!(model.range(TITLE), expected);
        feed(&mut model, "◦".as_bytes(), input.len() + safe.len());
        assert_eq!(model.range(TITLE), expected);
    }
    #[test]
    fn interior_unicode_and_wide_cleanup_preserve_only_other_row_tags() {
        for update in [
            "\x1b[5;6H▝⚠中",
            "\x1b[5;78H▝",
            "\x1b[5;1H\u{301}",
            "\x1b[5;6HA\u{301}",
            "\x1b[5;6H❤\u{fe0f}",
            "\x1b[5;6H中\x1b[5;7H▝",
            "\x1b[5;6H中\x1b[5;6H▝",
            "\x1b[5;6H中中\x1b[5;7H中",
        ] {
            let input = header();
            let mut reference = state();
            feed(&mut reference, &input, 0);
            let expected = reference.range(TITLE);
            for size in [1, 2, 7, 16] {
                let mut model = state();
                feed(&mut model, &input, 0);
                let mut offset = input.len();
                for chunk in update.as_bytes().chunks(size) {
                    feed(&mut model, chunk, offset);
                    offset += chunk.len();
                }
                assert_eq!(model.range(TITLE), expected, "{update:?}");
            }
        }
    }
    #[test]
    fn exact_two_column_margin_at_partial_scroll_bottom_stays_local() {
        let mut input = b"\x1b[2;4r".to_vec();
        input.extend(header());
        for update in [
            "\x1b[4;79H中",
            "\x1b[4;79H▝",
            "\x1b[4;78He\u{301}",
            "\x1b[4;78H❤\u{fe0f}",
        ] {
            let mut model = state();
            feed(&mut model, &input, 0);
            let before = model.range(TITLE).unwrap();
            feed(&mut model, update.as_bytes(), input.len());
            assert_eq!(model.model.screen().cursor_position().0, 3);
            assert_eq!(model.range(TITLE), Some(before), "{update:?}");
        }
    }

    #[test]
    fn exact_cursor_style_is_local_but_unknown_variants_clear() {
        for (update, retain) in [
            (b"\x1b[0 q".as_slice(), true),
            (b"\x1b[6 q", true),
            (b"\x1b[7 q", false),
            (b"\x1b[0;1 q", false),
            (b"\x1b[0:1 q", false),
            (b"\x1b[0  q", false),
        ] {
            let input = header();
            let mut model = state();
            feed(&mut model, &input, 0);
            let before = model.range(TITLE).unwrap();
            feed(&mut model, update, input.len());
            assert_eq!(model.range(TITLE), retain.then_some(before), "{update:?}");
        }
    }

    #[test]
    fn same_row_and_right_margin_unicode_still_clear() {
        for update in [
            "\x1b[2;40H▝",
            "\x1b[5;80H中",
            "\x1b[5;80H❤\u{fe0f}",
            "\x1b[5;1H\n",
            "\x1b[5;1H\u{b}",
            "\x1b[5;1H\u{c}",
        ] {
            let input = header();
            let mut model = state();
            feed(&mut model, &input, 0);
            feed(&mut model, update.as_bytes(), input.len());
            assert_eq!(model.range(TITLE), None, "{update:?}");
        }
    }
    #[test]
    fn scroll_resize_rep_and_unknown_controls_invalidate() {
        for update in [
            b"\x1b[8;1H\n".as_slice(),
            b"\x1b[5;1Hx\x1b[2b",
            b"\x1b]7501;status\x07",
            b"\x1b_Ga=t;payload\x1b\\",
            b"\x1bPqpayload\x1b\\",
        ] {
            let input = header();
            let mut model = state();
            feed(&mut model, &input, 0);
            assert!(model.range(TITLE).is_some());
            feed(&mut model, update, input.len());
            assert_eq!(model.range(TITLE), None, "update={update:?}");
        }
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        model.resize(8, 80).unwrap();
        assert_eq!(model.model.screen().cell(1, 5).unwrap().contents(), "O");
        assert_eq!(model.range(TITLE), None);
    }
    #[test]
    fn fragmented_caller_source_and_sgr_have_identical_offsets() {
        let mut input = header();
        input.extend_from_slice(b"\x1b[31m\x1b[5;1Hbody\x1b[0m");
        let mut reference = state();
        feed(&mut reference, &input, 0);
        let expected = reference.range(TITLE);
        for size in [1, 7, 16] {
            let mut model = state();
            let mut offset = 0;
            for chunk in input.chunks(size) {
                feed(&mut model, chunk, offset);
                offset += chunk.len();
            }
            assert_eq!(model.range(TITLE), expected);
        }
    }
    #[test]
    fn unfinished_control_vetoes_an_unchanged_model_title() {
        let input = header();
        let mut model = state();
        feed(&mut model, &input, 0);
        feed(&mut model, b"\x1b]2;pending", input.len());
        assert!(!model.boundary.is_ground());
        assert_eq!(model.range(TITLE), None);
    }
    #[test]
    fn prefix_utf8_and_high_repeat_fail_closed() {
        let events = vec![
            json!({"kind":"resize","rows":8,"columns":80}),
            json!({"kind":"output","base64":"4g=="}),
            json!({"kind":"output","base64":"lLo="}),
        ];
        assert!(matches!(
            replay(
                &events,
                1,
                true,
                Rect {
                    x: 5,
                    y: 1,
                    width: 12
                }
            ),
            Err("incomplete/invalid prefix UTF8")
        ));
        let mut model = state();
        let input = b"X\x1b[65535b";
        let mut rejected = false;
        for (offset, &byte) in input.iter().enumerate() {
            if model.advance(byte, offset).is_err() {
                rejected = true;
                break;
            }
        }
        assert!(rejected);
    }
    #[test]
    fn ignored_parameter_overflow_still_preflights_rep_work() {
        let mut input = b"A\x1b[65535".to_vec();
        for _ in 0..40 {
            input.extend_from_slice(b";1");
        }
        input.push(b'b');
        let mut model = state();
        let mut error = None;
        for (offset, &byte) in input.iter().enumerate() {
            if let Err(reason) = model.advance(byte, offset) {
                error = Some(reason);
                break;
            }
        }
        assert_eq!(error, Some("REP admission limit"));
    }
    #[test]
    fn raw_prefix_hash_preserves_number_spelling_and_object_order() {
        let raw = br#"[
            {"time": 0.0, "kind": "resize", "rows": 8, "columns": 80},
            {"time": 0.12345678901234567, "kind": "output", "base64": "WA=="}
        ]"#;
        assert_eq!(
            prefix_bytes(raw, 0).unwrap(),
            br#"[{"time": 0.0, "kind": "resize", "rows": 8, "columns": 80}]"#
        );
        assert_eq!(prefix_bytes(raw,1).unwrap(),br#"[{"time": 0.0, "kind": "resize", "rows": 8, "columns": 80}, {"time": 0.12345678901234567, "kind": "output", "base64": "WA=="}]"#);
    }
}

#[cfg(test)]
mod partial_scroll_regressions {
    use super::*;
    fn reproduce(tail: &[u8]) -> Sparse {
        let mut m = Sparse::new(
            8,
            80,
            Rect {
                x: 5,
                y: 1,
                width: 12,
            },
        )
        .unwrap();
        let first = b"\x1b[2;4r\x1b[2;6HOpenAI Codex";
        let second = b"\x1b[3;6HOpenAI Codex";
        for (i, &b) in first.iter().chain(second).chain(tail).enumerate() {
            m.advance(b, i).unwrap();
        }
        assert_eq!(m.model.screen().cell(1, 5).unwrap().contents(), "O");
        m
    }
    #[test]
    fn partial_scroll_region_lf_cannot_preserve_old_source() {
        let m = reproduce(b"\x1b[4;1H\n");
        assert_eq!(m.range(b"OpenAI Codex"), None);
    }
    #[test]
    fn partial_scroll_region_unicode_wrap_cannot_preserve_old_source() {
        let m = reproduce("\x1b[4;80H中".as_bytes());
        assert_eq!(m.range(b"OpenAI Codex"), None);
    }
    #[test]
    fn partial_scroll_region_ascii_wrap_also_invalidates() {
        let m = reproduce(b"\x1b[4;80HXY");
        assert_eq!(m.range(b"OpenAI Codex"), None);
    }
}
