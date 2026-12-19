//! Bounded, read-only inspection of the selected session's structured log.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::diagnostics::{RECORD_BYTES, SEGMENT_BYTES};

pub(crate) fn show(
    directory: &Path,
    session_id: Option<&str>,
    json_output: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    let (session, events) = read_session(directory, session_id)?;
    if json_output {
        serde_json::to_writer(
            &mut *out,
            &json!({
                "schema_version": 1,
                "session_id": session,
                "events": events,
            }),
        )?;
        writeln!(out)?;
    } else {
        writeln!(out, "Session: {session}")?;
        for event in events {
            let kind = text(&event, "event");
            let level = text(&event, "level");
            write!(out, "{level} {kind}")?;
            for field in [
                "action",
                "adapter",
                "surface",
                "theme",
                "code",
                "elapsed_ms",
                "state",
                "detail",
                "reason",
                "revoke_reason",
                "count",
                "exit_code",
                "signal",
                "terminal_hangup",
                "animation_trial",
                "operation",
                "error_kind",
                "os_code",
                "monitor_exit_code",
                "monitor_signal",
                "next",
            ] {
                if let Some(value) = event.get(field).filter(|v| !v.is_null()) {
                    if value.is_string() {
                        write!(out, " {field}={}", text(&event, field))?;
                    } else {
                        write!(out, " {field}={value}")?;
                    }
                }
            }
            writeln!(out)?;
        }
    }
    Ok(())
}

fn text(event: &Value, key: &str) -> String {
    event
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .chars()
        .flat_map(char::escape_default)
        .collect()
}

fn session_prefix(name: &str) -> Option<&str> {
    let prefix = name
        .strip_suffix(".0.jsonl")
        .or_else(|| name.strip_suffix(".1.jsonl"))?;
    crate::diagnostics::valid_prefix(prefix).then_some(prefix)
}

fn read_session(directory: &Path, session_id: Option<&str>) -> io::Result<(String, Vec<Value>)> {
    let mut newest: Option<String> = None;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(prefix) = name.to_str().and_then(session_prefix) else {
            continue;
        };
        if let Some(id) = session_id {
            if prefix.strip_prefix("session-") == Some(id) {
                newest = Some(prefix.to_owned());
                break;
            }
            continue;
        }
        if newest.as_deref().is_none_or(|old| prefix > old) {
            newest = Some(prefix.to_owned());
        }
    }
    let session =
        newest.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no session logs found"))?;
    let mut events = Vec::new();
    for slot in 0..2 {
        let path = directory.join(format!("{session}.{slot}.jsonl"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.len() > SEGMENT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid session log segment",
            ));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        let file = options.open(path)?;
        // Recheck the opened inode: rotation or another local process may have
        // replaced the path after the earlier metadata query.
        let opened = file.metadata()?;
        if !opened.is_file() || opened.len() > SEGMENT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid opened log segment",
            ));
        }
        let mut bytes = Vec::new();
        file.take(SEGMENT_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > SEGMENT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session log exceeds size limit",
            ));
        }
        // A live writer may not have completed its last record yet.
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        for line in bytes[..end]
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
        {
            if line.len() > RECORD_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "session log record exceeds size limit",
                ));
            }
            let event: Value = serde_json::from_slice(line)?;
            if event.get("schema_version").and_then(Value::as_u64) != Some(1)
                || event.get("sequence").and_then(Value::as_u64).is_none()
                || event.get("event").and_then(Value::as_str).is_none()
                || event.get("session_id").and_then(Value::as_str)
                    != Some(session.trim_start_matches("session-"))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid session log record",
                ));
            }
            events.push(event);
        }
    }
    events.sort_by_key(|event| event["sequence"].as_u64().unwrap_or(0));
    Ok((session.trim_start_matches("session-").to_owned(), events))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn record(sequence: u64, event: &str) -> String {
        format!(
            "{}\n",
            json!({"schema_version":1,"session_id":"123-1-0","sequence":sequence,"event":event,"level":"INFO"})
        )
    }

    #[test]
    fn reads_rotated_segments_in_sequence_without_incomplete_tail() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("session-123-1-0.0.jsonl"),
            record(2, "finished") + "{partial",
        )
        .unwrap();
        fs::write(
            dir.path().join("session-123-1-0.1.jsonl"),
            record(1, "started"),
        )
        .unwrap();
        let mut out = Vec::new();
        show(dir.path(), None, true, &mut out).unwrap();
        let result: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(result["session_id"], result["events"][0]["session_id"]);
        assert_eq!(result["events"][0]["event"], "started");
        assert_eq!(result["events"][1]["event"], "finished");
    }

    #[test]
    fn human_output_includes_graphics_transitions_and_capture_rejections() {
        let dir = tempdir().unwrap();
        let transition = json!({
            "schema_version":1, "session_id":"123-1-0", "sequence":1, "level":"INFO",
            "event":"owned_preview_transition", "elapsed_ms":5, "state":"candidate_absent",
            "detail":"primary_screen"
        });
        let rejections = json!({
            "schema_version":1, "session_id":"123-1-0", "sequence":2, "level":"INFO",
            "event":"tmux_capture_rejections", "reason":"fresh_paint_unconfirmed", "count":6
        });
        let summary = json!({
            "schema_version":1, "session_id":"123-1-0", "sequence":3, "level":"INFO",
            "event":"owned_preview_finished", "surface":"tmux", "revoke_reason":"resize"
        });
        fs::write(
            dir.path().join("session-123-1-0.0.jsonl"),
            format!("{transition}\n{rejections}\n{summary}\n"),
        )
        .unwrap();
        let mut out = Vec::new();
        show(dir.path(), None, false, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("elapsed_ms=5 state=candidate_absent detail=primary_screen"));
        assert!(text.contains("reason=fresh_paint_unconfirmed count=6"));
        assert!(text.contains("owned_preview_finished surface=tmux revoke_reason=resize"));
    }

    #[test]
    fn human_output_escapes_terminal_controls() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("session-123-1-0.0.jsonl"),
            record(1, "bad\u{1b}[2J"),
        )
        .unwrap();
        let mut out = Vec::new();
        show(dir.path(), None, false, &mut out).unwrap();
        assert!(!out.contains(&0x1b));
        assert!(String::from_utf8(out).unwrap().contains("bad\\u{1b}"));
    }

    #[test]
    fn rejects_wrong_session_and_oversized_records() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("session-123-1-0.0.jsonl");
        fs::write(&path, record(1, "started").replace("123-1-0", "999-1-0")).unwrap();
        assert_eq!(
            read_session(dir.path(), None).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(&path, record(1, &"x".repeat(RECORD_BYTES))).unwrap();
        assert_eq!(
            read_session(dir.path(), None).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
