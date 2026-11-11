//! Research-only direct ASCII print provenance. No grid, writer or target authority.

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const MAX_RUN: usize = 256;
const MAX_FINDINGS: usize = 128;
const MAX_INPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_EVENTS: usize = 20_000;
const TRACE_CAPACITY: usize = 4;
const BRANDS: [(&str, &[u8]); 2] = [
    ("OpenAI Codex", b"OpenAI Codex"),
    ("Claude Code", b"Claude Code"),
];
const CASES: [(&str, &str); 6] = [
    ("codex", "startup-resize"),
    ("codex", "menu-resize-exit"),
    ("codex", "brand-reply"),
    ("codex", "main-menu-resize-exit"),
    ("claude", "trust-resize"),
    ("claude", "main-resize-exit"),
];

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Origin {
    event: usize,
    revision: usize,
}

#[derive(Clone, Copy)]
enum Action {
    Print(char),
    Execute,
    Escape,
    Csi,
    Osc,
    DcsStart,
    DcsData,
    DcsEnd,
}
impl Action {
    fn category(self) -> usize {
        match self {
            Self::Print(_) => 0,
            Self::Execute => 1,
            Self::Escape => 2,
            Self::Csi => 3,
            Self::Osc => 4,
            Self::DcsStart => 5,
            Self::DcsData => 6,
            Self::DcsEnd => 7,
        }
    }
}

#[derive(Default)]
struct ByteTrace {
    actions: [Option<Action>; TRACE_CAPACITY],
    length: usize,
    overflow: bool,
    repeats: usize,
}
impl ByteTrace {
    fn push(&mut self, action: Action) {
        if self.length == TRACE_CAPACITY {
            self.overflow = true;
        } else {
            self.actions[self.length] = Some(action);
            self.length += 1;
        }
    }
    fn direct_ascii(&self, input: u8) -> bool {
        !self.overflow
            && self.length == 1
            && (b' '..=b'~').contains(&input)
            && matches!(self.actions[0], Some(Action::Print(c)) if c as u32 == u32::from(input))
    }
}
impl vte::Perform for ByteTrace {
    fn print(&mut self, c: char) {
        self.push(Action::Print(c));
    }
    fn execute(&mut self, _: u8) {
        self.push(Action::Execute);
    }
    fn esc_dispatch(&mut self, _: &[u8], _: bool, _: u8) {
        self.push(Action::Escape);
    }
    fn csi_dispatch(&mut self, _: &vte::Params, intermediates: &[u8], _: bool, c: char) {
        if intermediates.is_empty() && c == 'b' {
            self.repeats += 1;
        }
        self.push(Action::Csi);
    }
    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {
        self.push(Action::Osc);
    }
    fn hook(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.push(Action::DcsStart);
    }
    fn put(&mut self, _: u8) {
        self.push(Action::DcsData);
    }
    fn unhook(&mut self) {
        self.push(Action::DcsEnd);
    }
}

#[derive(Default)]
struct Utf8Coverage {
    prefix: [u8; 4],
    length: usize,
    start: Option<(usize, Origin)>,
    unavailable: Option<Value>,
}
impl Utf8Coverage {
    fn advance(&mut self, input: u8, offset: usize, origin: Origin) {
        if self.unavailable.is_some() {
            return;
        }
        if self.length == 0 {
            if input.is_ascii() {
                return;
            }
            self.start = Some((offset, origin));
        }
        self.prefix[self.length] = input;
        self.length += 1;
        match std::str::from_utf8(&self.prefix[..self.length]) {
            Ok(_) => {
                self.length = 0;
                self.start = None;
            }
            Err(error) if error.error_len().is_none() => {}
            Err(_) => self.invalidate(offset, "invalid_utf8"),
        }
    }
    fn invalidate(&mut self, detected_at: usize, reason: &'static str) {
        let (start, origin) = self.start.expect("only a pending UTF-8 prefix can fail");
        self.unavailable = Some(json!({
            "reason": reason,
            "from_output_offset": start,
            "detected_at_output_offset": detected_at,
            "source_event": origin.event,
            "output_revision": origin.revision,
            "recovery_attempted": false
        }));
        self.length = 0;
    }
    fn finish(&mut self, offset: usize) {
        if self.unavailable.is_none() && self.length > 0 {
            self.invalidate(offset, "incomplete_utf8_at_eof");
        }
    }
}

