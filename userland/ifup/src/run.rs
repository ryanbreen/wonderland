//! The steps for one interface, and the record of what is configured.
use crate::pattern::fits;
use crate::{
    config::{reason, say, Config, Mapping, Stanza},
    methods::{complete, vlan, Action, Client, Job, Native},
};
use bu_netcfg::{glob, optional, prefix, Net, Result};
use bu_sys::{
    handlers::caught,
    process::flock,
    shell,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGPIPE, SIGTERM, SIG_IGN},
};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    net::{Ipv4Addr as Ip, Ipv6Addr},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

/// The variables that tell a nested call which interfaces are in progress.
const HELD: &str = "IFUPDOWN_";
/// LOCK_EX of flock(2), which waits for its turn, and LOCK_NB, which doesn't.
const EXCLUSIVE: i32 = 2;
const AT_ONCE: i32 = 4;

/// IFA_F_TENTATIVE of the kernel's if_addr.h: an address that is not yet known
/// to be the only one of its kind, and that nothing can use.
const TENTATIVE: u32 = 0x40;

/// The signals that stop this program, with their names in strsignal(3).
const STOP: [(i32, &str); 3] = [
    (SIGINT, "Interrupt"),
    (SIGTERM, "Terminated"),
    (SIGHUP, "Hangup"),
];

/// While this lives, a signal does not end the process at once, so that the
/// record can follow what became of the interface. That holds for SIGPIPE too,
/// which a message gets when nobody reads it any more. The commands start with
/// the usual actions: exec(2) resets one that has a function.
struct Guard(Vec<(i32, Sigaction)>);
impl Guard {
    fn new() -> Self {
        let mut before = Vec::new();
        for signal in STOP.map(|s| s.0).into_iter().chain([SIGPIPE]) {
            let mut old = Sigaction::default();
            let known = sigaction(signal, None, Some(&mut old)).is_ok();
            // A signal that the caller ignores stays ignored.
            if known
                && old.handler != SIG_IGN
                && sigaction(signal, Some(&Sigaction::counted()), None).is_ok()
            {
                before.push((signal, old));
            }
        }
        Self(before)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        for (signal, old) in &self.0 {
            let _ = sigaction(*signal, Some(old), None);
        }
    }
}

pub struct Runner<'a> {
    pub net: &'a mut Net,
    pub config: Config,
    pub cmd: &'a str,
    pub up: bool,
    pub dry: bool,
    /// Whether to show the commands and record nothing, but run them all the same.
    pub blind: bool,
    pub verbose: bool,
    pub force: bool,
    pub ignore: bool,
    pub scripts: bool,
    pub mappings: bool,
    pub all: bool,
    /// What --allow or -a selects.
    pub class: Option<Vec<u8>>,
    /// The interfaces that --allow selects.
    pub only: Option<Vec<Vec<u8>>>,
    /// The patterns of -X. They hold for what comes with an interface too.
    pub excluded: Vec<Vec<u8>>,
    /// Options from the command line, in place of the ones in the file.
    pub options: Vec<(Vec<u8>, Vec<u8>)>,
    pub dir: PathBuf,
    /// The interfaces in progress, each with its phase.
    pub held: Vec<(Vec<u8>, &'static str)>,
    /// Whether the message about a signal is out.
    pub told: Cell<bool>,
}

/// An IPv6 address of an interface, with its prefix length, scope, and flags.
type Address = (Ipv6Addr, u32, u32, u32);
/// Whether an address like this is there and has passed duplicate address
/// detection. Before that, no program can use it.
fn usable(list: &[Address], like: impl Fn(Ipv6Addr) -> bool) -> bool {
    let mut like = list.iter().filter(|a| like(a.0));
    like.any(|a| a.3 & TENTATIVE == 0)
}

/// The old and the new names of interfaces.
type Pairs = Vec<(Vec<u8>, Vec<u8>)>;

/// What a command needs to know of its interface.
struct Subject<'a> {
    dev: &'a [u8],
    logical: &'a [u8],
    stanza: &'a Stanza,
}

/// A name that stays one word in the shell. The kernel allows more.
fn plain(dev: &[u8]) -> bool {
    let safe = |b: &u8| b.is_ascii_alphanumeric() || !b.is_ascii() || b"_.:-+@,%".contains(b);
    !dev.is_empty() && dev[0] != b'-' && dev.iter().all(safe)
}
/// The first line of the file of an interface: its logical name, if it is
/// configured.
fn first(data: &[u8]) -> Option<Vec<u8>> {
    let line = data.split(|b| *b == b'\n').next()?.trim_ascii();
    (!line.is_empty()).then(|| line.to_vec())
}
fn held(dev: &[u8]) -> Vec<u8> {
    let word = |b: &u8| if b.is_ascii_alphanumeric() { *b } else { b'_' };
    HELD.bytes().chain(dev.iter().map(word)).collect()
}

