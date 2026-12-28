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
fn a_file_has_the_name_that_found_it() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new("found");
    let at = |name: &str| f.1.join(name).display().to_string();
    symlink("tree/sub", f.1.join("link")).unwrap();
    symlink("../link/file", f.1.join("tree/up")).unwrap();
    std::fs::hard_link(f.1.join("tree/sub/file"), f.1.join("hard")).unwrap();
    let file = at("tree/sub/file");
    for (args, name) in [
        (vec![at("link/file")], file.clone()),
        (vec![at("tree/up")], at("tree/../tree/sub/file")),
        (vec![at("tree//sub/./file")], at("tree//sub/./file")),
        (vec![file.clone(), at("hard")], at("hard")),
        (vec!["+D".into(), at("link/")], file),
    ] {
        let args: Vec<_> = ["-w", "-Fn"]
            .into_iter()
            .chain(args.iter().map(|arg| &arg[..]))
            .map(str::as_bytes)
            .collect();
        let (_, out, _) = check(&f.0, &args);
        assert_eq!(String::from_utf8(out).unwrap(), format!("p27\nn{name}\n"));
    }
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
    let fields = check(&f.0, &[b"-p27", b"-Fft"]).1;
    std::fs::set_permissions(&fd, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(s, 0);
    // 4.99.4 has no type for it in the fields.
    let fields = String::from_utf8(fields).unwrap();
    assert!(fields.ends_with("\nfNOFD\n"), "{fields}");
    let row = String::from_utf8_lossy(&out).into_owned();
    let row = row.lines().find(|row| row.contains("NOFD")).unwrap();
    assert!(row.split_whitespace().nth(4) == Some("0000"), "{row}");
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
fn a_thread_shows_the_lock_of_its_process() {
    let f = Fixture::new("thread-lock");
    let lock = b"1: FLOCK  ADVISORY  WRITE 27 08:01:31 0 EOF\n";
    std::fs::write(f.0.procfs().join("locks"), lock).unwrap();
    let (dir, thread) = (f.0.process(27), f.0.process(28));
    std::fs::create_dir_all(dir.join("task/27")).unwrap();
    std::fs::create_dir_all(dir.join("task/28")).unwrap();
    let stat = std::fs::read_to_string(dir.join("stat")).unwrap();
    let two = stat.replace(" 0 1 0 412", " 0 2 0 412");
    std::fs::write(dir.join("stat"), two).unwrap();
    std::fs::write(dir.join("task/28/stat"), stat).unwrap();
    std::fs::create_dir_all(thread.join("fd")).unwrap();
    std::fs::copy(dir.join("maps"), thread.join("maps")).unwrap();
    let (_, out, _) = check(&f.0, &[b"-K", b"-a", b"-p27", b"-dmem,txt"]);
    let out = String::from_utf8_lossy(&out);
    let locked = out.lines().filter(|row| row.contains("-W "));
    assert_eq!(locked.count(), 2, "{out}");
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
        (&[b"+fgc"], "unknown file struct option: c"),
        (
            &[b"+M"],
            "+M is not supported: the port mapper is never asked",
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
        (&[b"-a", b"-p27", b"-d^2-10,cwd,mem"], false),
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
    // A list of ones to leave out selects all others, so -p alone shows what it leaves out.
    let listed = |args: &[&[u8]]| rows(&f.0, args).iter().any(|row| row.contains(" 3u REG "));
    assert!(listed(&[b"-p27", b"-d^3"]));
    assert!(!listed(&[b"-a", b"-p27", b"-d^3"]) && !listed(&[b"-d^3"]));
    assert!(listed(&[b"-p1", b"-d^2"]) && !listed(&[b"-u^13", b"-d^2"]));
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

#[test]
fn links_into_a_spared_file_system() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new("followed");
    let mount = f.1.join("tree");
    let table = format!("none {} tmpfs rw 0 0\n", mount.display());
    std::fs::write(f.0.procfs().join("mounts"), table).unwrap();
    let other = f.1.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("file"), b"").unwrap();
    symlink(mount.join("sub/file"), other.join("direct")).unwrap();
    symlink("../tree", other.join("dir")).unwrap();
    symlink("dir/sub", other.join("twice")).unwrap();
    symlink("..", other.join("above")).unwrap();
    symlink("file", other.join("near")).unwrap();
    symlink("loop", other.join("loop")).unwrap();
    let dir = mount.as_os_str().as_bytes();
    let refused = "Resource temporarily unavailable";
    for (name, want) in [
        ("direct", refused),
        ("dir", refused),
        ("dir/sub/../sub/file", refused),
        ("twice/file", refused),
        ("above/tree/sub/file", refused),
        ("near/../file", "Not a directory"),
        ("loop", "Too many levels of symbolic links"),
        ("near", ""),
        ("above/other/file", ""),
    ] {
        let path = other.join(name);
        let (status, out, err) = check(&f.0, &[b"-e", dir, path.as_os_str().as_bytes()]);
        let want = match want {
            "" => String::new(),
            want => format!("lsof: status error on {}: {want}\n", path.display()),
        };
        assert_eq!((status, out), (1, vec![]), "{name}");
        assert_eq!(String::from_utf8(err).unwrap(), want);
    }
    // The walk of a directory looks at no link into it, and at no way to it by another name.
    let above = other.join("above");
    for (path, spared) in [(&other, "direct"), (&above, "tree")] {
        let args = [b"-e", dir, b"-x", b"+d", path.as_os_str().as_bytes()];
        let err = String::from_utf8(check(&f.0, &args).2).unwrap();
        let want = format!("can't stat({}): {refused}\n", path.join(spared).display());
        assert!(err.contains(&want), "{err}");
    }
}

/// What the original does in the Debian 13 image, also with -V.
#[test]
fn a_name_that_is_not_there_with_quiet() {
    let f = Fixture::new("quiet");
    let [file, gone] = ["tree/sub/file", "gone"].map(|n| f.1.join(n));
    let [file, gone] = [&file, &gone].map(|n| n.as_os_str().as_bytes());
    for args in [&[b"-Q".as_slice(), gone][..], &[b"-QV", gone, gone]] {
        assert_eq!(check(&f.0, args), (0, vec![], vec![]));
    }
    for args in [
        &[b"-Qt".as_slice(), gone, file][..],
        &[b"-Qt", b"-p27", gone],
    ] {
        assert_eq!(check(&f.0, args), (0, b"27\n".to_vec(), vec![]));
    }
    assert_eq!(check(&f.0, &[b"-t", b"-p27", gone]).0, 1);
}

/// The descriptor of the fixture is on mount 4, which here is one of a file server.
#[test]
fn files_of_a_file_server() {
    let f = Fixture::new("server");
    let shown = f.1.join("tree").display().to_string();
    let name = format!("{shown}/sub/file");
    std::fs::create_dir(f.0.procfs().join("self")).unwrap();
    let write = |file: std::path::PathBuf, kind: &str, target: &str| {
        let table =
            format!("1 0 0:1 / / rw - ext4 /dev/a rw\n4 1 0:99 / {target} rw - {kind} srv:/x rw\n");
        std::fs::write(file.join("mountinfo"), table).unwrap();
    };
    let row = [b"-a".as_slice(), b"-p27", b"-d3"];
    let listed = |more: &[&[u8]]| rows(&f.0, &[more, &row].concat()).join("\n");
    let spared = |option| format!("worker 27 runner 3 UNKNfd UNKNOWN 0t1 {name} ({option})");
    for kind in ["nfs4", "fuse.sshfs"] {
        // The process sees it where it says, and lsof in another place.
        write(f.0.process(27), kind, &shown);
        write(f.0.procfs().join("self"), kind, "/elsewhere");
        assert_eq!(listed(&[b"-b"]), spared("-b"));
        assert_eq!(listed(&[b"-e", b"/elsewhere"]), spared("-e /elsewhere"));
        assert!(listed(&[]).contains(" REG "));
        let found = check(&f.0, &[b"-b", b"-N", b"-t"]).1 == b"27\n";
        assert_eq!(found, kind == "nfs4");
    }
    write(f.0.process(27), "ext4", &shown);
    write(f.0.procfs().join("self"), "ext4", "/elsewhere");
    assert!(listed(&[b"-b"]).contains(" REG "));
    // A mount that no table has any more.
    std::fs::write(
        f.0.process(27).join("mountinfo"),
        "1 0 0:1 / / rw - ext4 a rw\n",
    )
    .unwrap();
    std::fs::copy(
        f.0.process(27).join("mountinfo"),
        f.0.procfs().join("self/mountinfo"),
    )
    .unwrap();
    assert_eq!(listed(&[b"-b"]), spared("-b"));
}

#[test]
fn an_ipv4_peer_of_an_ipv6_socket() {
    let f = socket_fixture::sockets("mapped");
    let mapped = "0000000000000000FFFF00000100007F";
    std::fs::write(
        f.0.procfs().join("net/tcp6"),
        format!("heading\n0: {mapped}:01BB {mapped}:ABCD 01 0:0 0:0 0 13 0 98\n"),
    )
    .unwrap();
    std::fs::write(f.0.procfs().join("net/unix"), b"").unwrap();
    let ip = std::net::Ipv4Addr::LOCALHOST;
    assert_eq!(
        rows(&f.0, &[b"-nP", b"-E", b"-a", b"-i:443"]),
        [
            format!("worker 27 runner 7u IPv6 98 0t0 TCP {ip}:443->{ip}:43981 27,worker,8u (ESTABLISHED)"),
            format!("worker 27 runner 8u IPv4 99 0t0 TCP {ip}:43981->{ip}:443 27,worker,7u (ESTABLISHED)"),
        ]
    );
}

#[test]
fn pseudoterminals_of_two_instances() {
    use bu_holds::mounts::{Both, Mounts};
    let f = Fixture::new("instances");
    let table = |pid: Option<u32>, text: &str| {
        let dir = pid.map_or(f.0.procfs().join("self"), |pid| f.0.process(pid));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mountinfo"), text).unwrap();
        Mounts::read(&f.0, pid)
    };
    let own = "1 0 0:1 / / rw - ext4 a rw\n2 1 0:2 / /dev rw - devtmpfs d rw\n\
               3 2 0:3 / /dev/pts rw - devpts d rw\n";
    let own = table(None, own);
    let theirs = "11 10 0:1 / / rw - ext4 a rw\n12 11 0:2 / /dev rw - devtmpfs d rw\n\
                  13 12 0:9 / /dev/pts rw - devpts d rw\n";
    let both = Both {
        theirs: table(Some(27), theirs).into(),
        own: &own,
        native: false,
    };
    let mut file = bu_holds::files(&f.0, 27).pop().unwrap();
    let mut device = |rdev, path: &str, mount: u64, system: u64| {
        file.rdev = Some(rdev);
        file.path = path.into();
        file.mount = Some(mount);
        file.id = Some(bu_holds::Id {
            device: (0, system),
            inode: 3,
        });
        both.terminals(&file)
    };
    // The same node of devtmpfs opens a terminal of either instance.
    assert_eq!(device((5, 2), "/dev/ptmx", 2, 2), Some((0, 3)));
    assert_eq!(device((5, 2), "/dev/ptmx", 12, 2), Some((0, 9)));
    assert_eq!(device((5, 2), "/dev/pts/ptmx", 13, 9), Some((0, 9)));
    assert_eq!(device((136, 0), "/dev/pts/0", 3, 3), Some((0, 3)));
    assert_eq!(device((136, 0), "/dev/pts/0", 13, 9), Some((0, 9)));
}

#[test]
fn sizes_and_flags_of_a_file() {
    let f = Fixture::new("flags");
    let info = f.0.process(27).join("fdinfo/3");
    std::fs::write(info, "pos:\t1\nflags:\t02006002\n").unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(f.1.join("tree/sub/file"));
    file.unwrap().set_len(10_239).unwrap();
    let args = [b"-a".as_slice(), b"-p27", b"-d3", b"-H", b"-S9lO"];
    let row = |more: &[u8]| rows(&f.0, &[&args[..], &[more]].concat()).join("\n");
    assert!(
        row(b"+fg").contains(" 3u REG RW,AP,ND,CX "),
        "{}",
        row(b"+fg")
    );
    assert!(row(b"+fG").contains(" 3u REG 0x80c02;0x0 "));
    assert!(!row(b"-fg").contains("RW"));
    assert!(row(b"-s").contains(" 10.0K "));
}

/// Two servers can have sockets of one name in two directories.
#[test]
fn a_socket_with_a_relative_name() {
    let f = socket_fixture::sockets("relative");
    let row = "0: 2 0 10000 1 1 98 service.sock\n";
    std::fs::write(f.0.procfs().join("net/unix"), row).unwrap();
    let [own, other] = ["tree", "tree/sub"].map(|name| f.1.join(name));
    std::os::unix::fs::symlink(&own, f.0.process(27).join("cwd")).unwrap();
    for (dir, found) in [(own, &b"27\n"[..]), (other, b"")] {
        let name = dir.join("service.sock");
        std::fs::write(&name, b"").unwrap();
        let out = check(&f.0, &[b"-t", name.as_os_str().as_bytes()]).1;
        assert_eq!(out, found, "{}", name.display());
    }
}

/// A list without an item would list the files of everyone.
#[test]
fn a_list_without_an_item() {
    let f = Fixture::new("empty-lists");
    for (option, list) in [
        ("-u", ","),
        ("-u", "^"),
        ("-p", ","),
        ("-g", ","),
        ("-d", ","),
    ] {
        let (status, out, err) = check(&f.0, &[b"-t", option.as_bytes(), list.as_bytes()]);
        assert_eq!((status, out), (1, vec![]));
        assert!(err.ends_with(b" specified"), "{option} {list}");
    }
}

/// The text of a link of proc(5) is not the way to its file, but those after it are
/// ordinary ones.
#[cfg(target_os = "linux")]
#[test]
fn a_link_behind_a_link_of_proc() {
    let f = Fixture::new("behind");
    let mount = f.1.join("tree");
    let table = format!("none {} tmpfs rw 0 0\n", mount.display());
    std::fs::write(f.0.procfs().join("mounts"), table).unwrap();
    std::os::unix::fs::symlink("tree/sub/file", f.1.join("link")).unwrap();
    let dir = mount.as_os_str().as_bytes();
    let link = format!("/proc/self/root{}/link", f.1.display());
    let want = format!("lsof: status error on {link}: Resource temporarily unavailable\n");
    let err = check(&f.0, &[b"-e", dir, link.as_bytes()]).2;
    assert_eq!(String::from_utf8(err).unwrap(), want);
}

/// The working directory of a process is on a server, and something local is mounted over it.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_on_a_covered_server() {
    use std::os::fd::AsRawFd;
    let f = Fixture::new("covered");
    let dir = f.1.join("tree");
    std::os::unix::fs::symlink(&dir, f.0.process(27).join("cwd")).unwrap();
    // The number of the mount that the directory is on in truth.
    let open = std::fs::File::open(&dir).unwrap();
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", open.as_raw_fd())).unwrap();
    let mut lines = info.lines();
    let number = lines.find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok());
    let number: u64 = number.unwrap();
    let (dir, above) = (dir.display(), number + 1);
    let table = format!(
        "1 0 0:1 / / rw - ext4 a rw\n{number} 1 0:99 / {dir} rw - nfs4 s:/ rw\n\
         {above} {number} 0:3 / {dir} rw - ext4 b rw\n"
    );
    std::fs::create_dir(f.0.procfs().join("self")).unwrap();
    std::fs::write(f.0.procfs().join("self/mountinfo"), table).unwrap();
    assert_eq!(
        rows(&f.0, &[b"-b", b"-a", b"-p27", b"-dcwd"]),
        [format!("worker 27 runner cwd UNKNcwd UNKNOWN {dir} (-b)")]
    );
}