struct Run {
    start: usize,
    end: usize,
    bytes: [u8; MAX_RUN],
    origins: [Origin; MAX_RUN],
    stored: usize,
    last_origin: Origin,
    overflow: bool,
}
impl Run {
    fn new(offset: usize) -> Self {
        Self {
            start: offset,
            end: offset,
            bytes: [0; MAX_RUN],
            origins: [Origin::default(); MAX_RUN],
            stored: 0,
            last_origin: Origin::default(),
            overflow: false,
        }
    }
    fn push(&mut self, input: u8, offset: usize, origin: Origin) {
        assert_eq!(offset, self.end, "direct source bytes must be contiguous");
        self.end += 1;
        self.last_origin = origin;
        if self.stored == MAX_RUN {
            self.overflow = true;
        } else {
            self.bytes[self.stored] = input;
            self.origins[self.stored] = origin;
            self.stored += 1;
        }
    }
    fn location(&self) -> Value {
        json!({
            "start": self.start,
            "end_exclusive": self.end,
            "start_event": self.origins[0].event,
            "end_event": self.last_origin.event,
            "start_output_revision": self.origins[0].revision,
            "end_output_revision": self.last_origin.revision
        })
    }
}

#[derive(Default)]
struct Provenance {
    parser: vte::Parser,
    utf8: Utf8Coverage,
    offset: usize,
    output_revision: usize,
    source_event: usize,
    run: Option<Run>,
    direct_runs: usize,
    direct_bytes: usize,
    overlong_runs: usize,
    trace_overflows: usize,
    ambiguous_ascii_bytes: usize,
    action_counts: [usize; 8],
    repeat_commands: usize,
    matches: Vec<Value>,
    unavailable_runs: Vec<Value>,
    finding_limit_exceeded: bool,
}
impl Provenance {
    fn begin_output(&mut self, event: usize) {
        self.source_event = event;
        self.output_revision += 1;
    }
    fn feed(&mut self, bytes: &[u8]) {
        let origin = Origin {
            event: self.source_event,
            revision: self.output_revision,
        };
        for &input in bytes {
            self.utf8.advance(input, self.offset, origin);
            let mut trace = ByteTrace::default();
            // Canonical 1-byte parser calls make this research invariant under
            // caller read-fragment changes. They are not runtime's 16-byte calls.
            self.parser.advance(&mut trace, &[input]);
            self.repeat_commands += trace.repeats;
            for action in trace.actions.iter().flatten() {
                self.action_counts[action.category()] += 1;
            }
            self.trace_overflows += usize::from(trace.overflow);
            if self.utf8.unavailable.is_none() && trace.direct_ascii(input) {
                self.run.get_or_insert_with(|| Run::new(self.offset)).push(
                    input,
                    self.offset,
                    origin,
                );
                self.direct_bytes += 1;
            } else {
                if (b' '..=b'~').contains(&input) && (trace.overflow || trace.length > 1) {
                    self.ambiguous_ascii_bytes += 1;
                }
                if self.run.is_some() {
                    let input_class = if trace.overflow {
                        "trace_overflow"
                    } else if !input.is_ascii() {
                        "non_ascii"
                    } else if input < 32 || input == 127 {
                        "control_byte"
                    } else {
                        "non_direct_parser_input"
                    };
                    self.close_run(json!({
                        "kind": input_class,
                        "at_output_offset": self.offset,
                        "source_event": origin.event,
                        "output_revision": origin.revision
                    }));
                }
            }
            self.offset += 1;
        }
    }
    fn event_boundary(&mut self, index: usize, kind: &str) {
        let kind = match kind {
            "resize" | "scripted_action" | "synthetic_terminal_reply" | "stop" => kind,
            _ => "other_event",
        };
        self.close_run(json!({
            "kind": "non_output_event",
            "event_kind": kind,
            "event_index": index,
            "at_output_offset": self.offset
        }));
    }
    fn close_run(&mut self, boundary: Value) {
        let Some(run) = self.run.take() else {
            return;
        };
        self.direct_runs += 1;
        if run.overflow {
            self.overlong_runs += 1;
            if self.unavailable_runs.len() < MAX_FINDINGS {
                self.unavailable_runs.push(json!({
                    "reason": "entire_run_exceeds_256_bytes",
                    "run": run.location(),
                    "ending": boundary
                }));
            } else {
                self.finding_limit_exceeded = true;
            }
            return;
        }
        for start in 0..run.stored {
            for (needle_name, needle) in BRANDS {
                let end = start + needle.len();
                if end > run.stored || &run.bytes[start..end] != needle {
                    continue;
                }
                if self.matches.len() == MAX_FINDINGS {
                    self.finding_limit_exceeded = true;
                    continue;
                }
                let first = run.origins[start];
                let last = run.origins[end - 1];
                self.matches.push(json!({
                    "needle": needle_name,
                    "source_range": {"start": run.start + start, "end_exclusive": run.start + end},
                    "start_event": first.event,
                    "end_event": last.event,
                    "start_output_revision": first.revision,
                    "end_output_revision": last.revision,
                    "direct_run": run.location(),
                    "ending": boundary,
                    "header_recognized": false,
                    "target_authorized": false
                }));
            }
        }
    }
    fn finish(mut self) -> Value {
        self.close_run(json!({"kind": "end_of_stream", "at_output_offset": self.offset}));
        self.utf8.finish(self.offset);
        json!({
            "output_bytes": self.offset,
            "output_revisions": self.output_revision,
            "direct_ascii_runs": self.direct_runs,
            "direct_ascii_bytes": self.direct_bytes,
            "overlong_runs": self.overlong_runs,
            "trace_overflow_bytes": self.trace_overflows,
            "ambiguous_ascii_bytes": self.ambiguous_ascii_bytes,
            "finding_limit_exceeded": self.finding_limit_exceeded,
            "utf8_tail_unavailable": self.utf8.unavailable,
            "matches": self.matches,
            "unavailable_runs": self.unavailable_runs,
            "parser_actions": {
                "print": self.action_counts[0], "execute": self.action_counts[1],
                "escape": self.action_counts[2], "csi": self.action_counts[3],
                "osc": self.action_counts[4], "dcs_start": self.action_counts[5],
                "dcs_data": self.action_counts[6], "dcs_end": self.action_counts[7],
                "repeat_commands": self.repeat_commands
            }
        })
    }
}

