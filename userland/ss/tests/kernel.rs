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
    write("proc/10/stat", &format!("10 (server) S{zeros}\n"));
    for folder in ["fd", "task/10/fd", "task/12/fd"] {
        let fd = root.join("proc/10").join(folder);
        std::fs::create_dir_all(&fd).unwrap();
        std::os::unix::fs::symlink("socket:[77]", fd.join("3")).unwrap()
    }
    let users = |args: &[&str]| {
        let (out, _, _) = ss(&root, args);
        out.split_whitespace().last().unwrap().to_owned()
    };
    assert_eq!(users(&["-Htlnp4"]), r#"users:(("server",pid=10,fd=3))"#);
    assert_eq!(
        users(&["-Htlnp4T"]),
        r#"users:(("server",pid=10,tid=12,fd=3),("server",pid=10,tid=10,fd=3))"#
    );
}
