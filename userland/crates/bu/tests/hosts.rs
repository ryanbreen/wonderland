//! What commands say on a system that lacks what they read, and when their
//! reader stops early.
use std::io;
use std::process::{Command, Stdio};

fn bu(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bu"));
    command.args(args).stdin(Stdio::null());
    command
}

#[cfg(target_os = "macos")]
#[test]
fn macos_says_what_it_does_not_support() {
    let error = |out: &std::process::Output| String::from_utf8(out.stderr.clone()).unwrap();
    for args in [
        &["free"][..],
        &["vmstat"],
        &["vmstat", "-s"],
        &["vmstat", "-m"],
        &["vmstat", "-f"],
        &["ss"],
        &["ss", "-s"],
        &["ss", "-a", "dev", "=", "lo"],
        &["lsblk"],
        &["lspci"],
        &["lspci", "-k"],
        &["lsusb"],
        &["lsusb", "-t"],
        &["lsirq"],
    ] {
        let out = bu(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        assert_eq!(
            error(&out),
            format!("{}: not supported on macOS\n", args[0])
        );
        // The rest of the command still answers.
        let out = bu(&[args[0], "--help"]).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
    }
    let out = bu(&["iostat"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        error(&out),
        "iostat: disk statistics are not supported on macOS; iostat -c reports the CPU\n"
    );
    assert!(bu(&["iostat", "-c"]).output().unwrap().status.success());
}

/// One stored member, `a`, which holds `hi` and a newline (APPNOTE.TXT 4.3).
fn archive() -> Vec<u8> {
    let crc = 0xed6f_7a7a_u32.to_le_bytes();
    let common = [
        &[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0][..],
        &crc,
        &[3, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0],
    ]
    .concat();
    let local = [&b"PK\x03\x04"[..], &common, b"a", b"hi\n"].concat();
    let central = [&b"PK\x01\x02\x14\x00"[..], &common, &[0; 14], b"a"].concat();
    let end = [
        &b"PK\x05\x06\0\0\0\0\x01\0\x01\0"[..],
        &(central.len() as u32).to_le_bytes(),
        &(local.len() as u32).to_le_bytes(),
        &[0, 0],
    ]
    .concat();
    [local, central, end].concat()
}

#[test]
fn pgrep_and_unzip_stop_quietly_on_a_closed_pipe() {
    let file = std::env::temp_dir().join(format!("bu-hosts-{}.zip", std::process::id()));
    std::fs::write(&file, archive()).unwrap();
    let zip = file.to_str().unwrap();
    let mut results = Vec::new();
    // This process is one that pgrep finds.
    let commands = [
        vec!["pgrep", "hosts"],
        vec!["unzip", "-l", zip],
        vec!["unzip", "-p", zip],
    ];
    for args in &commands {
        let whole = bu(args).output().unwrap();
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let cut = bu(args).stdout(writer).output().unwrap();
        results.push((args, whole, cut));
    }
    std::fs::remove_file(&file).unwrap();
    for (args, whole, cut) in results {
        assert_eq!(whole.status.code(), Some(0), "{args:?}: {whole:?}");
        assert!(!whole.stdout.is_empty(), "{args:?}: {whole:?}");
        assert!(!cut.status.success(), "{args:?}: {cut:?}");
        assert!(cut.stderr.is_empty(), "{args:?}: {cut:?}");
    }
}