fn analyze(events: &[Value], fragment: usize) -> Result<Value> {
    if fragment == 0 || events.len() > MAX_EVENTS {
        return Err("invalid research event/fragment bound");
    }
    let mut provenance = Provenance::default();
    for (index, event) in events.iter().enumerate() {
        if event["kind"] == "output" {
            let encoded = event["base64"]
                .as_str()
                .ok_or("output must contain base64")?;
            let data = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| "invalid output encoding")?;
            if provenance.offset + data.len() > MAX_OUTPUT {
                return Err("output exceeds research bound");
            }
            provenance.begin_output(index);
            for chunk in data.chunks(fragment) {
                provenance.feed(chunk);
            }
        } else {
            provenance.event_boundary(index, event["kind"].as_str().unwrap_or("other_event"));
        }
    }
    Ok(provenance.finish())
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn probe(root: &Path) -> Result<Value> {
    let mut cases = Vec::new();
    for (application, case) in CASES {
        let file = root.join(application).join(format!("{case}.events.json"));
        let mut source = Vec::new();
        File::open(file)
            .map_err(|_| "fixture is unavailable")?
            .take(MAX_INPUT as u64 + 1)
            .read_to_end(&mut source)
            .map_err(|_| "fixture read failed")?;
        if source.len() > MAX_INPUT {
            return Err("fixture exceeds research bound");
        }
        let events: Vec<Value> =
            serde_json::from_slice(&source).map_err(|_| "invalid event JSON")?;
        let original = analyze(&events, usize::MAX)?;
        let split1 = analyze(&events, 1)?;
        let split7 = analyze(&events, 7)?;
        if original != split1 || original != split7 {
            return Err("caller-fragment provenance mismatch");
        }
        println!(
            "application={application} case={case} bytes={} matches={}",
            original["output_bytes"],
            original["matches"].as_array().unwrap().len()
        );
        cases.push(json!({
            "application": application,
            "case": case,
            "source_events_sha256": digest(&source),
            "caller_fragmentation_equal": true,
            "provenance": original
        }));
    }
    Ok(json!({
        "schema_version": 1,
        "profile": "vte_0.15.0_no_default_features_canonical_one_byte",
        "scope": "direct contiguous ASCII print source only",
        "target_authority": false,
        "screen_model": false,
        "writer_commit_observed": false,
        "source_timestamps_interpreted_as_commit": false,
        "limits": {"run_bytes": MAX_RUN, "findings_per_kind_per_case": MAX_FINDINGS,
            "input_file_bytes": MAX_INPUT, "output_bytes_per_case": MAX_OUTPUT,
            "source_events_per_case": MAX_EVENTS, "trace_actions_per_byte": TRACE_CAPACITY},
        "cases": cases
    }))
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = (|| -> Result<()> {
        if args.len() != 2 {
            return Err("usage: source-provenance FIXTURE_ROOT NEW_REPORT");
        }
        let result = probe(Path::new(&args[0]))?;
        let bytes = serde_json::to_vec_pretty(&result).map_err(|_| "report encoding failed")?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("report exceeds research bound");
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(Path::new(&args[1]))
            .map_err(|_| "report must be a new writable path")?;
        file.write_all(&bytes)
            .and_then(|_| file.write_all(b"\n"))
            .map_err(|_| "report write failed")?;
        Ok(())
    })();
    if let Err(reason) = result {
        eprintln!("source provenance probe failed: {reason}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vte::Perform as _;

    fn output(bytes: &[u8]) -> Value {
        json!({"kind": "output", "base64": base64::engine::general_purpose::STANDARD.encode(bytes)})
    }
    fn run(bytes: &[u8]) -> Value {
        analyze(&[output(bytes)], 7).unwrap()
    }

    #[test]
    fn exact_candidate_ranges_keep_original_events_across_every_caller_split() {
        let events = [
            output(b"xOpenAI Co"),
            output(b"dex!"),
            output(b" Claude Code "),
            json!({"kind":"stop"}),
        ];
        let original = analyze(&events, usize::MAX).unwrap();
        for fragment in [1, 7] {
            assert_eq!(original, analyze(&events, fragment).unwrap());
        }
        let matches = original["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 2);
        assert_eq!(
            matches[0]["source_range"],
            json!({"start":1,"end_exclusive":13})
        );
        assert_eq!(matches[0]["start_event"], 0);
        assert_eq!(matches[0]["end_event"], 1);
        assert_eq!(matches[1]["start_event"], 2);
        assert_eq!(matches[1]["end_event"], 2);
        assert_eq!(matches[0]["direct_run"]["end_event"], 2);
        assert_eq!(matches[0]["ending"]["kind"], "non_output_event");
    }

    #[test]
    fn controls_and_string_payloads_do_not_create_direct_print_candidates() {
        let bytes = b"\x1b]0;OpenAI Codex\x07\x1bPqClaude Code\x1b\\\x1b_Claude Code\x1b\\\x1b[123;456HClaude\x1b[0m Code";
        let result = run(bytes);
        assert!(result["matches"].as_array().unwrap().is_empty());
        assert_eq!(result["parser_actions"]["osc"], 1);
        assert_eq!(result["parser_actions"]["dcs_start"], 1);
        assert!(result["parser_actions"]["csi"].as_u64().unwrap() >= 2);
        assert!(
            run(b"\x1b]0;Claude Code\x1b\\")["matches"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn repeat_generated_characters_have_no_direct_source_run() {
        let result = run(b"A\x1b[65535b");
        assert_eq!(result["direct_ascii_bytes"], 1);
        assert_eq!(result["parser_actions"]["print"], 1);
        assert_eq!(result["parser_actions"]["repeat_commands"], 1);
        assert!(result["matches"].as_array().unwrap().is_empty());
        let result = run(b"OpenAI Codex\x1b[12b");
        assert_eq!(result["matches"].as_array().unwrap().len(), 1);
        assert_eq!(result["matches"][0]["source_range"]["end_exclusive"], 12);
        assert_eq!(result["direct_ascii_bytes"], 12);
    }

    #[test]
    fn unicode_boundaries_and_invalid_utf8_do_not_guess_ascii_ownership() {
        let bytes = "🙂OpenAI Codex中Claude Code".as_bytes();
        let result = run(bytes);
        assert_eq!(result["matches"].as_array().unwrap().len(), 2);
        assert_eq!(result["matches"][0]["source_range"]["start"], 4);
        assert!(result["utf8_tail_unavailable"].is_null());
        for bytes in [
            b"\xc2\x1b[65535bOpenAI Codex".as_slice(),
            b"\xffClaude Code",
            b"\xe0AOpenAI Codex",
        ] {
            let result = run(bytes);
            assert!(result["matches"].as_array().unwrap().is_empty());
            assert_eq!(result["utf8_tail_unavailable"]["reason"], "invalid_utf8");
            assert_eq!(result, analyze(&[output(bytes)], 1).unwrap());
        }
        let result = run(b"OpenAI Codex\xc2");
        assert_eq!(result["matches"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["utf8_tail_unavailable"]["reason"],
            "incomplete_utf8_at_eof"
        );
    }

    #[test]
    fn every_non_output_event_is_a_semantic_boundary_and_not_parser_input() {
        for kind in [
            "resize",
            "stop",
            "synthetic_terminal_reply",
            "scripted_action",
            "unknown",
        ] {
            let events = [
                output(b"OpenAI Co"),
                json!({"kind":kind,"base64":base64::engine::general_purpose::STANDARD.encode(b"dexClaude Code")}),
                output(b"dex"),
            ];
            let result = analyze(&events, 1).unwrap();
            assert!(result["matches"].as_array().unwrap().is_empty());
            assert_eq!(result["output_bytes"], 12);
            assert_eq!(result["output_revisions"], 2);
        }
    }

    #[test]
    fn oversized_run_is_wholly_unavailable_instead_of_clipped_candidate() {
        let bytes = [b"Claude Code".as_slice(), vec![b'x'; MAX_RUN].as_slice()].concat();
        let result = run(&bytes);
        assert!(result["matches"].as_array().unwrap().is_empty());
        assert_eq!(result["overlong_runs"], 1);
        assert_eq!(
            result["unavailable_runs"][0]["run"]["end_exclusive"],
            bytes.len()
        );
        assert_eq!(
            result["unavailable_runs"][0]["reason"],
            "entire_run_exceeds_256_bytes"
        );
    }

    #[test]
    fn overflowing_fixed_trace_invalidates_the_whole_source_byte() {
        let mut trace = ByteTrace::default();
        for _ in 0..=TRACE_CAPACITY {
            trace.print('A');
        }
        assert!(trace.overflow);
        assert!(!trace.direct_ascii(b'A'));
    }

    #[test]
    fn finding_limit_is_explicit_and_bound() {
        let bytes = b"Claude Code\n".repeat(MAX_FINDINGS + 1);
        let result = run(&bytes);
        assert_eq!(result["matches"].as_array().unwrap().len(), MAX_FINDINGS);
        assert_eq!(result["finding_limit_exceeded"], true);
        assert!(analyze(&[output(&vec![b'x'; MAX_OUTPUT + 1])], 1).is_err());
        assert!(analyze(&[output(b"A")], 0).is_err());
    }
}
