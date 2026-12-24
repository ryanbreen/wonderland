//! The runner replays a binary only if Cargo's checked build made it.
#![cfg(any(target_os = "macos", target_os = "freebsd"))]

use std::{env, path::Path, process::Command};

#[test]
fn refuses_a_mismatched_artifact() {
    let root = env::temp_dir().join(format!("breplay-guard-{}", std::process::id()));
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../userland/clear/suite");
    // Use the safe runner as the mismatched input so a missed refusal
    // can only launch another copy of the runner.
    let result = Command::new(env!("CARGO_BIN_EXE_breplay"))
        .arg(env!("CARGO_BIN_EXE_breplay"))
        .arg(suite)
        .arg(&root)
        .output()
        .unwrap();
    let error = String::from_utf8(result.stderr).unwrap();
    assert_eq!(result.status.code(), Some(2), "{error}");
    assert!(error.contains("artifact"), "{error}");
    assert!(!root.exists());
}
