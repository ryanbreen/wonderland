use super::run;
#[path = "../../crates/bu-holds/fixture.rs"]
mod fixture;
use fixture::Fixture;
use std::os::unix::ffi::OsStrExt;
fn check(p: &bu_proc::Proc, args: &[&[u8]]) -> (u8, Vec<u8>, Vec<u8>) {
    let (mut out, mut err) = (vec![], vec![]);
    let status = run(p, args, &mut out, &mut err).unwrap_or_else(|e| {
        err.extend(e.to_string().bytes());
        1
    });
    (status, out, err)
}
#[test]
fn descriptors_and_selection() {
    let f = Fixture::new("list");
    let (s, out, _) = check(&f.0, &[b"-nP", b"-u", b"runner"]);
    assert_eq!(s, 0);
    for field in [
        b"3u".as_slice(),
        b"can't identify protocol",
        b"/a b/c\xff",
        b"tree/sub/file",
    ] {
        assert!(out.windows(field.len()).any(|w| w == field));
    }
    let tree = f.1.join("tree");
    assert_eq!(
        check(&f.0, &[b"-t", b"+D", tree.as_os_str().as_bytes()]).1,
        b"27\n"
    );
    assert_eq!(check(&f.0, &[b"-tp27", b"-u^13"]).0, 1);
}
#[path = "../../crates/bu-holds/socket_fixture.rs"]
mod socket_fixture;

#[test]
fn socket_internet_rows() {
    let f = socket_fixture::sockets("internet");
    let (s, out, err) = check(&f.0, &[b"-nP", b"-i"]);
    assert_eq!((s, err), (0, vec![]));
    let ip = std::net::Ipv4Addr::LOCALHOST;
    let out = String::from_utf8(out).unwrap();
    let rows = out
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            format!("worker 27 runner 5u IPv4 96 0t0 TCP {ip}:80 (LISTEN)"),
            "worker 27 runner 6u IPv4 97 0t0 UDP *:53".into(),
            format!("worker 27 runner 8u IPv4 99 0t0 TCP {ip}:43981->{ip}:443 (ESTABLISHED)")
        ]
    );
    let (_, out, _) = check(&f.0, &[b"-i", b":80"]);
    assert!(out.ends_with(b"fixture:web (LISTEN)\n"));
    assert_eq!(out.iter().filter(|&&c| c == b'\n').count(), 2);
}

#[test]
fn socket_selectors() {
    let f = socket_fixture::sockets("selectors");
    assert_eq!(
        check(&f.0, &[b"-ti4tCp@alias:1-10,secure", b"-i", b"udp:53"]),
        (0, b"27\n".to_vec(), vec![])
    );
    assert_eq!(
        check(&f.0, &[b"-ti:443", b"-iUDP:80"]),
        (1, b"27\n".to_vec(), vec![])
    );
    assert_eq!(check(&f.0, &[b"-ti:80", b"-u^13"]), (1, vec![], vec![]));
    assert_eq!(check(&f.0, &[b"-ti:81"]), (1, vec![], vec![]));
    assert_eq!(
        check(&f.0, &[b"-ti:81", b"-p27"]),
        (1, b"27\n".to_vec(), vec![])
    );
}

#[test]
fn socket_unix_preserves_bytes() {
    let f = socket_fixture::sockets("unix");
    let (_, out, _) = check(&f.0, &[b"-p27"]);
    let row = out
        .split(|&v| v == b'\n')
        .find(|line| line.ends_with(b"@a b\xff type=STREAM (LISTEN)"))
        .unwrap();
    assert!(row.windows(4).any(|s| s == b"unix"));
    assert_eq!(check(&f.0, &[b"-nPti4UDP:80"]), (1, vec![], vec![]));
}

#[test]
fn effective_owner() {
    let f = Fixture::new("effective");
    std::fs::write(f.0.process(27).join("status"), b"Uid:\t42\t13\t13\t13\n").unwrap();
    assert_eq!(check(&f.0, &[b"-tu13"]).1, b"27\n");
    assert_eq!(check(&f.0, &[b"-tu42"]).0, 1);
}

