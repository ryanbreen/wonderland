use super::command;
use std::io::{self, Write};
fn run(
    p: &bu_proc::Proc,
    args: &[&[u8]],
    out: &mut dyn Write,
    err: &mut dyn Write,
    signal: impl FnMut(i32, i32) -> io::Result<()>,
) -> io::Result<u8> {
    command::run(p, args, &mut io::empty(), out, err, signal)
}
#[path = "../../crates/bu-holds/fixture.rs"]
mod fixture;
use fixture::Fixture;
use std::os::unix::ffi::OsStrExt;
fn check(p: &bu_proc::Proc, args: &[&[u8]]) -> (u8, Vec<u8>, Vec<u8>) {
    let (mut out, mut err) = (vec![], vec![]);
    let status = run(p, args, &mut out, &mut err, |_, _| {
        panic!("unexpected signal")
    })
    .unwrap();
    (status, out, err)
}
#[test]
fn hard_link_and_signal() {
    let f = Fixture::new("signal");
    let alias = f.1.join("alias");
    std::fs::hard_link(f.1.join("tree/sub/file"), &alias).unwrap();
    let mut sent = vec![];
    let mut out = vec![];
    let mut err = vec![];
    let status = run(
        &f.0,
        &[b"-vk", alias.as_os_str().as_bytes()],
        &mut out,
        &mut err,
        |pid, sig| {
            sent.push((pid, sig));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(status, 0);
    assert_eq!(sent, [(27, 9)]);
    assert_eq!(out.trim_ascii(), b"27");
    assert!(err.windows(6).any(|w| w == b"worker") && err.contains(&b'F'));
    assert_eq!(
        check(&f.0, &[b"-m", f.1.as_os_str().as_bytes()])
            .1
            .trim_ascii(),
        b"27"
    );
}
// A closed stdout loses the PIDs but keeps the verbose table and status 0.
#[test]
fn closed_stdout_keeps_the_table() {
    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(9))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(9))
        }
    }
    let f = Fixture::new("closed");
    let file = f.1.join("tree/sub/file");
    let (_, _, table) = check(&f.0, &[b"-v", file.as_os_str().as_bytes()]);
    let mut err = vec![];
    let status = run(
        &f.0,
        &[b"-v", file.as_os_str().as_bytes()],
        &mut Closed,
        &mut err,
        |_, _| panic!("unexpected signal"),
    )
    .unwrap();
    assert_eq!((status, err), (0, table));
}
// psmisc 23.7 in the pinned image: under -v a label wider than 20 columns
// ends its line, and the row starts on the next one after 20 spaces.
#[test]
fn verbose_long_label_breaks_the_line() {
    let f = Fixture::new("label");
    let file = f.1.join("tree/sub/file");
    let name = file.as_os_str().as_bytes();
    assert!(name.len() >= 20);
    let (status, _, err) = check(&f.0, &[b"-v", name]);
    let mut expected = b"                     USER        PID ACCESS COMMAND\n".to_vec();
    expected.extend_from_slice(name);
    expected.extend_from_slice(b":\n                     runner    F.... worker\n");
    assert_eq!(status, 0);
    assert_eq!(
        String::from_utf8_lossy(&err),
        String::from_utf8_lossy(&expected)
    );
}
struct Failing(std::io::ErrorKind);
impl std::io::Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(self.0.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(self.0.into())
    }
}
// A run with a failing stdout, and the stderr of the same run with a working one.
struct Outcome {
    status: u8,
    err: Vec<u8>,
    sent: Vec<(i32, i32)>,
    table: Vec<u8>,
}
fn with_stdout(name: &str, kind: std::io::ErrorKind, args: &[&[u8]]) -> Outcome {
    let f = Fixture::new(name);
    let file = f.1.join("tree/sub/file");
    let mut argv = args.to_vec();
    argv.push(file.as_os_str().as_bytes());
    let (mut err, mut sent) = (vec![], vec![]);
    let status = run(&f.0, &argv, &mut Failing(kind), &mut err, |pid, sig| {
        sent.push((pid, sig));
        Ok(())
    })
    .unwrap();
    let (mut out, mut table) = (vec![], vec![]);
    run(&f.0, &argv, &mut out, &mut table, |_, _| Ok(())).unwrap();
    Outcome {
        status,
        err,
        sent,
        table,
    }
}
// psmisc 23.7 ignores a reader that went away under an ignored SIGPIPE.
#[test]
fn gone_reader_keeps_status() {
    let o = with_stdout("gone", std::io::ErrorKind::BrokenPipe, &[]);
    assert_eq!((o.status, o.err), (0, o.table));
}
// A full disk loses the PIDs: report it once, after the table and the
// signals, with status 1.
#[test]
fn full_stdout_is_reported() {
    let o = with_stdout("full", std::io::ErrorKind::StorageFull, &[b"-vk"]);
    assert_eq!(o.status, 1);
    assert_eq!(o.sent, [(27, 9)]);
    let text = String::from_utf8(o.err).unwrap();
    assert!(text.contains("worker"), "{text}");
    assert!(
        text.ends_with("\nfuser: write error: No space left on device\n"),
        "{text}"
    );
    assert_eq!(text.matches("write error").count(), 1, "{text}");
}
#[path = "../../crates/bu-holds/socket_fixture.rs"]
mod socket_fixture;

