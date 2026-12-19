#![cfg(feature = "graphics-lab")]

use std::path::Path;
use std::process::Command;

#[test]
fn real_owned_entry_preserves_input_exit_and_cleanup_order() {
    assert_eq!(run_preview(&[]), 9);
}

#[test]
fn outside_repetitions() {
    assert_eq!(run_preview(&["--case", "codex/outside_repetitions"]), 3);
}

fn run_preview(args: &[&str]) -> usize {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/owned_preview_smoke.py");
    let output = Command::new("python3")
        .arg(script)
        .args(["--binary", env!("CARGO_BIN_EXE_paneskin")])
        .args(["--source-stamp", env!("PANESKIN_HUAWEI_SOURCE_STAMP")])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .matches(": passed")
        .count()
}
