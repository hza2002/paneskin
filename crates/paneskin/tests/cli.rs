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
    assert_eq!(report["events"][1]["operation"], "resolve terminal");
    assert!(report["events"][1]["os_code"].is_number());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE_ARGUMENT_SENTINEL"));
    let human = make_command().args(["logs", "--last"]).output().unwrap();
    assert!(human.status.success());
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("session_failed operation=resolve terminal"));
    assert!(text.contains("os_code="));
    assert!(!text.contains("PRIVATE_ARGUMENT_SENTINEL"));

    // A later command must not redirect the failed session's diagnostic link.
    let id = report["session_id"].as_str().unwrap();
    let _ = make_command().args(["doctor", "huawei"]).output().unwrap();
    let selected = make_command()
        .args(["logs", "--session", id, "--json"])
        .output()
        .unwrap();
    assert!(selected.status.success());
    assert_eq!(selected.stdout, output.stdout);
    assert!(String::from_utf8_lossy(&run.stderr).contains(&format!("logs --session {id}")));
    for args in [
        vec!["logs", "--last", "--session", id],
        vec!["logs", "--session", "../escape"],
        vec!["logs", "--session", "999-1-0"],
    ] {
        let invalid = make_command().args(args).output().unwrap();
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());
    }
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
#[test]
fn machine_output_and_ssh_bypass_local_graphics() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    for app in ["codex", "claude"] {
        let path = home.path().join(app);
        std::fs::write(&path, "#!/bin/sh\nprintf '%s\\0' \"$@\"\nexit 42\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let invoke = |args: &[&str], remote: bool| {
            let mut command = paneskin();
            command
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", home.path())
                .env("TMUX", "private-test")
                .args([app, "--"])
                .args(args);
            if remote {
                command.env("SSH_TTY", "/dev/mock");
            }
            let result = command.output().unwrap();
            assert_eq!(result.status.code(), Some(42));
            assert_eq!(result.stdout, format!("{}\0", args.join("\0")).as_bytes());
            String::from_utf8(result.stderr).unwrap()
        };
        let args = if app == "codex" {
            ["exec", "--json", "a b"]
        } else {
            ["-p", "--output-format", "json"]
        };
        assert!(invoke(&args, false).is_empty());
        if app == "codex" {
            assert!(invoke(&["--model", "test", "exec", "a b"], false).is_empty());
        }
        assert!(invoke(&["--version"], true).is_empty());
        assert!(invoke(&["--help"], false).is_empty());
        assert!(invoke(&["hello world"], true).contains("SSH"));
    }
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

#[test]
fn each_failure_points_back_to_its_own_session() {
    let home = tempfile::tempdir().unwrap();
    let invoke = |args: &[&str]| {
        paneskin()
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .args(args)
            .output()
            .unwrap()
    };
    let mut failures = Vec::new();
    for program in ["one", "two", "three", "four"] {
        let run = invoke(&["run", "--", program]);
        assert_eq!(run.status.code(), Some(1));
        let last = invoke(&["logs", "--last", "--json"]);
        assert!(last.status.success());
        let report: serde_json::Value = serde_json::from_slice(&last.stdout).unwrap();
        let id = report["session_id"].as_str().unwrap().to_owned();
        failures.push((id, run.stderr, last.stdout));
    }
    for (id, warning, events) in failures {
        assert!(String::from_utf8_lossy(&warning).contains(&format!("logs --session {id}")));
        assert_eq!(invoke(&["logs", "--session", &id, "--json"]).stdout, events);
    }
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
fn verify_streams(app: &str, args: &[&str], remote: Option<&str>, notice: bool) {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let script = home.path().join(app);
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\0' \"$@\"\n/bin/cat\nexit 37\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let input = home.path().join("stdin");
    std::fs::write(&input, b"input\0\xff\n").unwrap();
    let mut cmd = paneskin();
    cmd.env_clear()
        .env("HOME", home.path())
        .env("PATH", home.path())
        .env("TMUX", "private-test");
    if let Some(name) = remote {
        cmd.env(name, "private-test");
    }
    let out = cmd
        .args([app, "--"])
        .args(args)
        .stdin(std::fs::File::open(input).unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(37), "{app} {args:?} {remote:?}");
    let mut expected = format!("{}\0", args.join("\0")).into_bytes();
    expected.extend_from_slice(b"input\0\xff\n");
    assert_eq!(out.stdout, expected);
    if notice {
        assert_eq!(
            String::from_utf8(out.stderr)
                .unwrap()
                .matches("PS_SSH_FALLBACK")
                .count(),
            1
        );
    } else {
        assert!(out.stderr.is_empty());
    }
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
#[test]
fn remote_interactive_launch_preserves_pipes_and_warns_once() {
    for app in ["codex", "claude"] {
        for name in ["SSH_CLIENT", "SSH_TTY", "SSH_CONNECTION"] {
            verify_streams(app, &["hello world", "--", "--json"], Some(name), true);
        }
    }
}

#[cfg(feature = "graphics-lab")]
#[test]
fn ssh_owned_preview_runs_the_app_before_any_local_terminal_checks() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let script = home.path().join("codex");
    std::fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 37\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (argument, notices) in [("a b", 1), ("--version", 0)] {
        let out = paneskin()
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", home.path())
            .env("SSH_CONNECTION", "private-test")
            .args([
                "owned-preview",
                "--app",
                "codex",
                "--owned-terminal",
                "--cache",
            ])
            .arg(home.path().join("absent"))
            .args(["--", argument])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(37));
        assert_eq!(out.stdout, format!("{argument}\n").as_bytes());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.matches("PS_SSH_FALLBACK").count(), notices);
        assert_eq!(stderr.lines().count(), notices);
    }
    assert!(!home.path().join("absent").exists());
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
#[test]
fn machine_modes_preserve_pipes_even_over_ssh() {
    for remote in [None, Some("SSH_CLIENT")] {
        for mode in ["exec", "review", "completion"] {
            verify_streams(
                "codex",
                &["--profile", "sample", mode, "a b"],
                remote,
                false,
            );
        }
        for mode in ["-p", "--print", "--output-format=json"] {
            verify_streams("claude", &[mode, "a b"], remote, false);
        }
    }
}
