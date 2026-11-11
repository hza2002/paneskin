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
    let output = paneskin()
        .args(["run", "--", "/usr/bin/true"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("[PaneSkin 错误]"));
}
