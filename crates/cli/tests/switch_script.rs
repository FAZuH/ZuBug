//! Runs the tests of `scripts/lanes-to-board.py`, so CI covers the script.

use std::path::PathBuf;
use std::process::Command;

#[test]
fn lanes_to_board_script_tests_pass() {
    let test =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/lanes-to-board-test.py");
    let out = Command::new("python3")
        .arg("-B")
        .arg(test)
        .env("CARGO_TARGET_TMPDIR", env!("CARGO_TARGET_TMPDIR"))
        .env_remove("ZUBUG_SERVER_URL")
        .env_remove("ZUBUG_TOKEN")
        .env_remove("ZUBUG_DATA")
        .output()
        .expect("run python3 (required for this test)");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
