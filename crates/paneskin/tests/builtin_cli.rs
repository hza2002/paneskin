//! CLI boundaries for explicit offline cache maintenance.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_paneskin"));
    command
        .env("HOME", root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CACHE_HOME", root.join("cache-home"))
        .env("PATH", root.join("bin"))
        .current_dir(root);
    command
}

fn doctor(root: &Path, cache: &Path) -> Output {
    cli(root)
        .args(["doctor", "huawei", "--json", "--cache"])
        .arg(cache)
        .output()
        .unwrap()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid CLI JSON: {error}; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn tool(root: &Path, body: &str) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join("paneskin-prebuild");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn build_and_doctor_help_and_invalid_arguments() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["build", "doctor"] {
        let help = cli(dir.path()).args([name, "--help"]).output().unwrap();
        assert!(help.status.success());
        let help = String::from_utf8(help.stdout).unwrap();
        assert!(help.contains("huawei") && help.contains("--cache") && help.contains("--json"));
        let unknown = cli(dir.path()).args([name, "unknown"]).output().unwrap();
        assert_eq!(unknown.status.code(), Some(2));
    }
    let invalid = doctor(dir.path(), Path::new("relative"));
    assert!(!invalid.status.success());
    assert_eq!(json(&invalid)["code"], "PS_CACHE_PATH");
}

#[test]
fn doctor_never_runs_companion_or_creates_or_rewrites_cache_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    tool(&root, "printf executed > tool-marker");
    let cache = root.join("asset-cache");

    let missing = doctor(&root, &cache);
    assert!(!missing.status.success());
    let body = json(&missing);
    assert_eq!(body["code"], "PS_CACHE_MISSING");
    assert!(
        body["next"]
            .as_str()
            .unwrap()
            .starts_with("run `paneskin build huawei`")
    );
    assert_eq!(body["build_tool"], "found");
    assert_eq!(body["pixel_decode"], false);
    assert_eq!(body["terminal"], "not_checked");
    assert!(!cache.exists());

    fs::create_dir(&cache).unwrap();
    let damaged = doctor(&root, &cache);
    assert!(!damaged.status.success());
    assert!(fs::read_dir(&cache).unwrap().next().is_none());

    let link = root.join("link");
    symlink(&cache, &link).unwrap();
    let linked = doctor(&root, &link);
    assert!(!linked.status.success());
    assert_eq!(json(&linked)["code"], "PS_CACHE_INVALID");
    assert!(fs::read_dir(&cache).unwrap().next().is_none());
    assert!(!root.join("tool-marker").exists());

    let logs = cli(&root)
        .args(["logs", "--last", "--json"])
        .output()
        .unwrap();
    assert!(logs.status.success());
    let body = json(&logs);
    assert_eq!(body["events"][0]["event"], "command_result");
    assert_eq!(body["events"][0]["action"], "doctor");
    assert_eq!(body["events"][0]["theme"], "huawei");
    assert_eq!(body["events"][0]["code"], "PS_CACHE_INVALID");
    let failure = json(&linked);
    assert_eq!(failure["session_id"], body["session_id"]);
    assert!(Path::new(failure["log_file"].as_str().unwrap()).is_file());
}

#[test]
fn build_reports_missing_tool_and_bounded_companion_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cache = root.join("cache");
    let build = || {
        cli(&root)
            .args(["build", "huawei", "--json", "--cache"])
            .arg(&cache)
            .output()
            .unwrap()
    };
    let missing = build();
    assert!(!missing.status.success());
    assert_eq!(json(&missing)["code"], "PS_BUILD_TOOL_MISSING");
    assert!(!cache.exists());

    tool(
        &root,
        "while :; do printf '%1024s' x; printf '%1024s' y >&2; done",
    );
    let overflow = build();
    assert!(!overflow.status.success());
    assert_eq!(json(&overflow)["code"], "PS_BUILD_OUTPUT_LIMIT");
    assert!(overflow.stdout.len() < 2048 && overflow.stderr.len() < 2048);
    assert!(!cache.exists());

    tool(&root, "printf '[]\\n'");
    let malformed = build();
    assert!(!malformed.status.success());
    assert_eq!(json(&malformed)["code"], "PS_BUILD_REPORT_INVALID");

    tool(
        &root,
        "printf '[PaneSkin prebuild] THEME_SOURCE_MISMATCH: problem\\033[2J\\n' >&2; exit 1",
    );
    let failed = build();
    assert!(!failed.status.success());
    assert_eq!(json(&failed)["code"], "PS_BUILD_FAILED");
    assert!(
        json(&failed)["detail"]
            .as_str()
            .unwrap()
            .contains("THEME_SOURCE_MISMATCH")
    );
    assert!(
        json(&failed)["next"]
            .as_str()
            .unwrap()
            .contains("same checkout")
    );
    assert!(!failed.stderr.contains(&0x1b));
    let logs = cli(&root).args(["logs", "--last"]).output().unwrap();
    assert!(logs.status.success());
    assert!(!logs.stdout.contains(&0x1b));
    assert!(
        String::from_utf8(logs.stdout)
            .unwrap()
            .contains("PS_BUILD_FAILED")
    );
}
