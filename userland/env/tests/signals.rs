#[test]
fn signal_action_diagnostic() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_env"))
        .args(["--ignore-signal=KILL", "true"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(125));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "env: failed to set signal action for signal 9: Invalid argument\n"
    );
}

/// A command finds closed what was closed when env started.
#[test]
fn closed_descriptors() {
    let output = std::process::Command::new("sh")
        .args(["-c", "exec \"$0\" sh -c 'echo lost' >&-"])
        .arg(env!("CARGO_BIN_EXE_env"))
        .output()
        .unwrap();
    assert!(!output.status.success() && !output.stderr.is_empty());
}