#[test]
fn control_bytes_stay_in_one_row() {
    let f = Fixture::new("escaped");
    std::os::unix::fs::symlink("a\nb\x1b", f.0.process(27).join("fd/6")).unwrap();
    let out = check(&f.0, &[b"-p27"]).1;
    assert!(out.windows(4).any(|s| s == b"a\\nb"));
    assert!(!out.contains(&27));
}

#[test]
fn unresolved_login_is_an_error_even_when_excluded() {
    let f = Fixture::new("login");
    for arg in [b"-tu^typo".as_slice(), b"-turunner,typo"] {
        let (status, out, err) = check(&f.0, &[arg]);
        assert_eq!(status, 1);
        assert!(out.is_empty() && err.windows(4).any(|s| s == b"typo"));
    }
}

#[test]
fn mounted_directory_selects_children() {
    let f = Fixture::new("mounted");
    let mount = f.1.join("tree");
    std::fs::write(
        f.0.procfs().join("mounts"),
        format!("none {} tmpfs rw 0 0\n", mount.display()),
    )
    .unwrap();
    assert_eq!(
        check(&f.0, &[b"-t", mount.as_os_str().as_bytes()]).1,
        b"27\n"
    );
}

#[test]
fn unreadable_subtree_keeps_siblings() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("denied");
    let tree = f.1.join("tree");
    let denied = tree.join("private");
    std::fs::create_dir(&denied).unwrap();
    std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut out = vec![];
    let mut err = vec![];
    let result = run(
        &f.0,
        &[b"-t", b"+D", tree.as_os_str().as_bytes()],
        &mut out,
        &mut err,
    );
    std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Each entry is a name of its own, and nothing has the directories open.
    assert_eq!(result.unwrap(), 1);
    assert_eq!(out, b"27\n");
    assert!(err.windows(7).any(|w| w == b"private"));
}

#[test]
fn partial_match_lists_once_and_fails() {
    let f = Fixture::new("partial");
    let held = f.1.join("tree/sub/file");
    let other = f.1.join("other");
    let file = held.as_os_str().as_bytes();
    let name = other.as_os_str().as_bytes();
    assert_eq!(check(&f.0, &[b"-tp27,28"]), (1, b"27\n".to_vec(), vec![]));
    let (status, out, err) = check(&f.0, &[b"-t", name, file]);
    assert_eq!((status, out), (1, b"27\n".to_vec()));
    assert!(err.windows(name.len()).any(|w| w == name));
    std::fs::write(other.as_path(), b"").unwrap();
    assert_eq!(
        check(&f.0, &[b"-t", file, name]),
        (1, b"27\n".to_vec(), vec![])
    );
}

#[test]
fn denied_descriptors_are_visible() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("nofd");
    let dir = f.0.process(27);
    std::fs::remove_file(dir.join("maps")).unwrap();
    let fd = dir.join("fd");
    std::fs::set_permissions(&fd, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (s, out, _) = check(&f.0, &[b"-p27"]);
    std::fs::set_permissions(&fd, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(s, 0);
    assert!(out.windows(4).any(|w| w == b"NOFD"));
    assert!(out.windows(17).any(|w| w == b"Permission denied"));
}

#[test]
fn device_and_mapping_columns() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new("columns");
    let dir = f.0.process(27);
    std::os::unix::fs::symlink("/dev/null", dir.join("fd/6")).unwrap();
    let path = f.1.join("mapped");
    std::fs::write(&path, b"1234567").unwrap();
    let meta = path.metadata().unwrap();
    let (major, minor) = bu_holds::Id::of(&meta).device;
    let dev = if cfg!(target_os = "linux") {
        format!("{major:x}:{minor:x}")
    } else {
        format!("00:{:x}", meta.dev() - 1)
    };
    std::fs::write(
        dir.join("maps"),
        format!(
            "1000-2000 r--p 00000000 {dev} {} {}\n",
            meta.ino(),
            path.display()
        ),
    )
    .unwrap();
    let out = String::from_utf8(check(&f.0, &[b"-p27"]).1).unwrap();
    let header = out.lines().next().unwrap();
    let mem = out.lines().find(|s| s.ends_with("/mapped")).unwrap();
    assert_eq!(mem.split_whitespace().nth(6), Some("7"));
    let chr = out.lines().find(|s| s.ends_with("/dev/null")).unwrap();
    assert_ne!(chr.split_whitespace().nth(5), mem.split_whitespace().nth(5));
    let raw = std::fs::metadata("/dev/null").unwrap().rdev();
    let device = format!(
        "{},{}",
        ((raw >> 8) & 0xfff) | ((raw >> 32) & 0xfffff000),
        (raw & 255) | ((raw >> 12) & 0xffffff00)
    );
    assert_eq!(chr.split_whitespace().nth(5), Some(device.as_str()));
    assert_eq!(header.find("NAME"), mem.find('/'));
    assert_eq!(header.find("NAME"), chr.find('/'));
}

