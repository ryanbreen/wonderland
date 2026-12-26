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
