#![cfg(feature = "graphics-lab")]

use std::path::Path;
use std::process::Command;

#[test]
fn real_owned_entry_preserves_input_exit_and_cleanup_order() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/owned_preview_smoke.py");
    let output = Command::new("python3")
        .arg(script)
        .args(["--binary", env!("CARGO_BIN_EXE_paneskin")])
        .args(["--source-stamp", env!("PANESKIN_HUAWEI_SOURCE_STAMP")])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout)
            .matches(": passed")
            .count(),
        4
    );
}