#[test]
fn and_requires_every_list() {
    let f = Fixture::new("and");
    let held = f.1.join("tree/sub/file");
    let file = held.as_os_str().as_bytes();
    // Without -a either list selects the process; with it both must.
    assert_eq!(check(&f.0, &[b"-t", b"-p27", b"-u", b"14"]).1, b"27\n");
    assert_eq!(
        check(&f.0, &[b"-t", b"-a", b"-p27", b"-u", b"14"]),
        (1, vec![], vec![])
    );
    assert_eq!(
        check(&f.0, &[b"-t", b"-a", b"-p27", b"-u", b"runner"]),
        (0, b"27\n".to_vec(), vec![])
    );
    assert_eq!(
        check(&f.0, &[b"-t", b"-a", b"-u", b"runner", file]).1,
        b"27\n"
    );
    assert_eq!(check(&f.0, &[b"-t", b"-a", b"-p28", file]).1, b"");
    // A file that cannot be found still forms a list that nothing matches.
    let missing = f.1.join("missing");
    let (status, out, _) = check(
        &f.0,
        &[b"-t", b"-a", b"-p27", missing.as_os_str().as_bytes()],
    );
    assert_eq!((status, out), (1, vec![]));
}

/// The rows without the heading, with one space between their columns.
fn rows(p: &bu_proc::Proc, args: &[&[u8]]) -> Vec<String> {
    let out = String::from_utf8_lossy(&check(p, args).1).into_owned();
    let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    out.lines().skip(1).map(words).collect()
}

#[test]
fn what_is_wrong_with_the_options() {
    // The first line that the reference prints for each.
    let f = Fixture::new("wrong");
    std::fs::write(f.0.procfs().join("mounts"), b"none / tmpfs rw 0 0\n").unwrap();
    for (args, want) in [
        (
            &[b"-c".as_slice(), b"averyveryverylongname"][..],
            "\"-c averyveryverylongname\" length (21) > what system provides (15)",
        ),
        (&[b"-c/[/"], "regexp error: /[/: Invalid regular expression"),
        (&[b"-d5-3"], "-d FD range's low >= its high: 5-3"),
        (&[b"-d3,^4"], "exclude in an include -d list: ^4"),
        (&[b"-dfoo"], "invalid fd type given in -d option"),
        (&[b"-s", b"TCP"], "unknown -s protocol: \"TCP\""),
        (&[b"-sTCP:NOSUCH"], "unknown TCP state name: NOSUCH"),
        (&[b"-sUDP:Idle"], "no UDP state names available: UDP:Idle"),
        (&[b"-g", b"x"], "illegal process group ID: x"),
        (&[b"-p", b"x"], "illegal process ID: x"),
        (&[b"-p1,^1"], "PID 1 has been included and excluded."),
        (&[b"-iFOO"], "unknown protocol name (FOO) in: -i FOO"),
        (&[b"-i@nosuch"], "unknown host name (nosuch) in: -i @nosuch"),
        (
            &[b"-iudp:nosuch"],
            "unknown service nosuch for udp in: -i udp:nosuch",
        ),
        (&[b"-tF"], "-F and -t are mutually exclusive"),
        (&[b"-x"], "-x must accompany +d or +D"),
        (&[b"-K", b"x"], "-K not followed by i (but by x)"),
        (&[b"-L", b"1"], "no number may follow -L"),
        (&[b"+c", b"20"], "+c 20 > what system provides (15)"),
        (
            &[b"-e", b"tmp"],
            "-e not followed by a file system path: \"tmp\"",
        ),
        (
            &[b"+e/nosuch"],
            "\"-e /nosuch\" is not a mounted file system.",
        ),
    ] {
        let (status, out, err) = check(&f.0, args);
        assert_eq!((status, out), (1, vec![]));
        assert_eq!(String::from_utf8(err).unwrap(), want);
    }
}

