use super::*;
use end::{Machine, Step};
use std::path::PathBuf;

/// A daemon that may change nothing, over a system made of files.
struct System {
    root: PathBuf,
    daemon: Daemon,
}
impl System {
    fn new(name: &str, settings: &str) -> Self {
        let root = std::env::temp_dir().join(format!("watchdog-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("proc/net")).unwrap();
        let mut config = Config::default();
        config.admin = None;
        let options = Options { no_action: true, ..Options::default() };
        let mut log = Log::new();
        log.screen = false;
        config.read(settings.as_bytes(), &log);
        log.kept.take();
        let daemon = Daemon::new(options, config, log, Proc::new(&root));
        Self { root, daemon }
    }
    fn file(&self, name: &str, text: &str) {
        std::fs::write(self.root.join("proc").join(name), text).unwrap();
    }
    /// A script, and its name.
    fn program(&self, name: &str, text: &str) -> Vec<u8> {
        use std::os::unix::fs::PermissionsExt;
        let name = self.root.join(name);
        std::fs::write(&name, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&name, std::fs::Permissions::from_mode(0o755)).unwrap();
        name.into_os_string().into_encoded_bytes()
    }
    /// The lines of one round.
    fn round(&mut self) -> Vec<String> {
        self.daemon.round += 1;
        self.daemon.check_all().unwrap();
        self.daemon.log.kept.take()
    }
}
impl Drop for System {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

// The lines are those of Debian's watchdog 5.16-1.1, which got the same files through a library
// of ours that opened them in place of the ones in /proc.
#[test]
fn a_load_is_compared_in_whole_numbers() {
    let mut system = System::new("load", "verbose=1\nmax-load-1=4\nretry-timeout=0\n");
    for (load, lines) in [
        ("3.99 1.00 0.50 1/100 200\n", &["current load is 3 1 0"][..]),
        ("4.90 3.90 2.90 1/2 3\n", &["current load is 4 3 2"]),
        (
            "5.5 3.1 1.0 1/100 200\n",
            &[
                "current load is 5 3 1",
                "loadavg 5 3 1 is higher than the given threshold 4 3 2!",
                "Repair attempt 1 for <load-average>",
                "Shutdown blocked by --no-action (error 253 = 'load average too high')",
            ],
        ),
        (
            "1 2\n",
            &[
                "/proc/loadavg does not contain any data (read = 1 2\n)",
                "Repair count exceeded (2 for <load-average>)",
                "Shutdown blocked by --no-action (error 251 = 'loadavg contains no data')",
            ],
        ),
    ] {
        system.file("loadavg", load);
        assert_eq!(system.round(), lines);
    }
}

#[test]
fn memory_and_swap_are_counted_in_pages() {
    let mut system = System::new("memory", "verbose=1\nmin-memory=10\nmax-swap=5\n");
    let table = |cached: u64, free: u64| {
        format!("MemFree: 0 kB\nBuffers: 0 kB\nCached: {cached} kB\nSwapTotal: 1000 kB\nSwapFree: {free} kB\n")
    };
    let page = PAGE / 1024;
    system.file("meminfo", &table(10 * page, 1000 - 5 * page));
    let text = |free, used, left| format!("currently there are {free} kB usable memory and {used} of {left} swap used");
    assert_eq!(system.round(), [text(10 * page, 5 * page, 1000 - 5 * page)]);
    system.file("meminfo", &table(10 * page - 1, 999 - 5 * page));
    let (free, used) = (10 * page - 1, 5 * page + 1);
    assert_eq!(
        system.round(),
        [
            text(free, used, 1000 - used),
            format!("memory available {free} kB is less than 10 pages"),
            format!("swap used {used} kB is more than 5 pages"),
            format!("Shutdown blocked by --no-action (error 12 = '{}')", meaning(12)),
        ]
    );
}

/// The daemon must not make the kernel end a program for want of the memory that it asks for.
#[test]
fn a_block_that_the_system_lacks_is_not_tried() {
    let mut system = System::new("block", "allocatable-memory=2147483647\n");
    system.file("meminfo", "MemAvailable: 4096 kB\nSwapFree: 0 kB\n");
    let bytes = 2147483647 * PAGE;
    assert_eq!(
        system.round(),
        [format!("cannot allocate {bytes} bytes (errno = 12 = 'Cannot allocate memory')")]
    );
}

#[test]
fn an_interface_has_to_receive() {
    let mut system = System::new("interface", "verbose=1\ninterface=eth0\ninterface=eth0:1\ninterface=eth\n");
    let table = |bytes| format!("Inter-| Receive\n face |bytes\n    lo: 5 0\n  eth0:{bytes} 1 0\n");
    system.file("net/dev", &table(100));
    assert_eq!(system.round(), ["device eth0 received 100 bytes"]);
    assert_eq!(
        system.round(),
        ["device eth0 received 100 bytes", "device eth0 did not receive anything since last check"]
    );
    system.file("net/dev", &table(101));
    assert_eq!(system.round(), ["device eth0 received 101 bytes"]);
}

#[test]
fn only_the_reply_to_this_request_counts() {
    let request = checks::echo(0x1234, 2, 1, 7);
    // RFC 1071: the sum of a packet with its checksum in place is all ones.
    let sum: u32 = request.chunks(2).map(|p| u32::from(u16::from_be_bytes([p[0], p[1]]))).sum();
    assert_eq!((sum & 0xffff) + (sum >> 16), 0xffff);
    let packet = |icmp: &[u8]| [&[0x46; 1][..], &[0; 23], icmp].concat();
    let mut reply = request;
    reply[0] = 0;
    assert!(checks::answers(&packet(&reply), &request));
    assert!(!checks::answers(&packet(&request), &request));
    let mut late = checks::echo(0x1234, 2, 1, 6);
    late[0] = 0;
    assert!(!checks::answers(&packet(&late), &request));
    assert!(!checks::answers(&packet(&reply[..40]), &request));
}

/// A machine that writes down what is done to it.
#[derive(Default)]
struct Paper {
    done: Vec<String>,
    /// These end only when they are killed.
    stubborn: Vec<i32>,
    refuses: bool,
}
impl Machine for Paper {
    fn processes(&mut self) -> Vec<(i32, Vec<u8>)> {
        self.stubborn.iter().map(|&pid| (pid, b"program".to_vec())).collect()
    }
    fn signal(&mut self, pid: i32, signal: i32) {
        self.done.push(format!("signal {signal} to {pid}"));
        if signal == SIGKILL {
            self.stubborn.retain(|&other| other != pid);
        }
    }
    fn mounts(&mut self) -> Vec<[OsString; 3]> {
        let row = |[a, b, c]: [&str; 3]| [a.into(), b.into(), c.into()];
        [
            ["/dev/sda1", "/", "ext4"],
            ["proc", "/proc", "proc"],
            ["/dev/sda2", "/home", "ext4"],
            ["server:/a", "/home/net", "nfs4"],
        ]
        .map(row)
        .into()
    }
    fn take(&mut self, step: Step<'_>) -> io::Result<()> {
        self.done.push(format!("{step:?}"));
        match step {
            Step::Allowed if self.refuses => Err(io::ErrorKind::PermissionDenied.into()),
            _ => Ok(()),
        }
    }
}
fn end(settings: &str, code: i32, mut machine: Paper) -> Vec<String> {
    let mut system = System::new(&format!("end-{code}-{}", machine.refuses), settings);
    system.daemon.shut_down(code, &mut machine);
    machine.done
}

#[test]
fn the_end_comes_in_order() {
    let machine = Paper { stubborn: vec![7], ..Paper::default() };
    let settings = "sigterm-delay=0\nlog-dir=\n";
    assert_eq!(
        end(settings, LOAD, machine),
        [
            "Allowed",
            "HoldInit",
            "signal 15 to 7",
            "signal 9 to 7",
            "Record",
            "AccountingOff",
            "Sync",
            "SwapOff",
            "Unmount(\"/home/net\")",
            "Unmount(\"/home\")",
            "ReadOnlyRoot",
            "Sync",
            "Restart",
        ]
    );
    // A hard reset leaves everything as it is.
    assert_eq!(end(settings, RESET, Paper::default()), ["Allowed", "Sync", "Restart"]);
    assert_eq!(end(settings, HOT, Paper::default()).last().unwrap(), "PowerOff");
    let settings = "log-dir=\ntemp-power-off=no\n";
    assert_eq!(end(settings, HOT, Paper::default()).last().unwrap(), "Halt");
}

#[test]
fn nothing_is_ended_where_the_machine_cannot_be() {
    let machine = Paper { refuses: true, stubborn: vec![7], ..Paper::default() };
    assert_eq!(end("", LOAD, machine), ["Allowed"]);
}

/// The test takes longer than it may, and would pass before the next round.
#[test]
fn a_test_that_passes_too_late_fails() {
    let mut system = System::new("late", "verbose=1\ntest-timeout=1\nretry-timeout=0\nrepair-maximum=0\n");
    let program = system.program("slow", "sleep 2");
    system.daemon.tests.push(Test::new(&program, false));
    system.round();
    system.daemon.nap(Duration::from_millis(2500)).unwrap();
    let name = String::from_utf8(program).unwrap();
    // The first line is the signal to it.
    assert_eq!(
        system.round()[1..],
        [format!("test-binary {name} exceeded time limit 1"), format!("Shutdown blocked by --no-action (error 247 = '{}')", meaning(LATE))]
    );
}

/// The same while nobody looks, as when a sync takes long: the test ends well after its limit.
#[test]
fn a_test_that_passes_too_late_unseen_fails() {
    let mut system = System::new("unseen", "test-timeout=1\nretry-timeout=0\nrepair-maximum=0\nverbose=1\n");
    let programs = [system.program("slow", "sleep 1.6"), system.program("quick", "sleep 0.2")];
    system.daemon.tests.extend(programs.iter().map(|program| Test::new(program, false)));
    system.round();
    std::thread::sleep(Duration::from_millis(2200));
    let [slow, quick] = programs.map(|name| String::from_utf8(name).unwrap());
    assert_eq!(
        system.round(),
        [
            format!("test-binary {slow} exceeded time limit 1"),
            format!("test binary {quick} returned 0 = 'no error'"),
            format!("Shutdown blocked by --no-action (error 247 = '{}')", meaning(LATE)),
        ]
    );
    system.daemon.end_tests();
}

/// Debian's watchdog gives the check its time again only after a repair that counts. Later, each
/// round says that the check fails.
#[test]
fn a_check_past_its_repairs_fails_in_each_round() {
    let mut system = System::new("count", "file=/missing/file\nretry-timeout=1\nverbose=1\n");
    let lines = |time: &str, end: &str| {
        let time = format!("Retry {time} seconds for /missing/file");
        [time, end.into(), format!("Shutdown blocked by --no-action (error 2 = '{}')", meaning(2))]
    };
    assert_eq!(system.round().len(), 1);
    std::thread::sleep(Duration::from_millis(1600));
    assert_eq!(system.round()[1..], lines("timed-out at 2", "Repair attempt 1 for /missing/file"));
    assert_eq!(system.round().len(), 1);
    std::thread::sleep(Duration::from_millis(1600));
    for count in [2, 3] {
        let end = format!("Repair count exceeded ({count} for /missing/file)");
        assert_eq!(system.round()[1..], lines("timed-out at 2", &end));
    }
}

/// A test that ends in good order can leave a process in its group.
#[test]
fn nothing_of_a_test_that_has_ended_is_left_behind() {
    let mut system = System::new("left", "");
    system.daemon.proc = std::sync::Arc::new(Proc::new("/"));
    let program = system.program("test", "(trap '' TERM; echo; while :; do sleep 0.1; done) >$0.ready 2>&1 &\necho $! > $0.pid");
    system.daemon.tests.push(Test::new(&program, false));
    system.round();
    let start = Instant::now();
    while system.daemon.left.is_empty() && start.elapsed() < Duration::from_secs(10) {
        system.daemon.nap(Duration::from_millis(100)).unwrap();
        system.daemon.poll_tests();
    }
    let pid = count(&std::fs::read(path(&[&program[..], b".pid"].concat())).unwrap()) as u32;
    let runs = |system: &System| system.daemon.proc.stat(pid).is_ok_and(|stat| stat.state != b'Z');
    assert!(runs(&system));
    // A group of which nothing is known any more may be another's.
    let own = std::mem::take(&mut system.daemon.left);
    system.daemon.finish(&mut [], vec![Group { id: own[0].id, members: vec![(pid, Some(1))] }]);
    assert!(runs(&system));
    system.daemon.left = own;
    system.daemon.end_tests();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!runs(&system));
}

#[test]
fn no_program_is_left_behind() {
    let mut system = System::new("stop", "");
    // The one ends in good order, and the other has to be killed.
    let polite = system.program("polite", "trap 'echo ended > $0.end; exit' TERM; while :; do sleep 0.1; done");
    let deaf = system.program("deaf", "echo $$ > $0.pid; trap '' TERM; while :; do sleep 0.1; done");
    for name in [&polite, &deaf] {
        system.daemon.tests.push(Test::new(name, false));
    }
    system.round();
    system.daemon.nap(Duration::from_millis(500)).unwrap();
    let start = Instant::now();
    system.daemon.end_tests();
    assert!(start.elapsed() < Duration::from_secs(5));
    let end = [&polite[..], b".end"].concat();
    assert_eq!(std::fs::read_to_string(path(&end)).unwrap(), "ended\n");
    let pid = std::fs::read(path(&[&deaf[..], b".pid"].concat())).unwrap();
    assert!(bu_sys::process_gone(count(&pid) as i32));
}

/// A signal that is blocked in the daemon has to reach what it starts.
#[test]
fn a_late_repair_can_clean_up() {
    let mut system = System::new("clean", "repair-timeout=1\n");
    system.daemon.mask = sigmask(SIGTERM);
    let repair = system.program("fix", "trap 'echo cleaned > $0.end; exit' TERM; while :; do sleep 0.1; done");
    sigprocmask(SIG_BLOCK, Some(&sigmask(SIGTERM)), None).unwrap();
    assert_eq!(system.daemon.repair(&repair, &[]).unwrap(), LATE);
    let end = [&repair[..], b".end"].concat();
    assert_eq!(std::fs::read_to_string(path(&end)).unwrap(), "cleaned\n");
}

/// A signal to stop can come while a repair is ended, which then counts as a success. What is left
/// of the round must not restart the machine for all that.
#[test]
fn the_rest_of_a_round_restarts_nothing_after_a_signal() {
    let mut system = System::new("signal", "verbose=1\nretry-timeout=0\nmin-memory=10\n");
    system.file("meminfo", "MemFree: 0 kB\n");
    let program = system.program("reset", "exit 255");
    system.daemon.tests.push(Test::new(&program, false));
    system.round();
    system.daemon.nap(Duration::from_millis(500)).unwrap();
    system.daemon.stopped = true;
    let lines = system.round();
    // Both checks failed: the memory, which has no second chance, and the test, which asks for a
    // restart.
    assert!(lines.iter().any(|line| line.starts_with("memory available")), "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("returned 255")), "{lines:?}");
    assert!(!lines.iter().any(|line| line.starts_with("Shutdown")), "{lines:?}");
}

/// A service that owns its PID file must not be able to hold the daemon up.
#[test]
fn a_pid_file_has_to_be_a_file() {
    let mut system = System::new("pid", "retry-timeout=0\n");
    let name = system.root.join("service.pid");
    system.daemon.pidfiles = Target::list(&[name.as_os_str().as_bytes().to_vec()]);
    std::os::unix::fs::symlink("/dev/zero", &name).unwrap();
    assert_eq!(system.round().len(), 1);
    std::fs::remove_file(&name).unwrap();
    std::fs::write(&name, format!("{}\n", std::process::id())).unwrap();
    assert!(system.round().is_empty());
}

/// Only a watchdog is written to: a disk would lose what it starts with.
#[test]
fn a_file_is_no_device() {
    let system = System::new("device", "");
    let name = system.root.join("disk");
    std::fs::write(&name, "table").unwrap();
    let name = name.as_os_str().as_bytes();
    assert!(Device::open(name, &system.daemon.config, &system.daemon.log).is_none());
    assert_eq!(system.daemon.log.kept.take().len(), 1);
    assert!(Heartbeat::open(b"/dev/null", 3).is_err());
}
