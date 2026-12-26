//! The end of the machine: what watchdog(8) calls a soft reboot, and the reset without one.
use crate::{
    log::{meaning, say, ALERT, DEBUG, ERR, INFO},
    path, Daemon, HOT, RESET,
};
use bu_sys::signal::{SIGKILL, SIGTERM};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// What is left of the machine, as the last steps see it.
pub trait Machine {
    /// The processes outside this session, but for init, and those that the daemon started,
    /// with what the log keeps of each.
    fn processes(&mut self) -> Vec<(i32, Vec<u8>)>;
    fn signal(&mut self, pid: i32, signal: i32);
    /// The source, target, and type of each mount, in the order that they were made.
    fn mounts(&mut self) -> Vec<[OsString; 3]>;
    fn take(&mut self, step: Step<'_>) -> io::Result<()>;
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step<'a> {
    /// Whether this machine lets the daemon stop it.
    Allowed,
    /// Tell init to start nothing more.
    HoldInit,
    /// Record the shutdown in the login history.
    Record,
    AccountingOff,
    SwapOff,
    Sync,
    Unmount(&'a std::ffi::OsStr),
    ReadOnlyRoot,
    Restart,
    PowerOff,
    /// Halt, and let Ctrl-Alt-Del restart the machine.
    Halt,
}

/// File systems that hold nothing to save.
const NOTHING_TO_SAVE: [&str; 11] = [
    "proc", "sysfs", "devpts", "tmpfs", "devtmpfs", "ramfs", "mqueue", "cgroup", "cgroup2", "tracefs", "squashfs",
];

const SENDMAIL: &str = "/usr/lib/sendmail";

impl Daemon {
    /// Stop the machine because of an error. This returns only when that cannot be done.
    pub fn shut_down(&mut self, code: i32, machine: &mut impl Machine) {
        say!(
            self.log,
            ALERT,
            format!("shutting down the system because of error {code} = '{}'", meaning(code))
        );
        // Where the kernel would refuse the end, as in many containers, nothing must be ended.
        // The timer of a device needs no leave.
        if let Err(e) = machine.take(Step::Allowed) {
            if !self.device.as_ref().is_some_and(|device| device.resets) {
                let reason = bu_sys::errno::reason(&e);
                say!(self.log, ERR, "cannot restart this system (", reason, "), so nothing is stopped");
                return;
            }
        }
        // From here on, a signal changes nothing.
        self.stopped = false;
        self.ending = true;
        if code != RESET {
            self.mail(code);
            self.stop_processes(machine);
        }
        self.remove_pid_file();
        // An open file would keep its file system from being unmounted.
        self.heartbeat = None;
        if code != RESET {
            let _ = machine.take(Step::Record);
            if let Err(e) = machine.take(Step::AccountingOff) {
                say!(self.log, ERR, "failed stopping acct() (", bu_sys::errno::reason(&e), ")");
            }
            let _ = machine.take(Step::Sync);
            let _ = machine.take(Step::SwapOff);
            self.unmount(machine);
        }
        let _ = machine.take(Step::Sync);
        let last = match (code, self.config.power_off) {
            (HOT, true) => Step::PowerOff,
            (HOT, false) => Step::Halt,
            _ => Step::Restart,
        };
        if let (Step::Restart, Some(device)) = (last, self.device.take()) {
            // The hardware resets the machine best. Where it does not, the kernel has to.
            if device.resets {
                device.set_timeout(1, &self.log);
                std::thread::sleep(Duration::from_secs(240));
            }
        }
        if let Err(e) = machine.take(last) {
            say!(self.log, ERR, "cannot stop the system (", bu_sys::errno::reason(&e), ")");
        }
    }

    /// Tell the administrator, while there is still something to send mail with.
    fn mail(&mut self, code: i32) {
        const FOR_DELIVERY: Duration = Duration::from_secs(10);
        let Some(admin) = self.config.admin.clone() else {
            return;
        };
        let start = Instant::now();
        let mut command = Command::new(SENDMAIL);
        command
            .arg("-i")
            .arg(path(&admin))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = match self.spawn(command) {
            Ok(child) => child,
            Err(e) => {
                let number = e.raw_os_error().unwrap_or_default();
                let text = format!(" does not exist or is not executable (errno = {number})");
                say!(self.log, ERR, SENDMAIL, text);
                return;
            }
        };
        let host = bu_sys::system_fields().map(|fields| fields[1].clone()).unwrap_or_default();
        let ending = match code {
            HOT => "It is too hot to keep on working. The system will be halted!\n".to_owned(),
            _ => format!("The system will be rebooted because of error {code}!\n"),
        };
        let text = [
            b"To: ",
            &admin[..],
            b"\nSubject: ",
            host.as_encoded_bytes(),
            b" is going down!\n\nMessage from watchdog:\n",
            ending.as_bytes(),
        ];
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(&text.concat());
        }
        let _ = self.wait(&mut child, Some(FOR_DELIVERY));
        // The delivery itself goes on after the command.
        let _ = self.nap(FOR_DELIVERY.saturating_sub(start.elapsed()));
    }

    fn stop_processes(&mut self, machine: &mut impl Machine) {
        let _ = machine.take(Step::HoldInit);
        let kept = self.config.log_directory.as_ref().filter(|_| self.verbose() || self.config.log_killed);
        let name = kept.map(|directory| path(directory).join("killall5.log"));
        let mut dump = name.as_ref().and_then(|name| File::create(name).ok());
        if let (Some(name), true) = (&name, self.verbose()) {
            say!(self.log, DEBUG, "Opened dump file ", name.as_os_str().as_encoded_bytes());
        }
        let delay = self.config.sigterm_delay.max(2) as u64;
        for (signal, delay) in [(SIGTERM, delay), (SIGKILL, 1)] {
            let running = machine.processes();
            if let Some(dump) = &mut dump {
                let _ = write_down(dump, signal, &running);
            }
            for (pid, _) in &running {
                machine.signal(*pid, signal);
            }
            // The rest ends as soon as nobody is left to wait for.
            let start = Instant::now();
            while start.elapsed().as_secs() < delay && !machine.processes().is_empty() {
                let _ = self.nap(Duration::from_millis(200));
            }
        }
    }

    fn unmount(&self, machine: &mut impl Machine) {
        let mut mounts = machine.mounts();
        mounts.retain(|[source, target, kind]| {
            let keep = !NOTHING_TO_SAVE.iter().any(|name| kind == name);
            say!(
                self.log,
                INFO,
                if keep { "listing " } else { "skip " },
                source.as_encoded_bytes(),
                " ",
                target.as_encoded_bytes(),
                " type ",
                kind.as_encoded_bytes()
            );
            keep && target != "/"
        });
        for [_, target, _] in mounts.iter().rev() {
            say!(self.log, INFO, "unmounting ", target.as_encoded_bytes());
            if let Err(e) = machine.take(Step::Unmount(target)) {
                let reason = bu_sys::errno::reason(&e);
                say!(self.log, ERR, "could not unmount ", target.as_encoded_bytes(), " (", reason, ")");
            }
        }
        say!(self.log, INFO, "remounting read-only /");
        if let Err(e) = machine.take(Step::ReadOnlyRoot) {
            say!(self.log, ERR, "could not remount / (", bu_sys::errno::reason(&e), ")");
        }
    }
}

/// log-killed-pids: what each process was, just before it got the signal.
fn write_down(dump: &mut File, signal: i32, running: &[(i32, Vec<u8>)]) -> io::Result<()> {
    let now = || bu_utmp::date(&bu_utmp::zone(), bu_utmp::now(), "%a %b %e %H:%M:%S %Y");
    writeln!(dump, "sig = {signal} on {}", now())?;
    for (_, record) in running {
        dump.write_all(record)?;
        dump.write_all(b"\n")?;
    }
    writeln!(dump, "Done at {}", now())
}

/// The machine that this runs on.
#[cfg(target_os = "linux")]
pub struct Real;
#[cfg(target_os = "linux")]
impl Machine for Real {
    fn processes(&mut self) -> Vec<(i32, Vec<u8>)> {
        /// PF_KTHREAD of proc_pid_stat(5): a thread of the kernel.
        const KERNEL_THREAD: i128 = 0x0020_0000;
        let files = bu_proc::Proc::new("/");
        let own = std::process::id();
        let session = files.stat(own).ok().and_then(|stat| stat.field(6));
        let ended = |stat: &bu_proc::Stat| {
            stat.pid <= 1
                || stat.pid == own
                || stat.state == b'Z'
                || stat.field(6) == session && stat.ppid != own
                || stat.field(9).is_some_and(|flags| flags & KERNEL_THREAD != 0)
        };
        let list = files.select(|stat| !ended(stat)).unwrap_or_default();
        let record = |pid: u32| {
            let words = files.cmdline(pid).unwrap_or_default().join(&b' ');
            [&words[..], b"\n", &files.record(format!("{pid}/stat")).unwrap_or_default()].concat()
        };
        list.iter().map(|stat| (stat.pid as i32, record(stat.pid))).collect()
    }
    fn signal(&mut self, pid: i32, signal: i32) {
        let _ = bu_sys::process::kill(pid, signal);
    }
    fn mounts(&mut self) -> Vec<[OsString; 3]> {
        let mounts = bu_mount::mounts().unwrap_or_default();
        mounts.into_iter().map(|m| [m.source, m.target, m.kind]).collect()
    }
    fn take(&mut self, step: Step<'_>) -> io::Result<()> {
        use bu_sys::power::{self, Stop};
        use std::ffi::OsStr;
        // mount(2) and umount2(2), libc crate constants.
        const FORCE: u32 = 1;
        const READ_ONLY_REMOUNT: u64 = 1 | 32;
        let none = OsStr::new("");
        match step {
            Step::Allowed => power::allowed(),
            Step::HoldInit => bu_sys::process::kill(1, bu_sys::signal::SIGTSTP),
            Step::Record => bu_initctl::records().shutdown(),
            Step::AccountingOff => bu_sys::procctl::accounting(None),
            Step::SwapOff => {
                let areas = std::fs::read_to_string("/proc/swaps")?;
                for area in areas.lines().skip(1).filter_map(|line| line.split_whitespace().next()) {
                    let area = bu_mount::unescape(area.as_bytes());
                    let _ = bu_sys::swap::off(area.as_ref());
                }
                Ok(())
            }
            Step::Sync => {
                bu_sys::sync_storage();
                Ok(())
            }
            Step::Unmount(target) => {
                // In the foreground, the daemon is still where it was started.
                let _ = std::env::set_current_dir("/");
                bu_sys::unmount(target, FORCE)
            }
            Step::ReadOnlyRoot => {
                bu_sys::disk::attach(OsStr::new("/"), OsStr::new("/"), none, READ_ONLY_REMOUNT, none)
            }
            Step::Restart => Err(power::stop(Stop::Restart)),
            Step::PowerOff => Err(power::stop(Stop::PowerOff)),
            Step::Halt => Err(power::stop(Stop::Halt)),
        }
    }
}

/// Init ends the services of Breenix and its machine, so the daemon asks it to.
#[cfg(target_os = "breenix")]
impl Daemon {
    pub fn ask_init(&mut self, code: i32) {
        const FOR_INIT: Duration = Duration::from_secs(120);
        say!(
            self.log,
            ALERT,
            format!("shutting down the system because of error {code} = '{}'", meaning(code))
        );
        self.stopped = false;
        self.ending = true;
        let request = match (code, self.config.power_off) {
            (RESET, _) => "shutdown reboot force",
            (HOT, true) => "shutdown poweroff",
            (HOT, false) => "shutdown halt",
            _ => "shutdown reboot",
        };
        // Nothing resets the machine faster than its hardware. Without that, only init can.
        if code == RESET {
            self.reset(FOR_INIT);
        } else {
            self.mail(code);
        }
        match bu_initctl::send(request) {
            // Init ends this daemon with the other services.
            Ok(()) => {
                let start = Instant::now();
                while start.elapsed() < FOR_INIT {
                    let _ = self.nap(Duration::from_secs(1));
                }
            }
            Err(e) => say!(self.log, ERR, "cannot stop the system (", e.to_string(), ")"),
        }
        self.reset(FOR_INIT);
    }
    /// Have the device reset the machine, if there is one that can.
    fn reset(&mut self, patience: Duration) {
        bu_sys::sync_storage();
        if let Some(device) = self.device.take().filter(|device| device.resets) {
            device.set_timeout(1, &self.log);
            std::thread::sleep(patience);
        }
    }
}