impl Runner<'_> {
    pub fn say(&self, parts: &[&[u8]]) {
        say(self.cmd, parts);
    }
    fn trace(&self, line: &[u8]) {
        if self.dry || self.blind || self.verbose {
            let _ = io::stderr().lock().write_all(&[line, b"\n"].concat());
        }
    }
    /// Whether to go on after a step.
    fn on(&self, worked: bool) -> bool {
        worked || (!self.up || self.ignore) && !self.stopped()
    }
    /// Whether a signal has asked for the end. What is running then ends by
    /// itself, and nothing else starts.
    pub fn stopped(&self) -> bool {
        let Some((_, name)) = STOP.iter().find(|s| caught(s.0) != 0) else {
            return false;
        };
        if !self.told.replace(true) {
            let line = format!("Got signal {name}, terminating...\n");
            let _ = io::stderr().lock().write_all(line.as_bytes());
        }
        true
    }
    pub fn excludes(&self, dev: &[u8]) -> bool {
        self.excluded.iter().any(|p| glob(p, dev))
    }

    fn command(&self, program: &str, s: &Subject, phase: &str) -> Command {
        let mut p = Command::new(program);
        p.env_clear();
        for (key, value) in std::env::vars_os() {
            if key.as_bytes().starts_with(HELD.as_bytes()) {
                p.env(key, value);
            }
        }
        for (dev, phase) in &self.held {
            p.env(OsStr::from_bytes(&held(dev)), phase);
        }
        p.env("IFACE", OsStr::from_bytes(s.dev))
            .env("LOGICAL", OsStr::from_bytes(s.logical))
            .env("ADDRFAM", OsStr::from_bytes(&s.stanza.family))
            .env("METHOD", OsStr::from_bytes(&s.stanza.method))
            .env("MODE", if self.up { "start" } else { "stop" })
            .env("PHASE", phase)
            .env("VERBOSITY", if self.verbose { "1" } else { "0" })
            .env(
                "PATH",
                "/usr/lib/ifupdown:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            );
        if let Some(class) = &self.class {
            p.env("CLASS", OsStr::from_bytes(class));
        }
        for (key, value) in s.stanza.options() {
            let letters = key.iter().filter_map(|b| match b {
                b'-' | b'_' => Some(b'_'),
                b if b.is_ascii_alphanumeric() => Some(b.to_ascii_uppercase()),
                _ => None,
            });
            let name: Vec<_> = b"IF_".iter().copied().chain(letters).collect();
            p.env(OsStr::from_bytes(&name), OsStr::from_bytes(value));
        }
        p
    }
    /// Run a command to its end. It has said itself what went wrong, unless it
    /// did not start.
    fn finish(&self, mut p: Command) -> bool {
        let child = match p.spawn() {
            Ok(child) => child.id() as i32,
            Err(e) => {
                let program = p.get_program().as_bytes().to_vec();
                self.say(&[&program, b": ", reason(&e).as_bytes()]);
                return false;
            }
        };
        loop {
            match shell::wait(child, true, false) {
                Ok(Some((_, status))) => return status.success(),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    // A second signal does not wait for the command.
                    let signals: u32 = STOP.iter().map(|s| caught(s.0)).sum();
                    if self.stopped() && signals > 1 {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
    fn shell(&self, text: &[u8], s: &Subject, phase: &str) -> bool {
        let mut p = self.command("/bin/sh", s, phase);
        p.arg("-c").arg(OsStr::from_bytes(text));
        self.finish(p)
    }

    /// Run the programs of a directory such as /etc/network/if-up.d.
    fn programs(&self, s: &Subject, before: bool) -> bool {
        let mut quiet = self.config.no_scripts.iter();
        if !self.scripts || quiet.any(|p| glob(p, s.dev) || glob(p, s.logical)) {
            return true;
        }
        let (name, phase) = match (self.up, before) {
            (true, true) => ("pre-up", "pre-up"),
            (true, false) => ("up", "post-up"),
            (false, true) => ("down", "pre-down"),
            (false, false) => ("post-down", "post-down"),
        };
        let path = format!("/etc/network/if-{name}.d");
        let none = self.dry || self.net.fixture() || !Path::new(&path).is_dir();
        if !none && self.stopped() {
            return false;
        }
        let mut words = Vec::new();
        if self.up && !self.ignore {
            words.push("--exit-on-error");
        }
        if self.verbose {
            words.push("--verbose");
        }
        words.push(&path);
        self.trace(format!("run-parts {}", words.join(" ")).as_bytes());
        if none {
            return true;
        }
        let mut p = self.command("/usr/bin/run-parts", s, phase);
        p.args(words);
        self.finish(p)
    }
    /// The programs that -a runs once, before and after all interfaces.
    pub fn everything(&self, before: bool) -> bool {
        let stanza = Stanza {
            family: b"meta".to_vec(),
            method: b"none".to_vec(),
            ..Stanza::default()
        };
        let subject = Subject {
            dev: b"--all",
            logical: self.class.as_deref().unwrap_or_default(),
            stanza: &stanza,
        };
        let worked = self.step(&subject, before);
        if !worked {
            let phase: &[u8] = if before { b"pre" } else { b"post" };
            self.say(&[phase, b"-up script failed"]);
        }
        worked
    }
    fn hooks(&self, s: &Subject, before: bool) -> bool {
        let (names, phase): ([&[u8]; 2], _) = match (self.up, before) {
            (true, true) => ([b"pre-up"; 2], "pre-up"),
            (true, false) => ([b"up", b"post-up"], "post-up"),
            (false, true) => ([b"down", b"pre-down"], "pre-down"),
            (false, false) => ([b"post-down"; 2], "post-down"),
        };
        for (name, text) in s.stanza.hooks() {
            if !names.contains(&&name[..]) {
                continue;
            }
            if self.stopped() {
                return false;
            }
            self.trace(text);
            if !self.dry && !self.net.fixture() {
                let worked = self.shell(text, s, phase);
                if !self.on(worked) {
                    return false;
                }
            }
        }
        true
    }

    fn native(&mut self, dev: &[u8], request: Native) -> Result<()> {
        match request {
            Native::Mtu(size) => self.net.mtu(dev, size),
            Native::Up(on) => self.net.up(dev, on),
            Native::Address(ip, mask) => self.net.set_address(dev, ip, Some(mask)),
            Native::Flush => self.net.set_address(dev, Ip::UNSPECIFIED, None),
            Native::Route(add, gateway, metric) => {
                let every = prefix(b"default")?;
                self.net.route(add, every, Some(gateway), Some(dev), metric)
            }
            Native::Dhcp(renew) => self.net.dhcp(dev, renew),
        }
    }
    /// Look at the IPv6 addresses of an interface until one is ready.
    fn wait(&self, s: &Subject, names: [&str; 2], ready: impl Fn(&[Address]) -> bool) -> bool {
        let option = |name: &str| std::str::from_utf8(s.stanza.option(name)?).ok();
        let times = option(names[0]).and_then(|n| n.parse::<u32>().ok());
        let pause = option(names[1]).and_then(|n| n.parse::<f64>().ok());
        let pause = pause.and_then(|n| Duration::try_from_secs_f64(n).ok());
        let pause = pause.unwrap_or(Duration::from_millis(100));
        // The addresses of eth0:1 are among those of eth0.
        let dev = s.dev.split(|b| *b == b':').next().unwrap_or(s.dev);
        let ready = || ready(&self.net.v6(dev).unwrap_or_default());
        for _ in 0..times.unwrap_or(60) {
            if ready() {
                return true;
            }
            let mut left = pause;
            while !left.is_zero() {
                if self.stopped() {
                    return false;
                }
                let part = left.min(Duration::from_millis(100));
                thread::sleep(part);
                left -= part;
            }
        }
        ready()
    }
    fn act(&mut self, action: Action, s: &Subject, phase: &str) -> bool {
        match action {
            Action::Nothing => {
                self.trace(b"");
                true
            }
            _ if self.stopped() => false,
            Action::Missing(name) => {
                self.say(&[b"missing required variable: ", name.as_bytes()]);
                false
            }
            Action::Settle => {
                if self.dry || self.net.fixture() {
                    return true;
                }
                self.trace(b"settle-dad.sh");
                bu_sys::print!("Waiting for DAD... ");
                let _ = io::stdout().flush();
                let address = s.stanza.option("address").and_then(bu_inet::parse_ip);
                let ready = |list: &[Address]| usable(list, |ip| Some(ip.into()) == address);
                let done = self.wait(s, ["dad-attempts", "dad-interval"], ready);
                let text: &[u8] = match done {
                    true => b"Done\n",
                    false if self.stopped() => b"Stopped\n",
                    false => b"Timed out\n",
                };
                let _ = io::stdout().write_all(text);
                done
            }
            Action::LinkLocal => {
                self.trace(b"wait-for-ll6.sh");
                if self.dry || self.net.fixture() {
                    return true;
                }
                if s.stanza.option("ll-attempts") == Some(b"0") {
                    return true;
                }
                let ready = |list: &[Address]| usable(list, |ip| ip.is_unicast_link_local());
                let done = self.wait(s, ["ll-attempts", "ll-interval"], ready);
                if !done {
                    let _ = io::stdout().write_all(b"Could not get a link-local address\n");
                }
                done
            }
            Action::Shell(text, native) => {
                self.trace(&text);
                if self.dry {
                    return true;
                }
                // A command without messages may fail: ::1 can be there.
                let end = text.trim_ascii_end();
                // One that sysctl refuses leaves the kernel's setting. So does
                // an MTU for IPv6 over the device's, which ip refuses, as in the
                // original.
                let sysctl = text.windows(7).any(|w| w == b"sysctl ");
                let quiet = sysctl || end.ends_with(b"|| true") || end.ends_with(b"2>/dev/null");
                if !self.net.fixture() && (cfg!(target_os = "linux") || native.is_empty()) {
                    return self.shell(&text, s, phase) || quiet;
                }
                for request in native {
                    match self.native(s.dev, request) {
                        Err(e) if !quiet => {
                            self.say(&[s.dev, b": ", reason(&e).as_bytes()]);
                            return false;
                        }
                        _ => {}
                    }
                }
                true
            }
        }
    }
    fn actions(&mut self, list: Vec<Action>, s: &Subject, phase: &str) -> bool {
        for action in list {
            let worked = self.act(action, s, phase);
            if !self.on(worked) {
                return false;
            }
        }
        true
    }

    fn client(&self) -> Client {
        if cfg!(target_os = "breenix") && (!self.net.fixture() || !self.net.netlink()) {
            return Client::Kernel;
        }
        for (path, client) in [
            ("sbin/dhclient", Client::Dhclient),
            ("sbin/udhcpc", Client::Udhcpc),
            ("sbin/dhcpcd", Client::Dhcpcd),
        ] {
            if self.net.root.join(path).exists() {
                return client;
            }
        }
        Client::None
    }

    /// Name the options that the commands of a stanza use and that it has more
    /// than once. The original puts all values in the command, which then ends
    /// in the middle: it fails, and so does the interface. Here nothing of such
    /// a stanza is done. Where the original's interface works all the same, or
    /// it goes down, the first value counts.
    fn sound(&self, job: &Job) -> bool {
        let _ = job.commands(self.up);
        let place = [job.dev, b"/", &job.stanza.family].concat();
        let needed = job.repeated.needed.take();
        let wrong = job.wrong().filter(|_| self.up);
        let refused = self.up && !needed.is_empty() || wrong.is_some();
        if let Some(text) = wrong {
            self.say(&[&place, b": ", text.as_bytes()]);
        }
        for name in &needed {
            let end: &[u8] = match refused && !self.ignore {
                true => b" is given more than once",
                false => b" is given more than once, and only the first one counts",
            };
            self.say(&[&place, b": ", name.as_bytes(), end]);
        }
        let mut other = job.repeated.other.take();
        if job.stanza.hidden && !needed.contains(&"address") {
            other.push("address");
        }
        for name in other.iter().filter(|name| !needed.contains(name)) {
            let end = b" is given more than once, and only the first one counts";
            self.say(&[&place, b": ", name.as_bytes(), end]);
        }
        !refused || self.ignore
    }
    fn hold(&mut self, dev: &[u8], phase: &'static str) {
        self.held.retain(|h| h.0 != dev);
        self.held.push((dev.to_vec(), phase));
    }
    fn stanzas(&mut self, dev: &[u8], logical: &[u8], stanzas: &[Stanza]) -> bool {
        let client = self.client();
        let jobs: Vec<_> = stanzas
            .iter()
            .map(|stanza| Job {
                dev,
                stanza,
                client,
                all: self.all,
                vlan: vlan(dev, &self.net.root),
                repeated: Default::default(),
            })
            .collect();
        for job in &jobs {
            if job.commands(self.up).is_none() {
                let (family, method) = (&job.stanza.family[..], &job.stanza.method[..]);
                self.say(&[
                    b"the ",
                    method,
                    b" method of ",
                    family,
                    b" is not supported",
                ]);
                return false;
            }
        }
        let subject = |stanza| Subject {
            dev,
            logical,
            stanza,
        };
        let (before, after) = match self.up {
            true => ("pre-up", "post-up"),
            false => ("pre-down", "post-down"),
        };
        self.hold(dev, before);
        // The device is not made for a stanza that cannot work.
        if self.up && !self.sound(&jobs[0]) {
            return false;
        }
        if self.up && !self.actions(jobs[0].first(), &subject(jobs[0].stanza), before) {
            return false;
        }
        // On the way down, only a signal leaves something out.
        let mut done = true;
        for (index, job) in jobs.iter().enumerate() {
            let s = &subject(job.stanza);
            self.hold(dev, before);
            if self.verbose {
                let family = &job.stanza.family[..];
                let text = [
                    b"configuring interface ",
                    dev,
                    b"=",
                    logical,
                    b" (",
                    family,
                    b")",
                ];
                self.say(&text);
            }
            // The first one's check came before all else.
            if (index > 0 || !self.up) && !self.sound(job) {
                return false;
            }
            let missing = job.missing(self.up);
            for name in &missing {
                self.say(&[b"missing required variable: ", name.as_bytes()]);
            }
            if self.up && !self.ignore && !missing.is_empty() {
                let family = &job.stanza.family[..];
                let text = b"missing required configuration variables for interface ";
                self.say(&[text, dev, b"/", family]);
                return false;
            }
            let commands = job.commands(self.up).unwrap_or_default();
            if self.up {
                if !(self.hooks(s, true) && self.step(s, true)) {
                    return false;
                }
                self.hold(dev, after);
                let worked = self.actions(commands, s, after);
                if !(worked && self.hooks(s, false) && self.step(s, false)) {
                    return false;
                }
            } else {
                done &= self.step(s, true) && self.hooks(s, true);
                done &= self.actions(commands, s, before);
                self.hold(dev, after);
                done &= self.step(s, false) && self.hooks(s, false);
            }
        }
        if !self.up {
            done &= self.actions(jobs[0].last(), &subject(jobs[0].stanza), after);
        }
        done
    }
    fn step(&self, s: &Subject, before: bool) -> bool {
        let worked = self.programs(s, before);
        self.on(worked)
    }

    /// Ask a script for the logical name of an interface.
    fn map(&self, mapping: &Mapping, dev: &[u8]) -> Option<Vec<u8>> {
        let Some(script) = mapping.script.as_deref() else {
            self.say(&[b"the mapping for ", dev, b" has no script"]);
            return None;
        };
        if self.verbose {
            self.say(&[b"running mapping script ", script, b" on ", dev]);
        }
        let held: Vec<_> = self.held.iter().map(|h| (held(&h.0), h.1)).collect();
        let run = || -> Result<Option<Vec<u8>>> {
            let mut child = Command::new(OsStr::from_bytes(script))
                .envs(held.iter().map(|h| (OsStr::from_bytes(&h.0), h.1)))
                .arg(OsStr::from_bytes(dev))
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let (input, output) = (child.stdin.take(), child.stdout.take());
            let mut text = Vec::new();
            // A script does not have to read its input, and then the rest of
            // it must not end this program. The script has started with the
            // usual action already.
            let read = bu_sys::unbroken(|| {
                thread::scope(|scope| {
                    scope.spawn(|| input.map(|mut pipe| pipe.write_all(&mapping.input)));
                    output.map(|mut pipe| pipe.read_to_end(&mut text))
                })
            })?;
            read.transpose()?;
            Ok(child.wait()?.success().then_some(text))
        };
        let failed = match run() {
            Ok(Some(text)) => {
                let line = text.split(|b| *b == b'\n').next().unwrap_or_default();
                return Some(line.trim_ascii().to_vec());
            }
            Ok(None) => None,
            Err(e) => Some(reason(&e)),
        };
        if let Some(why) = failed {
            self.say(&[b"executing \"", script, b"\" failed: ", why.as_bytes()]);
        }
        let text = b"error trying to executing mapping script ";
        self.say(&[text, script, b" on ", dev]);
        None
    }

    fn marker(&self, dev: &[u8]) -> PathBuf {
        let name = [b"ifstate.", dev].concat();
        self.dir.join(OsStr::from_bytes(&name))
    }
    /// The logical name under which an interface is configured.
    fn state(&self, dev: &[u8]) -> Option<Vec<u8>> {
        first(&optional(self.marker(dev)).ok()?)
    }
    /// Read a file of the state directory, or say why that failed.
    fn recorded(&self, path: PathBuf) -> Option<Vec<u8>> {
        optional(&path)
            .map_err(|e| {
                let name = path.as_os_str().as_bytes();
                let why = reason(&e);
                self.say(&[b"failed to open statefile ", name, b": ", why.as_bytes()]);
            })
            .ok()
    }
    /// Wait for the other programs that work on this interface.
    fn lock(&self, dev: &[u8]) -> Option<File> {
        let path = self.marker(dev);
        let name = path.as_os_str().as_bytes();
        let open = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path);
        let file = open
            .map_err(|e| {
                self.say(&[
                    b"failed to open lockfile ",
                    name,
                    b": ",
                    reason(&e).as_bytes(),
                ])
            })
            .ok()?;
        if flock(file.as_fd(), EXCLUSIVE | AT_ONCE).is_ok() {
            return Some(file);
        }
        self.say(&[b"waiting for lock on ", name]);
        loop {
            match flock(file.as_fd(), EXCLUSIVE) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.say(&[b"failed to lock ", name, b": ", reason(&e).as_bytes()]);
                    return None;
                }
                Ok(()) => return Some(file),
            }
        }
    }
    /// Write or remove an interface's line in the list of all interfaces. The
    /// file of its own decides.
    fn list(&self, dev: &[u8], logical: Option<&[u8]>) -> Result<()> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(".ifstate.lock"))?;
        // Others hold this one for a moment only, and a signal must not keep
        // the record from being right.
        while let Err(e) = flock(lock.as_fd(), EXCLUSIVE) {
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        let path = self.dir.join("ifstate");
        let old = optional(&path)?;
        let mut new = Vec::new();
        let mut entry = logical.map(|logical| [dev, b"=", logical, b"\n"].concat());
        for line in old.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            if line.split(|b| *b == b'=').next() != Some(dev) {
                new.extend(line);
                new.push(b'\n');
            } else if let Some(entry) = entry.take() {
                new.extend(entry);
            }
        }
        new.extend(entry.unwrap_or_default());
        let temporary = self.dir.join(".ifstate.tmp");
        fs::write(&temporary, new)?;
        fs::rename(temporary, path)
    }
    /// The interfaces in the list, the latest first. The file of its own says of
    /// each whether it is configured. None after a message when the list cannot
    /// be read.
    pub fn listed(&self) -> Option<Vec<Vec<u8>>> {
        let data = self.recorded(self.dir.join("ifstate"))?;
        let lines = data.split(|b| *b == b'\n').rev();
        let pairs = lines.filter_map(|l| l.iter().position(|b| *b == b'=').map(|at| &l[..at]));
        let plain = pairs.filter(|dev| plain(dev));
        Some(plain.map(<[u8]>::to_vec).collect())
    }
    /// Those that are configured. None after a message when that is not known.
    pub fn configured(&self) -> Option<Vec<Vec<u8>>> {
        let mut found = self.listed()?;
        let mut known = true;
        found.retain(|dev| {
            let state = self.recorded(self.marker(dev));
            known &= state.is_some();
            state.is_some_and(|data| first(&data).is_some())
        });
        known.then_some(found)
    }

    fn defined(&self, logical: &[u8]) -> bool {
        self.config.named(logical).next().is_some()
    }
    /// Whether an interface or a mapping of the file has this name.
    fn known(&self, name: &[u8]) -> bool {
        let mut patterns = self.config.mappings.iter().flat_map(|m| &m.patterns);
        self.defined(name) || patterns.any(|p| glob(p, name))
    }
    /// The logical name that the mappings give an interface.
    fn logical(&self, dev: &[u8], given: Option<&[u8]>) -> Option<Vec<u8>> {
        let mut logical = given.unwrap_or(dev).to_vec();
        for mapping in &self.config.mappings {
            if self.mappings && mapping.patterns.iter().any(|p| glob(p, &logical)) {
                logical = self.map(mapping, dev)?;
            }
        }
        Some(logical)
    }
    /// The stanzas of an interface, with the options of the command line and
    /// the values that the file leaves out.
    fn whole(&self, dev: &[u8], logical: &[u8]) -> Vec<Stanza> {
        let stanzas = self.config.named(logical);
        stanzas.map(|s| complete(s, dev, &self.options)).collect()
    }
    /// Write the options of an interface as the file and the defaults give them.
    pub fn show(&self, dev: &[u8], given: Option<&[u8]>, out: &mut dyn Write) -> Result<bool> {
        let own = given.unwrap_or(dev);
        if !self.known(own) {
            self.say(&[b"unknown interface ", own]);
            return Ok(false);
        }
        let Some(logical) = self.logical(dev, given) else {
            return Ok(false);
        };
        let stanzas = self.whole(dev, &logical);
        if self.mappings && stanzas.is_empty() {
            self.say(&[b"unknown interface ", dev]);
            return Ok(false);
        }
        for s in stanzas.iter().filter(|_| self.verbose) {
            let text = b"querying interface ";
            self.say(&[text, dev, b"=", &logical, b" (", &s.family, b")"]);
        }
        for (name, value) in stanzas.iter().flat_map(|s| &s.lines) {
            out.write_all(&[&name[..], b": ", value, b"\n"].concat())?;
        }
        Ok(true)
    }
    /// Write the names that the file knows.
    pub fn show_name(&self, dev: &[u8], given: Option<&[u8]>, out: &mut dyn Write) -> Result<bool> {
        let own = given.unwrap_or(dev);
        if !self.known(own) {
            self.say(&[b"unknown interface ", own]);
            return Ok(false);
        }
        out.write_all(&[dev, b"\n"].concat())?;
        Ok(true)
    }
    /// Write what is recorded for an interface.
    pub fn show_state(&self, dev: &[u8], out: &mut dyn Write) -> Result<bool> {
        let own = Some(dev)
            .filter(|d| plain(d))
            .and_then(|d| self.recorded(self.marker(d)));
        let Some(logical) = own.and_then(|data| first(&data)) else {
            return Ok(false);
        };
        out.write_all(&[dev, b"=", &logical, b"\n"].concat())?;
        Ok(true)
    }
    fn busy(&self, dev: &[u8]) -> Option<String> {
        let own = self.held.iter().find(|h| h.0 == dev);
        let other = || std::env::var_os(OsStr::from_bytes(&held(dev)));
        own.map(|h| h.1.to_owned())
            .or_else(|| Some(other()?.to_string_lossy().into_owned()))
    }

    /// Configure or deconfigure an interface. The answer is whether that
    /// worked; it is also true when there was nothing to do.
    pub fn interface(&mut self, dev: &[u8], given: Option<&[u8]>, named: bool) -> bool {
        if self.stopped() {
            return false;
        }
        let own = given.unwrap_or(dev);
        let marked = !self.up && !dev.is_empty() && self.marker(dev).exists();
        if dev.is_empty() || !(self.known(own) || marked) {
            self.say(&[b"unknown interface ", own]);
            return false;
        }
        if !plain(dev) {
            self.say(&[b"interface name not supported: ", dev]);
            return false;
        }
        if let Some(phase) = self.busy(dev) {
            let phase = phase.as_bytes();
            let text = b"recursion detected for interface ";
            self.say(&[text, dev, b" in ", phase, b" phase"]);
            return false;
        }
        // The parent's lock comes first, as it does when the parent goes down.
        let mut above = None;
        let parent = vlan(dev, &self.net.root)
            .filter(|_| self.up && (self.force || self.state(dev).is_none()));
        if let Some((parent, _)) = parent.filter(|p| self.busy(p.0).is_none()) {
            let allowed = |names: &Vec<Vec<u8>>| names.iter().any(|n| n == parent);
            let wanted = self.defined(parent)
                && !self.excludes(parent)
                && self.state(parent).is_none()
                && self.only.as_ref().is_none_or(allowed);
            if wanted && !self.interface(parent, None, false) {
                self.say(&[b"could not bring up parent interface ", parent]);
                return false;
            }
            if !(self.dry || self.blind) {
                above = self.lock(parent);
                if above.is_none() {
                    return false;
                }
            }
            self.held.push((parent.to_vec(), "parent-lock"));
        }
        let worked = self.locked(dev, given, named);
        drop(above);
        self.held.retain(|h| {
            h.0 != dev && !(h.1 == "parent-lock" && parent.is_some_and(|p| p.0 == h.0))
        });
        worked
    }
    fn locked(&mut self, dev: &[u8], given: Option<&[u8]>, named: bool) -> bool {
        let marker = match self.dry || self.blind {
            true => None,
            false => match self.lock(dev) {
                Some(file) => Some(file),
                None => return false,
            },
        };
        let Some(state) = self.recorded(self.marker(dev)) else {
            return false;
        };
        let state = first(&state);
        if !self.force && state.is_some() == self.up {
            if named {
                let text: &[u8] = match self.up {
                    true => b" already configured",
                    false => b" not configured",
                };
                self.say(&[b"interface ", dev, text]);
            }
            return true;
        }
        // From here on, a command that wants this interface would wait for
        // its lock.
        self.hold(dev, "parent-lock");
        let mut logical = given.unwrap_or(dev).to_vec();
        if !self.up {
            logical = state.clone().unwrap_or(logical);
        } else {
            match self.logical(dev, given) {
                Some(name) => logical = name,
                None => return false,
            }
        }
        let stanzas = self.whole(dev, &logical);
        if stanzas.is_empty() {
            if !self.force {
                self.say(&[b"ignoring unknown interface ", dev, b"=", &logical]);
            }
            return self.save(marker.as_ref(), dev, None);
        }
        if !self.up {
            // The VLANs on a device go down before it. As in the original, --force
            // takes down all that have a stanza, in the order of the file.
            let Some(recorded) = self.listed() else {
                return false;
            };
            let mut others = Vec::new();
            if self.force {
                others.extend(self.config.stanzas.iter().map(|s| s.0.clone()));
            }
            others.extend(recorded);
            let mut seen = std::collections::HashSet::new();
            others.retain(|child| seen.insert(child.clone()));
            for child in others {
                let mut stays = self.config.no_auto_down.iter().filter(|_| self.all);
                // As in the original, --allow holds for these too.
                if self.excludes(&child)
                    || self.only.as_ref().is_some_and(|names| !names.contains(&child))
                    || stays.any(|p| glob(p, &child))
                    || vlan(&child, &self.net.root).is_none_or(|v| v.0 != dev)
                {
                    continue;
                }
                let Some(state) = self.recorded(self.marker(&child)) else {
                    return false;
                };
                let logical = first(&state).or_else(|| self.force.then(|| child.clone()));
                if logical.is_some_and(|logical| self.defined(&logical)) {
                    self.interface(&child, None, false);
                }
            }
        }
        if self.stopped() {
            return false;
        }
        let _guard = (!self.dry).then(Guard::new);
        // The commands find the new state, and what they bring up comes after
        // this interface.
        let name = self.up.then_some(&logical[..]);
        if !self.save(marker.as_ref(), dev, name) {
            return false;
        }
        let worked = self.stanzas(dev, &logical, &stanzas);
        // One that is up already has most of this, and stays as it is.
        if !worked && self.up && state.is_some() {
            return true;
        }
        if !worked && self.up {
            self.say(&[b"failed to bring up ", &logical]);
            self.save(marker.as_ref(), dev, None);
        }
        worked
    }
    fn save(&self, marker: Option<&File>, dev: &[u8], logical: Option<&[u8]>) -> bool {
        let Some(mut marker) = marker else {
            return true;
        };
        let line = [logical.unwrap_or_default(), b"\n"].concat();
        let written = marker
            .rewind()
            .and_then(|()| marker.set_len(0))
            .and_then(|()| marker.write_all(&line));
        match written.and_then(|()| self.list(dev, logical)) {
            Ok(()) => true,
            Err(e) => {
                // This file decides, and nothing is configured yet.
                let _ = marker.set_len(0);
                self.unrecorded(&e)
            }
        }
    }
    fn unrecorded(&self, error: &io::Error) -> bool {
        let dir = self.dir.as_os_str().as_bytes();
        let text = b"failed to record the state in ";
        self.say(&[text, dir, b": ", reason(error).as_bytes()]);
        false
    }

    /// The interfaces of the system, by number.
    fn present(&self) -> Vec<Vec<u8>> {
        let root = self.net.root.join("sys/class/net");
        let mut list = Vec::new();
        for entry in root.read_dir().into_iter().flatten().flatten() {
            let index = optional(entry.path().join("ifindex")).unwrap_or_default();
            if let Ok(index) = bu_netcfg::num::<u32>(index.trim_ascii()) {
                list.push((index, entry.file_name().as_bytes().to_vec()));
            }
        }
        if list.is_empty() {
            let table = self.net.table("dev").unwrap_or_default();
            let rows = bu_netcfg::lines(&table).skip(2);
            let names = rows.filter_map(|r| Some(bu_netcfg::Device::parse(r).ok()?.dev.to_vec()));
            return names.collect();
        }
        list.sort();
        list.into_iter().map(|e| e.1).collect()
    }
    /// The interfaces that a word of the command line or of an auto line
    /// stands for, each with the logical name that the word gives.
    /// "[VAR]/VALUE[/N][=LOGICAL]" is a pattern for the interface's name, its
    /// hardware address, or a value that sysfs(5) has for it.
    pub fn expand(&self, word: &[u8]) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let equals = word.iter().position(|b| *b == b'=');
        let (left, logical) = word.split_at(equals.unwrap_or(word.len()));
        let logical = logical.strip_prefix(b"=").map(<[u8]>::to_vec);
        let Some(slash) = left.iter().position(|b| *b == b'/') else {
            return vec![(left.to_vec(), logical)];
        };
        let (key, mut value) = (&left[..slash], &left[slash + 1..]);
        let mut number = None;
        if let Some(last) = value.iter().rposition(|b| *b == b'/') {
            if let Ok(n) = bu_netcfg::num::<usize>(&value[last + 1..]) {
                number = Some(n);
                value = &value[..last];
            }
        }
        let matches = |dev: &Vec<u8>| {
            let file = match key {
                b"" => return fits(value, dev),
                b"mac" => b"address",
                _ => key,
            };
            let path = self.net.root.join("sys/class/net");
            let path = path
                .join(OsStr::from_bytes(dev))
                .join(OsStr::from_bytes(file));
            optional(path).is_ok_and(|text| !text.is_empty() && fits(value, text.trim_ascii()))
        };
        let found = self.present().into_iter().filter(matches);
        let found = found.map(|dev| (dev, logical.clone()));
        match number {
            Some(0) => Vec::new(),
            Some(n) => found.skip(n - 1).take(1).collect(),
            None => found.collect(),
        }
    }

    /// Give interfaces the names of the rename lines, and return the pairs.
    pub fn rename(&mut self) -> std::result::Result<Pairs, ()> {
        let mut pairs = Vec::new();
        for word in self.config.renames.clone() {
            for (old, new) in self.expand(&word) {
                let Some(new) = new.filter(|new| !new.is_empty()) else {
                    self.say(&[b"missing target name for interface ", &old]);
                    return Err(());
                };
                if self.up {
                    if !self.present().contains(&old) {
                        continue;
                    }
                    if !plain(&old) || !plain(&new) {
                        self.say(&[b"interface name not supported: ", &old, b"=", &new]);
                        return Err(());
                    }
                    let stanza = Stanza::default();
                    let subject = Subject {
                        dev: &old,
                        logical: &new,
                        stanza: &stanza,
                    };
                    let text = [b"ip link set ", &old[..], b" name ", &new].concat();
                    if !self.act(Action::Shell(text, Vec::new()), &subject, "pre-up") {
                        self.say(&[b"unable to rename ", &old, b" to ", &new]);
                        return Err(());
                    }
                }
                pairs.push((old, new));
            }
        }
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn runner(net: &mut Net) -> Runner<'_> {
        Runner {
            net,
            config: Config::default(),
            cmd: "ifup",
            up: true,
            dry: false,
            blind: false,
            verbose: false,
            force: false,
            ignore: false,
            scripts: true,
            mappings: true,
            all: false,
            class: Some(b"auto".to_vec()),
            only: None,
            excluded: Vec::new(),
            options: Vec::new(),
            dir: PathBuf::new(),
            held: vec![(b"d0".to_vec(), "post-up")],
            told: Cell::new(false),
        }
    }

    #[test]
    fn a_command_finds_its_stanza_in_the_environment() {
        let mut net = Net::open().unwrap();
        let mut stanza = Stanza {
            family: b"inet".to_vec(),
            method: b"static".to_vec(),
            ..Stanza::default()
        };
        for (name, value) in [
            ("address", "192.0.2.5/24"),
            ("dns-search", "one two"),
            ("dns-search", "three"),
            (
                "up",
                "test \"$IFACE $LOGICAL $ADDRFAM $METHOD $MODE $PHASE $VERBOSITY $CLASS \
                 $IFUPDOWN_d0 $IF_ADDRESS $IF_NETMASK $IF_DNS_SEARCH\" = \
                 \"d0 office inet static start post-up 0 auto post-up 192.0.2.5 255.255.255.0 \
                 one two\nthree\"",
            ),
            ("post-up", "test -z \"$HOME\""),
        ] {
            stanza.add(name.as_bytes(), value.as_bytes());
        }
        let subject = |stanza| Subject {
            dev: b"d0",
            logical: b"office",
            stanza,
        };
        let runner = runner(&mut net);
        let full = complete(&stanza, b"d0", &[]);
        assert!(runner.hooks(&subject(&full), false));
        stanza.add(b"up", b"false");
        let failing = complete(&stanza, b"d0", &[]);
        assert!(!runner.hooks(&subject(&failing), false));
    }

    #[test]
    fn an_address_counts_when_it_is_no_longer_tentative() {
        let own: Ipv6Addr = "fe80::1".parse().unwrap();
        let other: Ipv6Addr = "fd00::1".parse().unwrap();
        let ready = |list: &[Address]| usable(list, |ip| ip.is_unicast_link_local());
        assert!(!ready(&[]));
        assert!(!ready(&[(own, 64, 0x20, 0xc0), (other, 64, 0, 0x80)]));
        assert!(ready(&[(own, 64, 0x20, 0x80)]));
    }

    #[test]
    fn a_needed_option_has_one_value() {
        let mut net = Net::open().unwrap();
        let mut runner = runner(&mut net);
        for (method, options, up, needed, works) in [
            (
                "static",
                &["mtu 1300", "mtu 1200"][..],
                true,
                &["mtu"][..],
                false,
            ),
            ("static", &["mtu 1300", "mtu 1200"], false, &[], true),
            (
                "static",
                &["gateway 192.0.2.1", "gateway 192.0.2.2"],
                true,
                &[],
                true,
            ),
            ("dhcp", &["metric 1", "metric 2"], true, &[], true),
            ("manual", &["mtu 1300", "mtu 1300"], true, &["mtu"], false),
            (
                "manual",
                &["dns-nameservers 192.0.2.1", "dns-nameservers 192.0.2.2"],
                true,
                &[],
                true,
            ),
        ] {
            let mut stanza = Stanza {
                family: b"inet".to_vec(),
                method: method.into(),
                ..Stanza::default()
            };
            stanza.add(b"address", b"192.0.2.5/24");
            for (name, value) in options.iter().filter_map(|o| o.split_once(' ')) {
                stanza.add(name.as_bytes(), value.as_bytes());
            }
            let job = Job {
                dev: b"d0",
                stanza: &complete(&stanza, b"d0", &[]),
                client: Client::Dhclient,
                all: false,
                vlan: None,
                repeated: Default::default(),
            };
            let _ = job.commands(up);
            assert_eq!(*job.repeated.needed.borrow(), needed, "{options:?}");
            runner.up = up;
            assert_eq!(runner.sound(&job), works, "{options:?}");
        }
    }

    #[test]
    fn a_mapping_reads_its_lines_and_names_the_interface() {
        let path = std::env::temp_dir().join(format!("ifup-map-{}", std::process::id()));
        let text = "#!/bin/sh\nread a b\necho \"$1-$b\"\necho more\n";
        // The script is complete before it has its name, so nothing holds it
        // open for writing when it starts.
        let new = path.with_extension("new");
        fs::write(&new, text).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(&new, &path).unwrap();
        let mapping = Mapping {
            patterns: vec![b"off*".to_vec()],
            script: Some(path.as_os_str().as_bytes().to_vec()),
            input: b"key value\n".to_vec(),
        };
        let mut net = Net::open().unwrap();
        let mut runner = runner(&mut net);
        runner.config.mappings.push(mapping);
        // A name from the command line can be one that a mapping has.
        let name = runner.logical(b"d0", Some(b"office"));
        let own = runner.logical(b"d0", None);
        fs::remove_file(&path).unwrap();
        assert_eq!(name.as_deref(), Some(&b"d0-value"[..]));
        assert_eq!(own.as_deref(), Some(&b"d0"[..]));
    }
}
