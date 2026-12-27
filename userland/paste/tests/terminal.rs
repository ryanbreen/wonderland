//! Each end that is typed at a terminal is for one dash, and the next one reads on.
use bu_sys::process::terminal_pair;
use std::{io::Write, process::Command};

#[test]
fn an_end_at_a_terminal_is_for_one_dash() {
    for (typed, rows) in [
        ("a\nb\n\x04more\n\x04\x04", "a\tb\n\tmore\n"),
        ("a\n\x04c\n\x04\x04\x04", "a\t\nc\t\n"),
        // The second end is that of a line without its own, which counts for the next dash too.
        ("a\x04\x04b\n\x04\x04\x04", "a\t\nb\t\n"),
    ] {
        let (mut master, slave) = terminal_pair().unwrap();
        master.write_all(typed.as_bytes()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_paste"))
            .args(["-", "-"])
            .stdin(slave)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            rows,
            "{typed:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
