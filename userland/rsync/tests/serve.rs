//! The daemon at a port: how it starts and ends, what it writes down, how many it serves, and whom it does not wait for.
//! The other cases are in `suite/`, where a client starts the daemon itself.
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

#[allow(dead_code)]
mod lab;
use lab::Lab;

const WAIT: Duration = Duration::from_secs(10);

struct Daemon {
    lab: Lab,
    port: u16,
}
impl Daemon {
    /// A daemon with a module `m` in the folder `dst`, and with the parameters MORE in it.
    fn new(name: &str, more: &str) -> Self {
        let lab = Lab::new(name);
        lab.write("src/a", b"one\n", 0);
        lab.write("src/sub/b", b"two2\n", 0);
        lab.write("dst/old", b"old\n", 0);
        let here = lab.0.display().to_string();
        let own = if bu_sys::user_ids().1 == 0 { "uid = 0\ngid = 0\n" } else { "" };
        let conf = format!(
            "{own}use chroot = no\nreverse lookup = no\npid file = {here}/pid\nlog file = {here}/log\nlock file = {here}/lock\n\
             [m]\npath = {here}/dst\nread only = no\n{}\n",
            more.replace("HERE", &here)
        );
        lab.write("conf", conf.as_bytes(), 0);
        // It says in the foreground that it cannot listen, and is in the background when this returns. Another
        // test can get the port that was free a moment ago.
        let start = |_| {
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            (port, lab.rsync(&["--daemon", "--config=conf", "--address=127.0.0.1", &format!("--port={port}")]))
        };
        let (port, (status, said)) = (0..5).map(start).find(|(_, (status, _))| *status != 10).expect("no free port");
        assert_eq!((status, &said[..]), (0, ""));
        let it = Self { lab, port };
        it.until("a pid", || it.lab.read("pid").ends_with('\n'));
        it
    }
    fn until(&self, what: &str, is: impl Fn() -> bool) {
        let start = Instant::now();
        while !is() {
            assert!(start.elapsed() < WAIT, "no {what}: {}", self.lab.read("log"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn copy(&self, args: &[&str]) -> (i32, String) {
        let at = format!("rsync://127.0.0.1:{}/m", self.port);
        let args: Vec<_> = args.iter().map(|arg| arg.replace("AT", &at)).collect();
        self.lab.rsync(&args.iter().map(|arg| &arg[..]).collect::<Vec<_>>())
    }
    /// A client that greets, asks for the module, and says no more. Gives what it heard.
    fn guest(&self) -> (TcpStream, String) {
        let mut guest = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        guest.set_read_timeout(Some(WAIT)).unwrap();
        guest.write_all(b"@RSYNCD: 31.0\nm\n").unwrap();
        let mut heard = Vec::new();
        while heard.iter().filter(|b| **b == b'\n').count() < 2 {
            let mut piece = [0; 200];
            let n = guest.read(&mut piece).unwrap();
            assert!(n > 0, "{}", self.lab.read("log"));
            heard.extend_from_slice(&piece[..n]);
        }
        let heard = String::from_utf8(heard).unwrap();
        (guest, heard.lines().nth(1).unwrap().to_owned())
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(pid) = self.lab.read("pid").trim().parse::<u32>() {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
    }
}

/// The lines are those that the reference writes, but for the time, the process, and the bytes that crossed.
#[test]
fn a_daemon_writes_down_what_it_serves() {
    let it = Daemon::new(
        "log",
        "transfer logging = yes\nlog format = %o %n %l %i %m [%u] %a\n\
         post-xfer exec = echo \"$RSYNC_EXIT_STATUS $RSYNC_RAW_STATUS $RSYNC_HOST_ADDR $RSYNC_MODULE_NAME\" >>HERE/after",
    );
    let (status, said) = it.copy(&["-rt", "--delete", "src/", "AT/"]);
    assert_eq!((status, it.lab.read("dst/sub/b"), it.lab.exists("dst/old")), (0, "two2\n".into(), false), "{said}");
    it.until("end", || it.lab.read("after").lines().count() == 1);
    assert_eq!(it.copy(&["-r", "AT/none", "got"]).0, 23);
    it.until("end", || it.lab.read("after").lines().count() == 2);
    assert_eq!(it.lab.read("after"), "0 0 127.0.0.1 m\n23 5888 127.0.0.1 m\n");
    let log = it.lab.read("log");
    let lines = log.lines().map(|line| line.split_once("] ").unwrap().1).filter(|line| !line.starts_with("recv sub/ "));
    let lines: Vec<_> = lines.map(|line| if line.starts_with("sent ") { line.rsplit(' ').next().unwrap() } else { line }).collect();
    let first = format!("rsyncd version 3.5.0 starting, listening on port {}", it.port);
    let wanted = [
        &first[..],
        "connect from UNDETERMINED (127.0.0.1)",
        "rsync allowed access on module m from UNDETERMINED (127.0.0.1)",
        "rsync to m/ from UNDETERMINED (127.0.0.1)",
        "receiving file list",
        "del. old 0 *deleting   m [] 127.0.0.1",
        "recv a 4 >f+++++++++ m [] 127.0.0.1",
        "recv sub/b 5 >f+++++++++ m [] 127.0.0.1",
        "9",
        "connect from UNDETERMINED (127.0.0.1)",
        "rsync allowed access on module m from UNDETERMINED (127.0.0.1)",
        "rsync on m/none from UNDETERMINED (127.0.0.1)",
        "building file list",
        "rsync: [sender] link_stat \"none\" (in m) failed: No such file or directory (2)",
        "0",
    ];
    assert_eq!(lines, wanted);
    // Another one has no place there, and says so.
    let port = format!("--port={}", it.port);
    let (status, said) = it.lab.rsync(&["--daemon", "--config=conf", "--address=127.0.0.1", "--dparam=pid file=", &port]);
    assert!(status == 10 && said.contains("unable to bind any inbound sockets"), "{status}: {said}");
    let pid = it.lab.read("pid");
    assert!(std::process::Command::new("kill").arg(pid.trim()).status().unwrap().success());
    it.until("end of the daemon", || !it.lab.exists("pid"));
    assert_eq!(it.copy(&["-r", "AT/a", "got"]).0, 10);
}

#[test]
fn a_place_is_free_again_when_its_client_goes() {
    let it = Daemon::new("places", "max connections = 2");
    let (first, said) = it.guest();
    let (second, also) = it.guest();
    assert_eq!((&said[..], &also[..]), ("@RSYNCD: OK", "@RSYNCD: OK"));
    assert_eq!(it.guest().1, "@ERROR: max connections (2) reached -- try again later");
    drop(first);
    it.until("free place", || it.guest().1 == "@RSYNCD: OK");
    drop(second);
    it.until("free place", || it.copy(&["-r", "AT/old", "got"]).0 == 0);
}

/// Some say nothing at all, and some stop in the middle.
#[test]
fn silent_clients_hold_back_no_one() {
    let it = Daemon::new("silent", "timeout = 2");
    let idle: Vec<_> = (0..40).map(|_| TcpStream::connect(("127.0.0.1", it.port)).unwrap()).collect();
    let mut stuck = Vec::new();
    for _ in 0..10 {
        let (guest, said) = it.guest();
        assert_eq!(said, "@RSYNCD: OK");
        stuck.push((guest, Instant::now()));
    }
    let start = Instant::now();
    let (status, said) = it.copy(&["-r", "src/", "AT/"]);
    assert!(status == 0 && start.elapsed() < Duration::from_secs(5), "{status}: {said}");
    assert_eq!(fs::read(it.lab.0.join("dst/a")).unwrap(), b"one\n");
    // Those that the module let in are gone after its timeout, and not before.
    for (guest, since) in &mut stuck {
        assert!(guest.read_to_end(&mut Vec::new()).is_ok(), "{}", it.lab.read("log"));
        let held = since.elapsed().as_millis();
        assert!((1500..6000).contains(&held), "held for {held} ms");
    }
    drop(idle);
}

/// Those that say nothing have so many places, and no more.
#[test]
fn strangers_have_only_so_many_places() {
    let it = Daemon::new("strangers", "[global]\nmax new connections per host = 3");
    let mut idle: Vec<_> = (0..3).map(|_| TcpStream::connect(("127.0.0.1", it.port)).unwrap()).collect();
    let mut more = TcpStream::connect(("127.0.0.1", it.port)).unwrap();
    more.set_read_timeout(Some(WAIT)).unwrap();
    let start = Instant::now();
    let mut heard = Vec::new();
    // It may be told so by the end of the stream or by an error, and hears no greeting.
    let _ = more.read_to_end(&mut heard);
    assert!(heard.is_empty() && start.elapsed() < Duration::from_secs(5), "{heard:?}");
    it.until("word of it", || it.lab.read("log").contains("a connection from 127.0.0.1 was closed"));
    idle.pop();
    it.until("free place", || it.copy(&["-r", "AT/old", "got"]).0 == 0);
    drop(idle);
}

/// What a client says makes no line of its own, and each module has its log.
#[test]
fn a_line_of_the_log_is_the_daemons() {
    let it = Daemon::new("lines", "log file = HERE/%RSYNC_MODULE_NAME%.log\ntransfer logging = yes\nlog format = %o %n %l");
    let (status, said) = it.copy(&["-r", "-M--stderr=bad\nforged", "AT/", "got"]);
    assert_ne!(status, 0, "{said}");
    it.until("word of it", || it.lab.read("m.log").contains("bad'\\#012'forged"));
    assert!(it.lab.read("m.log").lines().all(|line| line.contains("] ")), "{}", it.lab.read("m.log"));
    // The log names a file only once it is there.
    it.lab.write("dst/shut/old", b"", 0);
    it.lab.mode("dst/shut", 0o555);
    let user = bu_sys::user_ids().1 != 0;
    assert_eq!(it.copy(&["src/a", "AT/shut/"]).0, if user { 23 } else { 0 });
    assert_eq!(it.copy(&["src/a", "AT/"]).0, 0);
    it.until("line for the file", || it.lab.read("m.log").contains("recv a 4"));
    assert_eq!(it.lab.read("m.log").contains("recv shut/a"), !user, "{}", it.lab.read("m.log"));
}

/// A file is in the log when it has its own name, whatever other places it was in before.
#[test]
fn the_log_waits_for_the_last_name() {
    let it = Daemon::new("staged", "transfer logging = yes\nlog format = %o %f %l %i");
    for folder in ["dst/temp", "dst/stage"] {
        fs::create_dir(it.lab.0.join(folder)).unwrap();
    }
    fs::hard_link(it.lab.0.join("src/a"), it.lab.0.join("src/also")).unwrap();
    let ways: [&[&str]; 4] =
        [&[], &["--delay-updates"], &["--partial-dir=/stage", "--delay-updates"], &["--temp-dir=/temp", "--partial-dir=/stage", "--delay-updates"]];
    let count = |what: &str| it.lab.read("log").lines().filter(|line| line.contains(what)).count();
    let user = bu_sys::user_ids().1 != 0;
    for (n, way) in ways.into_iter().enumerate() {
        for protocol in ["--protocol=28", "--protocol=29", "--protocol=32"] {
            let old = [count("recv a 4"), count("recv also 4")];
            let _ = (fs::remove_file(it.lab.0.join("dst/a")), fs::remove_file(it.lab.0.join("dst/also")));
            let (status, said) = it.copy(&[&["-rtH", protocol][..], way, &["src/a", "src/also", "AT/"]].concat());
            assert_eq!(status, 0, "{way:?} {protocol}: {said}");
            it.until("end", || count("sent ") > n * 3);
            it.until("line for the file", || count("recv a 4") > old[0]);
            it.until("line for its other name", || count("recv also 4") > old[1]);
            assert_eq!([count("recv a 4"), count("recv also 4")], [old[0] + 1, old[1] + 1], "{way:?} {protocol}");
        }
        it.lab.write("dst/shut/old", b"", 0);
        it.lab.mode("dst/shut", 0o555);
        let (status, said) = it.copy(&[way, &["src/a", "AT/shut/"]].concat());
        if user {
            assert_eq!((status, count("recv shut/")), (23, 0), "{way:?}: {said}\n{}", it.lab.read("log"));
        }
    }
}

/// The names of the daemon's own file stand outside of the frames up to protocol 30, and the client's rules come slowly.
#[test]
fn a_sign_of_life_does_not_go_ahead_of_names() {
    let it = Daemon::new("names", "timeout = 2");
    it.lab.write("dst/list", b"a\n", 0);
    let rules: String = (0..430).map(|n| format!("omitted{n:05}\n")).collect();
    it.lab.write("rules", rules.as_bytes(), 0);
    for protocol in ["--protocol=30", "--protocol=32"] {
        let _ = fs::remove_file(it.lab.0.join("dst/a"));
        let (status, said) =
            it.copy(&["-r", protocol, "--delete", "--files-from=:list", "--exclude-from=rules", "--bwlimit=2", "src/", "AT/"]);
        assert_eq!((status, it.lab.read("dst/a")), (0, "one\n".into()), "{protocol}: {said}");
    }
}

/// What comes ahead of the greeting, here the word of a proxy, takes of the client's 15 seconds.
#[test]
fn the_clock_starts_with_the_connection() {
    let it = Daemon::new("clock", "[global]\nproxy protocol = yes\nproxy protocol hosts = 127.0.0.1");
    let start = Instant::now();
    let mut guest = TcpStream::connect(("127.0.0.1", it.port)).unwrap();
    guest.set_read_timeout(Some(2 * WAIT)).unwrap();
    std::thread::sleep(Duration::from_secs(8));
    guest.write_all(b"PROXY TCP4 192.0.2.1 192.0.2.2 1000 873\r\n").unwrap();
    let mut heard = Vec::new();
    let _ = guest.read_to_end(&mut heard);
    assert!(heard.starts_with(b"@RSYNCD: "), "{}", it.lab.read("log"));
    let held = start.elapsed().as_secs();
    assert!((14..20).contains(&held), "held for {held} s: {}", it.lab.read("log"));
}

/// A file that the module's user cannot read is left out, and is not there for somebody who names it.
#[test]
fn what_nobody_can_read_is_not_there() {
    let it = Daemon::new("unreadable", "ignore nonreadable = yes");
    it.lab.mode("dst/old", 0);
    if bu_sys::user_ids().1 == 0 {
        return;
    }
    assert_eq!(it.copy(&["-r", "AT/", "got"]).0, 0);
    let (status, said) = it.copy(&["--list-only", "AT/old"]);
    assert!(status == 23 && said.contains("link_stat \"old\" (in m) failed: No such file"), "{status}: {said}");
}

/// The sum of a big file takes longer than the other side waits, at each end in turn.
#[test]
fn a_side_that_computes_is_alive() {
    let it = Daemon::new("busy", "timeout = 1");
    for (n, name) in ["src/big", "dst/big"].into_iter().enumerate() {
        it.lab.write(name, b"", n as u64);
        fs::File::options().write(true).open(it.lab.0.join(name)).unwrap().set_len(400_000_000).unwrap();
    }
    for args in [["AT/", "src/"], ["src/", "AT/"]] {
        let (status, said) = it.copy(&["-rc", "--cc=md5", args[0], args[1]]);
        assert_eq!(status, 0, "{args:?}: {said}\n{}", it.lab.read("log"));
    }
}

/// The pid file of a daemon that is gone stays until the new one is whole.
#[test]
fn an_old_pid_file_stays_until_there_is_a_new_one() {
    let lab = Lab::new("old-pid");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let here = lab.0.display().to_string();
    lab.write("conf", format!("pid file = {here}/pid\n[m]\npath = {here}/dst\n").as_bytes(), 0);
    lab.write("pid", b"the old one\n", 0);
    // Nothing can be written to a file.
    let start = format!("ulimit -f 0; trap '' XFSZ; exec {} --daemon --config=conf --address=127.0.0.1 --port={port}", lab::RSYNC);
    let out = std::process::Command::new("sh").args(["-c", &start]).current_dir(&lab.0).output().unwrap();
    assert_eq!((out.status.code(), &*lab.read("pid")), (Some(11), "the old one\n"), "{}", String::from_utf8_lossy(&out.stderr));
    let rest = |lab: &Lab| fs::read_dir(&lab.0).unwrap().filter(|it| it.as_ref().unwrap().file_name().as_encoded_bytes().starts_with(b".pid")).count();
    assert_eq!(rest(&lab), 0);
    fs::hard_link(lab.0.join("pid"), lab.0.join("link")).unwrap();
    let (status, said) = lab.rsync(&["--daemon", "--config=conf", "--address=127.0.0.1", &format!("--port={port}")]);
    assert_eq!((status, &said[..]), (0, ""));
    let it = Daemon { lab, port };
    assert!(it.lab.read("pid").trim().parse::<u32>().is_ok(), "{}", it.lab.read("pid"));
    assert_eq!((&*it.lab.read("link"), rest(&it.lab)), ("the old one\n", 0));
}

/// Another program has the port for IPv4. The daemon says so, and does not start if nothing is left.
#[test]
fn a_port_that_is_taken_is_told() {
    let lab = Lab::new("taken");
    let other = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let here = lab.0.display().to_string();
    lab.write("conf", format!("pid file = {here}/pid\nlog file = {here}/log\n[m]\npath = {here}/dst\n").as_bytes(), 0);
    let (status, said) = lab.rsync(&["--daemon", "--config=conf", &format!("--port={port}")]);
    let it = Daemon { lab, port };
    assert!(said.contains(&format!("cannot listen at 0.0.0.0:{port}")) && matches!(status, 0 | 10), "{status}: {said}");
    if status == 0 {
        it.until("a pid", || it.lab.read("pid").ends_with('\n'));
    }
}
