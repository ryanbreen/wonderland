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
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        // It says in the foreground that it cannot listen, and is in the background when this returns.
        let (status, said) = lab.rsync(&["--daemon", "--config=conf", "--address=127.0.0.1", &format!("--port={port}")]);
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
    let mut idle: Vec<_> = (0..40).map(|_| TcpStream::connect(("127.0.0.1", it.port)).unwrap()).collect();
    let mut stuck: Vec<_> = (0..10).map(|_| it.guest().0).collect();
    let start = Instant::now();
    let (status, said) = it.copy(&["-r", "src/", "AT/"]);
    assert!(status == 0 && start.elapsed() < Duration::from_secs(5), "{status}: {said}");
    // Those that the module let in are gone after its timeout.
    for guest in &mut stuck {
        guest.set_read_timeout(Some(WAIT)).unwrap();
        assert!(guest.read_to_end(&mut Vec::new()).is_ok(), "{}", it.lab.read("log"));
    }
    idle.clear();
    assert_eq!(fs::read(it.lab.0.join("dst/a")).unwrap(), b"one\n");
}
