//! What bcapture cannot capture: sockets that close, by our hand or not, and
//! those that its container may not make. Each folder holds what the kernel
//! said, in the form of bu-netcfg's fixtures, and what Debian's ss printed.
//! In `closing`, the kernel's refusal to close sockets, which it was built
//! without, is success, for Debian's ss as for ours.
use std::path::Path;
use std::process::Command;

fn ss(root: &Path, args: &[&str]) -> (String, String, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_ss"))
        .args(args)
        .env("BU_NETCFG_ROOT", root)
        .output()
        .unwrap();
    let text = |b| String::from_utf8(b).unwrap();
    (text(out.stdout), text(out.stderr), out.status.code())
}
fn compare(folder: &str, args: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(folder);
    let expected = std::fs::read_to_string(root.join("expected")).unwrap();
    assert_eq!(ss(&root, args), (expected, String::new(), Some(0)));
}

#[test]
fn sockets_that_were_closed_are_shown() {
    compare("closing", &["-tanK"]);
}
/// The kernel lists raw sockets in every state. This one is not connected.
#[test]
fn a_raw_socket_in_a_state_that_was_not_asked_for_stays_open() {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/closing/kernel");
    let kernel = std::fs::read_to_string(from).unwrap();
    let lines: Vec<&str> = kernel.lines().collect();
    let root = bu_testdir("raw");
    for (args, states, closes) in [
        (&["-4HnK", "-w"][..], "363b", true),
        (&["-4HnK", "-w", "-a"], "fe3f", true),
        (&["-4HnK", "-w", "state", "established"], "0200", false),
        (&["-4HnKB", "-w"], "0020", false),
        (&["-4Hn", "-w", "state", "established"], "0200", true),
    ] {
        // The listening socket of `closing`, as a raw one of protocol 22.
        let list = lines[0].replace("02060000fe3f", &format!("02ff0000{states}"));
        let found = lines[1].replacen("020a0000", "02070000", 1);
        let mut text = [&list, &found, lines[4], ""].join("\n");
        if closes && args[0].ends_with('K') {
            let close = lines[7].replacen("0206000000", "02ff001600", 1);
            text += &[&close, lines[8], ""].join("\n");
        }
        std::fs::write(root.join("kernel"), text).unwrap();
        let (out, err, status) = ss(&root, args);
        assert_eq!((&err[..], status), ("", Some(0)), "{args:?}");
        assert_eq!(out.lines().count(), usize::from(closes), "{args:?} {out}");
    }
}
#[test]
fn a_socket_that_the_kernel_keeps_ends_the_list_with_its_reason() {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/closing/kernel");
    let root = bu_testdir("refused");
    let mut kernel = std::fs::read_to_string(from).unwrap();
    // The second request to close a socket is not permitted.
    let ack = "< 2400000002000001";
    let second = kernel.match_indices(ack).nth(1).unwrap().0;
    let errno = second + "< ".len() + 32;
    kernel.replace_range(errno..errno + 8, "ffffffff");
    std::fs::write(root.join("kernel"), kernel).unwrap();
    let (out, err, status) = ss(&root, &["-tanHK"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert_eq!(err, "SOCK_DESTROY answers: Operation not permitted\n");
    assert_eq!(status, Some(1));
}
#[test]
fn a_request_that_fails_ends_the_list_too() {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/closing/kernel");
    let kernel = std::fs::read_to_string(from).unwrap();
    // Nothing answers the second request to close a socket, or those after it.
    let ack = "< 2400000002000001";
    let second = kernel.match_indices(ack).nth(1).unwrap().0;
    let request = kernel[..second].rfind("> ").unwrap();
    let root = bu_testdir("unanswered");
    std::fs::write(root.join("kernel"), &kernel[..request]).unwrap();
    let (out, err, status) = ss(&root, &["-tanHK"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(err.contains("unexpected request to the kernel"), "{err}");
    assert_eq!(status, Some(1));
    // Without a list from sock_diag(7), a table does not say what to close.
    std::fs::write(root.join("kernel"), "").unwrap();
    assert_eq!(ss(&root, &["-tanHK"]).2, Some(1));
}
#[test]
fn one_filter_file_is_the_most() {
    let root = bu_testdir("files");
    let file = root.join("filter");
    std::fs::write(&file, "sport = :1").unwrap();
    let file = file.to_str().unwrap();
    let got = ss(&root, &["-K", "-F", file, "-F", file]);
    let want = "More than one filter file\n".to_string();
    assert_eq!(got, (String::new(), want, Some(255)));
}
#[test]
fn sockets_are_shown_as_they_close() {
    compare("closed", &["-En"]);
}
#[test]
fn virtual_machine_sockets() {
    compare("vsock", &["--vsock", "-a"]);
}

fn bu_testdir(name: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
/// The descriptors of a process and of its threads, newest first.
#[cfg(unix)]
#[test]
fn threads_have_the_descriptors_of_their_process() {
    let root = bu_testdir("threads");
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap()
    };
    let row = "   0: 0100007F:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 77 1\n";
    write("proc/net/tcp", &format!("sl\n{row}"));
    let zeros = " 0".repeat(49);
    write("proc/10/stat", &format!("10 (ser\x1bver) S{zeros}\n"));
    for folder in ["fd", "task/10/fd", "task/12/fd"] {
        let fd = root.join("proc/10").join(folder);
        std::fs::create_dir_all(&fd).unwrap();
        std::os::unix::fs::symlink("socket:[77]", fd.join("3")).unwrap()
    }
    let users = |args: &[&str]| {
        let (out, _, _) = ss(&root, args);
        out.split_whitespace().last().unwrap().to_owned()
    };
    assert_eq!(users(&["-Htlnp4"]), r#"users:(("ser?ver",pid=10,fd=3))"#);
    assert_eq!(
        users(&["-Htlnp4T"]),
        r#"users:(("ser?ver",pid=10,tid=12,fd=3),("ser?ver",pid=10,tid=10,fd=3))"#
    );
}