#[test]
fn commands_descriptors_and_groups() {
    let f = Fixture::new("process");
    for (args, found) in [
        (&[b"-a".as_slice(), b"-cwork", b"-d3"][..], true),
        (&[b"-a", b"-cork", b"-d3"], false),
        (&[b"-a", b"-c/^W.*r$/i", b"-dfd"], true),
        (&[b"-a", b"-cwork", b"-d", b"4,txt"], false),
        (&[b"-a", b"-g27", b"-d2-4"], true),
        (&[b"-a", b"-g28", b"-d2-4"], false),
        (&[b"-a", b"-p27", b"-d^2-10,mem"], false),
        (&[b"-c^work"], false),
        (&[b"-U", b"-a", b"-p27"], false),
    ] {
        let out = check(&f.0, &[args, &[b"-t"]].concat()).1;
        assert_eq!(
            out == b"27\n",
            found,
            "{:?}",
            String::from_utf8_lossy(args[0])
        );
    }
    // A name of its own for the group and parent columns, and a UID in 8 places.
    let out = check(&f.0, &[b"-aRglp27", b"-d3"]).1;
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.starts_with("COMMAND PID PPID PGID     USER FD   TYPE "),
        "{out}"
    );
    assert!(
        out.contains("\nworker   27    1   27       13 3u   REG "),
        "{out}"
    );
}

#[test]
fn states_and_ipv6() {
    let f = socket_fixture::sockets("states");
    let net = f.0.procfs().join("net");
    let one = "00000000000000000000000001000000";
    let zero = "0".repeat(32);
    std::fs::write(
        net.join("tcp6"),
        format!(
            "sl local_address remote_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode\n\
            0: {one}:0016 {zero}:0000 0A 0:0 0:0 0 13 0 98\n"
        ),
    )
    .unwrap();
    std::fs::write(
        net.join("udp6"),
        format!("0: {one}:14E9 {zero}:0000 07 3:4 0:0 0 13 0 97\n"),
    )
    .unwrap();
    std::fs::write(net.join("unix"), b"").unwrap();
    assert_eq!(
        rows(&f.0, &[b"-nP", b"-i6", b"-Tqs"]),
        [
            "worker 27 runner 6u IPv6 97 0t0 UDP [::1]:5353 (QR=4 QS=3)",
            "worker 27 runner 7u IPv6 98 0t0 TCP [::1]:22 (LISTEN QR=0 QS=0)"
        ]
    );
    let listen = [b"-nP".as_slice(), b"-iTCP", b"-sTCP:LISTEN"];
    assert_eq!(rows(&f.0, &listen).len(), 2);
    assert_eq!(rows(&f.0, &[b"-i", b"-sTCP:^listen"]).len(), 2);
    assert_eq!(rows(&f.0, &[b"-i@[::1]:22"]).len(), 1);
}

#[test]
fn field_output() {
    let f = Fixture::new("fields");
    let file = f.1.join("tree/sub/file");
    let inode = std::os::unix::fs::MetadataExt::ino(&file.metadata().unwrap());
    let name = file.display();
    let out = |letters: &[u8]| {
        let out = check(&f.0, &[b"-ap27", b"-d3", letters]).1;
        String::from_utf8(out).unwrap()
    };
    assert_eq!(
        out(b"-FpgRcuLfaltsoikn"),
        format!("p27\ng27\nR1\ncworker\nu13\nLrunner\nf3\nau\nl \ntREG\ns4\no0t1\ni{inode}\nk1\nn{name}\n")
    );
    assert_eq!(out(b"-Fn0"), format!("p27\0\nn{name}\0\n"));
}

