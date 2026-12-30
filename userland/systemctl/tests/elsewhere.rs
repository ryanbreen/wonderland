//! On a system without the init of Breenix, nothing is asked and nothing is changed.
#![cfg(not(target_os = "breenix"))]

use std::process::Command;

#[test]
fn a_system_without_breenix_keeps_its_own() {
    for words in [
        &["is-active", "cron"][..],
        &["start", "cron"],
        &["daemon-reload"],
        &[],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_systemctl"))
            .args(words)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{words:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("this one speaks for svc(8)"));
    }
}
