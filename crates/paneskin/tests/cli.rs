use std::process::Command;

fn paneskin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_paneskin"))
}

#[test]
fn help_and_version_do_not_start_a_session() {
    for args in [vec!["--help"], vec!["--version"], vec!["run", "--help"]] {
        let output = paneskin().args(args).output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(!output.stdout.is_empty());
    }
}

#[test]
fn missing_program_is_a_usage_error_on_stderr() {
    let output = paneskin().args(["run", "--"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("PROGRAM"));
}

#[test]
fn unimplemented_commands_are_not_advertised_or_accepted() {
    let output = paneskin().arg("doctor").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn non_terminal_session_error_does_not_write_stdout() {
    let home = tempfile::tempdir().unwrap();
    let output = paneskin()
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .args(["run", "--", "/usr/bin/true"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("[PaneSkin 错误]"));
}

#[test]
fn session_diagnostics_are_readable_and_do_not_capture_arguments() {
    let home = tempfile::tempdir().unwrap();
    let make_command = || {
        let mut command = paneskin();
        command
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"));
        command
    };
    let run = make_command()
        .args(["run", "--", "PRIVATE_ARGUMENT_SENTINEL"])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    let output = make_command()
        .args(["logs", "--last", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["session_id"], report["events"][0]["session_id"]);
    assert_eq!(report["events"][0]["event"], "session_started");
    assert_eq!(report["events"][1]["event"], "session_failed");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE_ARGUMENT_SENTINEL"));
    let human = make_command().args(["logs", "--last"]).output().unwrap();
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("session_failed"));
}

#[test]
fn empty_log_directory_reports_error_without_machine_output() {
    let home = tempfile::tempdir().unwrap();
    let output = paneskin()
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .args(["logs", "--last", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("PS_LOG_READ_FAILED"));
}

#[test]
fn private_monitor_rejects_invalid_entry_without_terminal_output() {
    let output = paneskin()
        .args(["__paneskin-monitor", "0", "/usr/bin/true"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}