#[test]
fn other_ends() {
    use std::{fs, os::unix::fs::symlink};
    let f = socket_fixture::sockets("ends");
    let make = |pid: u32, command: &str, files: &[(&str, &str, &str)]| {
        let dir = f.0.process(pid);
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::create_dir_all(dir.join("fdinfo")).unwrap();
        fs::write(dir.join("status"), b"Uid:\t13 13 13 13\n").unwrap();
        let stat = format!("{pid} ({command}) S 1 {pid} {pid} 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 412\n");
        fs::write(dir.join("stat"), stat).unwrap();
        for (fd, link, info) in files {
            symlink(link, dir.join("fd").join(fd)).unwrap();
            fs::write(dir.join("fdinfo").join(fd), info).unwrap();
        }
    };
    let (read, write) = ("pos:\t0\nflags:\t00\n", "pos:\t0\nflags:\t01\n");
    let event = "pos:\t0\nflags:\t02\neventfd-id: 8\n";
    make(
        40,
        "a long command",
        &[
            ("3", "pipe:[70]", read),
            ("4", "anon_inode:[eventfd]", event),
        ],
    );
    make(
        41,
        "other",
        &[("1", "pipe:[70]", write), ("2", "pipe:[70]", write)],
    );
    make(
        42,
        "third",
        &[
            ("4", "anon_inode:[eventfd]", event),
            ("5", "pipe:[71]", read),
        ],
    );
    assert_eq!(
        rows(&f.0, &[b"-E", b"-p40"]),
        [
            "a\\x20long 40 runner 3r FIFO 0t0 70 pipe 41,other,1w 41,other,2w",
            "a\\x20long 40 runner 4u a_inode 0 [eventfd:8] 42,third,4u",
        ]
    );
    // The files of the others, and nothing else that they have open.
    assert_eq!(
        rows(&f.0, &[b"+E", b"-a", b"-p40", b"-d3"]),
        [
            "a\\x20long 40 runner 3r FIFO 0t0 70 pipe 41,other,1w 41,other,2w",
            "other 41 runner 1w FIFO 0t0 70 pipe 40,a long co,3r 41,other,2w",
            "other 41 runner 2w FIFO 0t0 70 pipe 40,a long co,3r 41,other,1w",
        ]
    );
    assert_eq!(check(&f.0, &[b"-t", b"+E", b"-p42"]).1, b"40\n42\n");
    assert_eq!(check(&f.0, &[b"-t", b"+E", b"-p42", b"-p^40"]).1, b"42\n");
}

#[test]
fn spared_and_careful() {
    let f = Fixture::new("spared");
    let mount = f.1.join("tree");
    let table = format!("none {} tmpfs rw 0 0\n", mount.display());
    std::fs::write(f.0.procfs().join("mounts"), table).unwrap();
    let (dir, file) = (mount.as_os_str().as_bytes(), mount.join("sub/file"));
    let file = file.as_os_str().as_bytes();
    let name = String::from_utf8_lossy(file).into_owned();
    let shown = mount.display();
    assert_eq!(
        rows(&f.0, &[b"-e", dir, b"-a", b"-p27", b"-d3"]),
        [format!(
            "worker 27 runner 3 UNKNfd UNKNOWN 0t1 {name} (-e {shown})"
        )]
    );
    let out = check(&f.0, &[b"+e", dir, b"-a", b"-p27", b"-d3", b"-Fftdsin"]).1;
    assert_eq!(
        String::from_utf8_lossy(&out),
        format!("p27\nf3\ntUNKNfd\ndUNKNOWN\nn{name} (+e {shown})\n")
    );
    // A name that nothing may ask about is one that cannot be looked for.
    let want = format!("lsof: status error on {name}: Resource temporarily unavailable\n");
    for args in [&[b"-e".as_slice(), dir, file][..], &[b"-b", file]] {
        assert_eq!(check(&f.0, args), (1, vec![], want.clone().into_bytes()));
    }
    let want = format!("WARNING: can't stat({shown}): Resource temporarily unavailable");
    let (status, _, err) = check(&f.0, &[b"-b", b"+D", dir]);
    assert_eq!((status, err), (1, want.into_bytes()));
    assert_eq!(check(&f.0, &[b"-bt", b"-p27"]).1, b"27\n");
}
