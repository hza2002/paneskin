//! Bounded, read-only inspection of the most recent session's structured log.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde_json::{Value, json};

const MAX_SEGMENT: u64 = 512 * 1024;
const MAX_RECORD: usize = 4096;

pub(crate) fn show(directory: &Path, json_output: bool, out: &mut impl Write) -> io::Result<()> {
    let (session, events) = latest(directory)?;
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
                "theme",
                "code",
                "detail",
                "exit_code",
                "signal",
                "error_kind",
                "os_code",
            ] {
                if let Some(value) = event.get(field).filter(|v| !v.is_null()) {
                    if matches!(field, "action" | "theme" | "detail") && value.is_string() {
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

fn latest(directory: &Path) -> io::Result<(String, Vec<Value>)> {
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
        if !metadata.is_file() || metadata.len() > MAX_SEGMENT {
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
        if !opened.is_file() || opened.len() > MAX_SEGMENT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid opened log segment",
            ));
        }
        let mut bytes = Vec::new();
        file.take(MAX_SEGMENT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SEGMENT {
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
            if line.len() > MAX_RECORD {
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
        show(dir.path(), true, &mut out).unwrap();
        let result: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(result["session_id"], result["events"][0]["session_id"]);
        assert_eq!(result["events"][0]["event"], "started");
        assert_eq!(result["events"][1]["event"], "finished");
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
        show(dir.path(), false, &mut out).unwrap();
        assert!(!out.contains(&0x1b));
        assert!(String::from_utf8(out).unwrap().contains("bad\\u{1b}"));
    }

    #[test]
    fn rejects_wrong_session_and_oversized_records() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("session-123-1-0.0.jsonl");
        fs::write(&path, record(1, "started").replace("123-1-0", "999-1-0")).unwrap();
        assert_eq!(
            latest(dir.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(&path, record(1, &"x".repeat(MAX_RECORD))).unwrap();
        assert_eq!(
            latest(dir.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