#[test]
fn socket_namespaces() {
    let f = socket_fixture::sockets("tcp");
    assert_eq!(
        check(&f.0, &[b"-n", b"tcp", b"80"]),
        (0, b"    27".to_vec(), b"80/tcp:             \n".to_vec())
    );
    assert_eq!(
        check(&f.0, &[b"www/tcp", b"--namespace=udp", b"53"]).1,
        b"    27    27"
    );
    assert_eq!(check(&f.0, &[b"-n", b"udp", b"80"]), (1, vec![], vec![]));
    assert_eq!(check(&f.0, &[b"-n", b"tcp", b"443"]).0, 1);
    let (_, out, err) = check(&f.0, &[b"-vn", b"udp", b"datagram"]);
    assert_eq!(out, b"    27");
    assert!(err.ends_with(b"F.... worker\n"));
}

#[test]
fn socket_peer_and_signal() {
    let f = socket_fixture::sockets("peer");
    let mut sent = vec![];
    let s = run(
        &f.0,
        &[b"-skn", b"tcp", b",alias,443", b"43981,,secure"],
        &mut vec![],
        &mut vec![],
        |pid, sig| {
            sent.push((pid, sig));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!((s, sent), (0, vec![(27, 9)]));
    assert_eq!(check(&f.0, &[b"-n", b"tcp", b"80,,443"]).0, 1);
}

#[test]
fn unresolved_service_keeps_valid_operands() {
    let f = socket_fixture::sockets("mixed");
    let (status, out, err) = check(&f.0, &[b"80/tcp", b"unassigned/tcp"]);
    assert_eq!((status, out.trim_ascii()), (0, b"27".as_slice()));
    assert!(err.starts_with(b"Cannot resolve local port unassigned:"));

    let mut sent = vec![];
    let status = run(
        &f.0,
        &[b"-kn", b"tcp", b"unassigned", b"80"],
        &mut vec![],
        &mut vec![],
        |pid, sig| {
            sent.push((pid, sig));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!((status, sent), (0, vec![(27, 9)]));
}

#[test]
fn socket_inaccessible_and_invalid() {
    let f = socket_fixture::sockets("hidden");
    assert_eq!(check(&f.0, &[b"-kn", b"tcp", b"81"]), (1, vec![], vec![]));
    assert_eq!(
        check(&f.0, &[b"-kn", b"tcp", b"\xff"]),
        (
            1,
            vec![],
            b"Cannot resolve local port \xff: Servname not supported for ai_socktype\n".to_vec()
        )
    );
}

/// A run with answers on standard input, and the signals it sends.
fn answered(p: &bu_proc::Proc, args: &[&[u8]], input: &str) -> (u8, String, Vec<(i32, i32)>) {
    let (mut err, mut sent) = (vec![], vec![]);
    let mut input = input.as_bytes();
    let status = command::run(p, args, &mut input, &mut vec![], &mut err, |pid, signal| {
        sent.push((pid, signal));
        Ok(())
    });
    (status.unwrap(), String::from_utf8(err).unwrap(), sent)
}
#[test]
fn signals_wait_for_an_answer_and_a_writer() {
    let f = Fixture::new("answers");
    let file = f.1.join("tree/sub/file");
    let file = file.as_os_str().as_bytes();
    let (status, err, sent) = answered(&f.0, &[b"-ki", b"-TERM", file], "maybe\nyes\n");
    assert_eq!((status, sent), (0, vec![(27, 15)]));
    assert!(
        err.ends_with("\nKill process 27 ? (y/N) Kill process 27 ? (y/N) "),
        "{err}"
    );
    for input in ["n\n", "\n", ""] {
        assert_eq!(answered(&f.0, &[b"-ki", file], input).0, 1);
    }
    // A signal without -k is only a word, and -0 only asks whether it could be sent.
    assert_eq!(answered(&f.0, &[b"-SIGINT", file], "").2, []);
    assert_eq!(answered(&f.0, &[b"-k", b"-0", file], "").2, [(27, 0)]);
    assert_eq!(answered(&f.0, &[b"-kw", file], "").2, [(27, 9)]);
    let info = f.0.process(27).join("fdinfo/3");
    let read = std::fs::read_to_string(&info)
        .unwrap()
        .replace("0100002", "0100000");
    std::fs::write(info, read).unwrap();
    let (status, _, sent) = answered(&f.0, &[b"-kw", file], "");
    assert_eq!((status, sent), (1, vec![]));
}
#[test]
fn words_that_are_no_options() {
    let f = Fixture::new("words");
    for (args, message) in [
        (
            &[b"-FOO".as_slice(), b"/"][..],
            "FOO: unknown signal; fuser -l lists signals",
        ),
        (
            &[b"-65", b"/"],
            "65: unknown signal; fuser -l lists signals",
        ),
        (&[b"-term", b"/"], "invalid option -- 't'"),
        (
            &[b"-as", b"/"],
            "all option cannot be used with silent option",
        ),
        (&[b"-n"], "namespace option requires an argument"),
        (&[b"-v"], "no process specification given"),
        (
            &[b"-m", b"80/tcp"],
            "you can only use files with mountpoint options",
        ),
    ] {
        let run = run(&f.0, args, &mut vec![], &mut vec![], |_, _| Ok(()));
        assert_eq!(run.unwrap_err().to_string(), message);
    }
}
#[test]
fn owners_and_names_that_nothing_uses() {
    let f = Fixture::new("owners");
    let sub = f.1.join("tree/sub");
    let [used, unused] = ["file", "other"].map(|n| sub.join(n).into_os_string());
    std::fs::write(&unused, b"").unwrap();
    std::os::unix::fs::symlink(&used, sub.join("link")).unwrap();
    let link = sub.join("link");
    let args = [b"-au", unused.as_bytes(), link.as_os_str().as_bytes()];
    let (status, out, err) = check(&f.0, &args);
    assert_eq!((status, out.trim_ascii()), (0, b"27".as_slice()));
    let [used, unused] = [used, unused].map(|n| n.into_string().unwrap());
    assert_eq!(
        String::from_utf8(err).unwrap(),
        format!("{unused}:\n{used}:(runner)\n")
    );
    let (_, _, err) = check(&f.0, &[b"-uv", used.as_bytes()]);
    assert!(err.ends_with(b" F.... (runner)worker\n"));
}
/// A table in which the mount that has the fixture is on one of its folders.
fn mounted_on(f: &Fixture, name: &str) {
    let folder = f.1.join(name);
    let number = bu_holds::mounts::number(folder.clone()).unwrap();
    let row = format!(
        "{} 0 0:99 / {} rw - tmpfs none rw\n",
        number.unwrap_or(9),
        folder.display()
    );
    std::fs::create_dir(f.0.procfs().join("self")).unwrap();
    std::fs::write(f.0.procfs().join("self/mountinfo"), row).unwrap();
}
/// A link that goes back and forth between a mount point and the working directory of a
/// process, which is none. With -M no look at the link may lead to a signal for the process.
#[test]
fn a_link_that_moves_between_two_looks() {
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicBool, Ordering::Relaxed},
    };
    let f = Fixture::new("moving");
    mounted_on(&f, "tree/sub");
    let [tree, sub, link, next] = ["tree", "tree/sub", "link", "next"].map(|n| f.1.join(n));
    std::fs::remove_file(f.0.process(27).join("fd/3")).unwrap();
    symlink(&tree, f.0.process(27).join("cwd")).unwrap();
    symlink(&tree, &link).unwrap();
    let args = [b"-k".as_slice(), link.as_os_str().as_bytes()];
    assert_eq!(answered(&f.0, &args, "").2, [(27, 9)]);
    let done = AtomicBool::new(false);
    let sent = std::thread::scope(|scope| {
        scope.spawn(|| {
            for folder in [&sub, &tree].into_iter().cycle().take(1_000_000) {
                if done.load(Relaxed) {
                    break;
                }
                symlink(folder, &next).unwrap();
                std::fs::rename(&next, &link).unwrap();
            }
        });
        let args = [b"-Mk".as_slice(), link.as_os_str().as_bytes()];
        let sent: Vec<_> = (0..500).flat_map(|_| answered(&f.0, &args, "").2).collect();
        done.store(true, Relaxed);
        sent
    });
    assert_eq!(sent, []);
}
#[test]
fn mounts_use_their_directory() {
    let f = Fixture::new("mounts");
    let [tree, sub, file] = ["tree", "tree/sub", "tree/sub/file"].map(|n| f.1.join(n));
    let [tree, sub, file] = [&tree, &sub, &file].map(|n| n.as_os_str().as_bytes());
    mounted_on(&f, "tree/sub");
    // The mount itself is a user of the directory, though no process is one.
    let (status, out, err) = check(&f.0, &[b"-v", sub]);
    assert_eq!((status, out), (0, b"kernel".to_vec()));
    assert!(String::from_utf8(err).unwrap().contains(" mount /"));
    assert_eq!(check(&f.0, &[b"-v", tree]).0, 1);
    assert_eq!(check(&f.0, &[sub]).0, 1);
    let (status, sent) = {
        let run = answered(&f.0, &[b"-Mkm", tree, file], "");
        assert_eq!(run.1.matches(" is not a mountpoint.\n").count(), 2);
        (run.0, run.2)
    };
    assert_eq!((status, sent), (1, vec![]));
    assert_eq!(answered(&f.0, &[b"-Mkm", sub], "").2, [(27, 9)]);
    // -m counts for the names after it, so nothing else on a file system is killed.
    assert_eq!(answered(&f.0, &[b"-k", tree, b"-m"], "").2, []);
}
#[test]
fn sockets_by_family_and_by_path() {
    let f = socket_fixture::sockets("families");
    let net = f.0.procfs().join("net");
    let row = "0: 00000000000000000000000000000000:1F90 00000000000000000000000000000000:0000 \
        0A 0:0 0:0 0 13 0 97\n";
    std::fs::write(net.join("tcp6"), row).unwrap();
    for (args, status) in [
        (&[b"8080/tcp".as_slice()][..], 0),
        (&[b"-6", b"8080/tcp"], 0),
        (&[b"-4", b"8080/tcp"], 1),
        (&[b"-4", b"80/tcp"], 0),
        (&[b"-6", b"80/tcp"], 1),
    ] {
        assert_eq!(check(&f.0, args).0, status, "{args:?}");
    }
    // The path of a socket(2) has at most 104 bytes, so the socket is bound by a short one.
    let path = std::env::temp_dir().join(format!("fuser-{}", std::process::id()));
    let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let row = format!("0: 2 0 10000 1 1 98 {}\n", path.display());
    std::fs::write(net.join("unix"), row).unwrap();
    let used = check(&f.0, &[path.as_os_str().as_bytes()]);
    std::fs::remove_file(&path).unwrap();
    assert_eq!((used.0, used.1), (0, b"    27".to_vec()));
}
/// An answer that comes after the process has reopened the file to read.
#[test]
fn a_process_that_stops_writing_during_the_question() {
    let f = Fixture::new("reopened");
    let file = f.1.join("tree/sub/file");
    let info = f.0.process(27).join("fdinfo/3");
    struct Slow(std::path::PathBuf);
    impl io::Read for Slow {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let text = std::fs::read_to_string(&self.0)?;
            std::fs::write(&self.0, text.replace("0100002", "0100000"))?;
            buffer[..2].copy_from_slice(b"y\n");
            Ok(2)
        }
    }
    for (args, sent) in [(&b"-kiw"[..], 0), (b"-ki", 1)] {
        let text = std::fs::read_to_string(&info).unwrap();
        std::fs::write(&info, text.replace("0100000", "0100002")).unwrap();
        let mut signals = 0;
        let status = command::run(
            &f.0,
            &[args, file.as_os_str().as_bytes()],
            &mut io::BufReader::new(Slow(info.clone())),
            &mut vec![],
            &mut vec![],
            |_, _| {
                signals += 1;
                Ok(())
            },
        );
        assert_eq!((status.unwrap(), signals), (1 - sent, sent as i32));
    }
}
#[test]
fn a_file_with_the_name_of_a_port() {
    let f = socket_fixture::sockets("named");
    assert_eq!(check(&f.0, &[b"80/tcp"]).0, 0);
    for args in [
        &[b"-kn".as_slice(), b"file", b"80/tcp"][..],
        &[b"-k", b"--namespace=file", b"80/tcp"],
    ] {
        let message = b"Specified filename 80/tcp does not exist.\n".to_vec();
        assert_eq!(check(&f.0, args), (1, vec![], message));
    }
}
/// The table of mounts tells who uses a server, without a question to it.
#[test]
fn a_server_that_may_not_answer() {
    let f = Fixture::new("server");
    std::fs::create_dir(f.0.procfs().join("self")).unwrap();
    let target = f.1.join("tree");
    let table = format!(
        "1 0 0:1 / / rw - ext4 a rw\n4 1 0:99 / {} rw - nfs4 s:/ rw\n",
        target.display()
    );
    std::fs::write(f.0.procfs().join("self/mountinfo"), table).unwrap();
    // The file has another device number in truth, so a match came from the table.
    let (status, sent) = {
        let run = answered(&f.0, &[b"-km", target.as_os_str().as_bytes()], "");
        (run.0, run.2)
    };
    assert_eq!((status, sent), (0, vec![(27, 9)]));
}

/// Processes whose working directory has the name of a server's mount, which was mounted there
/// later, or of which nothing tells more than the name.
#[test]
fn a_folder_that_a_server_covers() {
    let f = Fixture::new("below");
    std::fs::remove_file(f.0.process(27).join("fd/3")).unwrap();
    std::fs::create_dir(f.0.procfs().join("self")).unwrap();
    let target = f.1.join("tree");
    let table = format!(
        "1 0 0:1 / / rw - ext4 a rw\n4 1 0:99 / {} rw - nfs4 s:/ rw\n",
        target.display()
    );
    std::fs::write(f.0.procfs().join("self/mountinfo"), table).unwrap();
    let cwd = f.0.process(27).join("cwd");
    let args = [b"-km".as_slice(), target.as_os_str().as_bytes()];
    for (path, told) in [(target.clone(), true), (target.join("gone"), false)] {
        std::os::unix::fs::symlink(path, &cwd).unwrap();
        let (status, err, sent) = answered(&f.0, &args, "");
        assert_eq!((status, sent), (1, vec![]));
        // Only Linux tells the number of the mount that the directory is on.
        if !(told && cfg!(target_os = "linux")) {
            let text = format!(
                "fuser: process 27 left alone: it may not use {}\n",
                target.display()
            );
            assert!(err.ends_with(&text), "{err}");
        }
        std::fs::remove_file(&cwd).unwrap();
    }
}
/// Where the kernel does not tell the file of a socket, its name can be that of another one.
#[test]
fn a_socket_that_only_its_name_tells() {
    let f = socket_fixture::sockets("unsure");
    let path = std::env::temp_dir().join(format!("fuser-unsure-{}", std::process::id()));
    let _socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let row = format!("0: 2 0 10000 1 1 98 {}\n", path.display());
    std::fs::write(f.0.procfs().join("net/unix"), row).unwrap();
    let name = path.as_os_str().as_bytes();
    let listed = check(&f.0, &[name]);
    let (status, err, sent) = answered(&f.0, &[b"-k", name], "");
    std::fs::remove_file(&path).unwrap();
    assert_eq!((listed.0, listed.1), (0, b"    27".to_vec()));
    assert_eq!((status, sent), (1, vec![]));
    assert!(err.contains("fuser: process 27 left alone: "), "{err}");
}
