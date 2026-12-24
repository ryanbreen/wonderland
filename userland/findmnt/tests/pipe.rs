#![forbid(unsafe_code)]
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// A pipe gives its data once, whichever kind of table it holds.
#[test]
fn a_table_comes_from_a_pipe() {
    let kernel = "20 1 8:2 / / rw - ext4 /dev/sda2 rw\n21 20 0:20 / /proc rw - proc proc rw\n";
    let fstab = "/dev/sda2 / ext4 rw 0 1\nproc /proc proc rw 0 0\n";
    for table in [kernel, fstab] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_findmnt"))
            .args(["-F", "/dev/stdin", "-l", "-n", "-o", "TARGET"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(table.as_bytes()).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"/\n/proc\n");
    }
}
