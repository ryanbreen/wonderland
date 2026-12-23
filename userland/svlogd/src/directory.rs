//! One log directory: current, the old files, and the processor.
use crate::{config::Config, later, say, Settings};
use bu_service::{complain, tai::Time};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::{Ipv4Addr, UdpSocket},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};

/// Gives the processor its state files on descriptors 4 and 5. The directory
/// is the working directory, so no name in the script comes from outside.
const WRAPPER: &str = "exec 4<state 5>newstate && exec sh -c \"$1\"";

/// A finished file on its way through the processor.
struct Job {
    /// The name without its suffix.
    base: String,
    child: Option<Child>,
    /// When to start, after a failure.
    at: Instant,
}

pub struct Directory {
    pub path: PathBuf,
    /// Held until the directory closes.
    _lock: File,
    config: Config,
    current: Option<File>,
    size: u64,
    /// When current was started.
    born: Instant,
    force: bool,
    /// Selected bytes that aren't in current yet.
    pending: Vec<u8>,
    /// Where the line that is being read goes.
    selected: bool,
    to_error: bool,
    job: Option<Job>,
    retry: Option<Instant>,
    udp: Option<UdpSocket>,
}

fn warn(what: &str, on: &Path, error: &io::Error) {
    say("warning", what, on.as_os_str(), Some(error));
}

impl Directory {
    pub fn open(path: &Path, settings: &Settings) -> io::Result<Self> {
        let opened = || {
            let found = fs::metadata(path)?;
            if !found.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(path.join("lock"))
        };
        let lock = opened().inspect_err(|e| warn("unable to open log directory", path, e))?;
        bu_sys::lock_exclusive(lock.as_fd())
            .inspect_err(|e| warn("unable to lock directory", path, e))?;
        let mut dir = Self {
            path: path.into(),
            _lock: lock,
            config: Config::default(),
            current: None,
            size: 0,
            born: Instant::now(),
            force: false,
            pending: Vec::new(),
            selected: false,
            to_error: false,
            job: None,
            retry: None,
            udp: None,
        };
        dir.load(settings)?;
        Ok(dir)
    }

    fn info(&self, settings: &Settings, what: &str, file: &str) {
        if settings.verbose {
            let path = self.path.join(file);
            say("info", what, path.as_os_str(), None);
        }
    }

    /// Read the configuration and open current.
    fn load(&mut self, settings: &Settings) -> io::Result<()> {
        let path = self.path.join("config");
        let text = match fs::read(&path) {
            Ok(text) => {
                self.info(settings, "read", "config");
                text
            }
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    warn("unable to read", &path, &e);
                }
                Vec::new()
            }
        };
        self.config = Config::parse(&text, |line| {
            if settings.verbose {
                say(
                    "warning",
                    "ignored line in config",
                    OsStr::from_bytes(line),
                    None,
                );
            }
        });
        self.udp = match self.config.udp {
            Some(_) => UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
                .inspect_err(|e| warn("unable to create udp socket", &self.path, e))
                .ok(),
            None => None,
        };
        // A processor that didn't get to end left its input behind.
        if self.job.is_none() && self.config.processor.is_some() {
            let left = self
                .old_files()
                .into_iter()
                .find(|name| name.ends_with(".u"));
            self.job = left.map(|name| Job {
                base: name[..name.len() - 2].into(),
                child: None,
                at: Instant::now(),
            });
        }
        self.open_current(settings)
            .inspect_err(|e| warn("unable to open current", &self.path, e))
    }

    fn open_current(&mut self, settings: &Settings) -> io::Result<()> {
        let path = self.path.join("current");
        let is_new = !path.exists();
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o644)
            .open(&path)?;
        // The execute bit marks a file that was closed in good order.
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        self.size = file.metadata()?.len();
        self.info(settings, if is_new { "new" } else { "append" }, "current");
        self.current = Some(file);
        self.born = Instant::now();
        Ok(())
    }

    /// Put current on the disk, and mark it complete.
    fn seal(&mut self) -> io::Result<()> {
        if let Some(file) = &self.current {
            file.sync_all()?;
            file.set_permissions(fs::Permissions::from_mode(0o744))?;
        }
        self.current = None;
        Ok(())
    }

    pub fn close(&mut self, settings: &Settings) {
        if settings.verbose {
            say("info", "close", self.path.as_os_str(), None);
        }
        if let Err(e) = self.seal() {
            warn("unable to close current", &self.path, &e);
        }
    }

    pub fn reload(&mut self, settings: &Settings) -> io::Result<()> {
        self.close(settings);
        self.load(settings)
    }

    /// Take the start of a line, and choose where it goes.
    pub fn begin(&mut self, stamp: &[u8], head: &[u8]) {
        (self.selected, self.to_error) = self.config.select(head);
        if self.selected {
            if let (Some(socket), Some(to)) = (&self.udp, self.config.udp) {
                if let Err(e) = socket.send_to(&[&self.config.prefix, head].concat(), to) {
                    let why = bu_service::reason(&e);
                    let line = format!("svlogd: warning: unable to send through udp: {why}\n");
                    self.pending.extend(line.into_bytes());
                }
            }
        }
        // With U, the messages only go out as datagrams.
        self.selected &= self.config.file;
        let start = [stamp, &self.config.prefix, head].concat();
        self.more(&start);
    }

    pub fn more(&mut self, bytes: &[u8]) {
        if self.selected {
            self.pending.extend_from_slice(bytes);
        }
        if self.to_error {
            let _ = io::stderr().write_all(bytes);
        }
    }

    /// Rotate when there is anything to rotate.
    pub fn force(&mut self) {
        self.force = true;
    }

    pub fn processing(&self) -> bool {
        self.job.is_some()
    }

    /// When to look at this directory again without other cause.
    pub fn due(&self) -> Option<Instant> {
        let job = self.job.as_ref().filter(|job| job.child.is_none());
        let old = match self.config.age {
            0 => None,
            // An empty file has no age to act on.
            _ if self.size == 0 => None,
            age => self.born.checked_add(Duration::from_secs(age)),
        };
        // While a processor holds rotation up, its end is what to wait for.
        let old = old.filter(|_| self.job.is_none());
        [job.map(|job| job.at), old, self.retry]
            .into_iter()
            .flatten()
            .min()
    }

    /// Do what can be done now. False means that bytes still wait, for a disk
    /// with room or for a processor to end.
    pub fn advance(&mut self, settings: &Settings) -> bool {
        self.advance_job(settings);
        if self.retry.is_some_and(|at| at > Instant::now()) {
            return self.pending.is_empty();
        }
        self.retry = None;
        let old = self.config.age != 0 && self.born.elapsed().as_secs() >= self.config.age;
        if (self.force || old) && self.size != 0 && !self.rotate(settings) {
            return self.pending.is_empty();
        }
        self.force = false;
        while !self.pending.is_empty() {
            let (count, full) = self.cut(settings.length as u64);
            // A file that was already too long is rotated first.
            if count != 0 {
                let written = match &mut self.current {
                    Some(file) => file.write(&self.pending[..count]),
                    None => Err(io::ErrorKind::NotFound.into()),
                };
                match written {
                    Ok(n) => {
                        if self.size == 0 {
                            self.born = Instant::now();
                        }
                        self.pending.drain(..n);
                        self.size += n as u64;
                        if n < count {
                            continue;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        if !self.make_room(&e, settings) {
                            warn("unable to write to current", &self.path, &e);
                            self.retry = Some(later());
                            return false;
                        }
                        continue;
                    }
                }
            }
            if full && !self.rotate(settings) {
                return self.pending.is_empty();
            }
        }
        true
    }

    /// How many of the pending bytes belong in current, and whether they fill
    /// it. It ends with the first line that reaches the last `length` bytes
    /// of the size, or, without one, at the size exactly.
    fn cut(&self, length: u64) -> (usize, bool) {
        let size = self.config.size;
        if size == 0 {
            return (self.pending.len(), false);
        }
        let room = size.saturating_sub(self.size);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        if size > length {
            let from = (size - length).saturating_sub(self.size + 1);
            let from = usize::try_from(from).unwrap_or(usize::MAX);
            let line = self.pending.iter().skip(from).position(|&b| b == b'\n');
            if let Some(end) = line.map(|at| from + at + 1).filter(|&end| end <= room) {
                return (end, true);
            }
        }
        match self.pending.len() >= room {
            true => (room, true),
            false => (self.pending.len(), false),
        }
    }

    /// The old files, oldest first.
    fn old_files(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&self.path)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| {
                let name = name.as_bytes();
                name.len() == 27
                    && name[0] == b'@'
                    && name[1..25].iter().all(u8::is_ascii_hexdigit)
                    && matches!(&name[25..], b".s" | b".u")
            })
            .collect();
        names.sort_unstable();
        names
    }

    fn delete_oldest(&self, least: usize, settings: &Settings) -> bool {
        let names = self.old_files();
        // What the processor reads isn't an old file yet.
        let Some(oldest) = names.iter().find(|name| name.ends_with(".s")) else {
            return false;
        };
        if names.len() <= least {
            return false;
        }
        self.info(settings, "delete", oldest);
        let path = self.path.join(oldest);
        fs::remove_file(&path)
            .inspect_err(|e| warn("unable to delete", &path, e))
            .is_ok()
    }

    fn make_room(&self, error: &io::Error, settings: &Settings) -> bool {
        match self.config.least {
            Some(least) if error.kind() == io::ErrorKind::StorageFull => {
                self.delete_oldest(least, settings)
            }
            _ => false,
        }
    }

    /// Rename current and start a new one. False means later.
    fn rotate(&mut self, settings: &Settings) -> bool {
        if self.job.is_some() {
            // Rotate as soon as the processor ends, before anything is added.
            self.force = true;
            return false;
        }
        let suffix = match self.config.processor {
            Some(_) => "u",
            None => "s",
        };
        let mut stamp = Time::now();
        let mut base = stamp.label();
        // Never write over an old file, even if the clock stands still.
        while ["s", "u"]
            .iter()
            .any(|end| self.path.join(format!("{base}.{end}")).exists())
        {
            stamp.nanos += 1;
            base = stamp.label();
        }
        let name = format!("{base}.{suffix}");
        if settings.verbose {
            let current = self.path.join("current");
            complain(&[
                b"svlogd: info: rename: ",
                current.as_os_str().as_bytes(),
                format!(" {name} {}", self.size).as_bytes(),
            ]);
        }
        let done = self
            .seal()
            .and_then(|()| fs::rename(self.path.join("current"), self.path.join(&name)))
            .and_then(|()| {
                self.force = false;
                self.open_quietly()
            });
        if let Err(e) = done {
            warn("unable to rotate", &self.path, &e);
            // Go on with whichever file current is now.
            let _ = self.open_quietly();
            self.retry = Some(later());
            return false;
        }
        if self.config.processor.is_some() {
            self.job = Some(Job {
                base,
                child: None,
                at: Instant::now(),
            });
            self.advance_job(settings);
        }
        if self.config.keep != 0 {
            self.delete_oldest(self.config.keep, settings);
        }
        true
    }

    fn open_quietly(&mut self) -> io::Result<()> {
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o644)
            .open(self.path.join("current"))?;
        self.size = file.metadata()?.len();
        self.current = Some(file);
        self.born = Instant::now();
        Ok(())
    }

    /// Start the processor, or take its result.
    fn advance_job(&mut self, settings: &Settings) {
        let Some(mut job) = self.job.take() else {
            return;
        };
        if let Some(child) = &mut job.child {
            let done = match child.try_wait() {
                Ok(None) => {
                    self.job = Some(job);
                    return;
                }
                Ok(Some(status)) if status.success() => self.keep_result(&job.base),
                Ok(Some(_)) => Err(io::ErrorKind::Other.into()),
                Err(e) => Err(e),
            };
            if done.is_ok() {
                self.info(settings, "processed", &format!("{}.s", job.base));
                return;
            }
            say(
                "warning",
                "processor failed, restart",
                self.path.as_os_str(),
                None,
            );
            let _ = fs::remove_file(self.path.join(format!("{}.t", job.base)));
            job.child = None;
            job.at = later();
        } else if job.at <= Instant::now() {
            // A configuration without a processor keeps the file as it is.
            let Some(command) = self.config.processor.clone() else {
                let from = self.path.join(format!("{}.u", job.base));
                let _ = fs::rename(from, self.path.join(format!("{}.s", job.base)));
                return;
            };
            self.info(settings, "processing", &format!("{}.u", job.base));
            match self.start(&job.base, &command) {
                Ok(child) => job.child = Some(child),
                Err(e) => {
                    warn("unable to start processor", &self.path, &e);
                    job.at = later();
                }
            }
        }
        self.job = Some(job);
    }

    fn start(&self, base: &str, command: &[u8]) -> io::Result<Child> {
        let file = |name: &str| self.path.join(name);
        let input = File::open(file(&format!("{base}.u")))?;
        let output = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o644)
            .open(file(&format!("{base}.t")))?;
        // The first run has no state yet.
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o644)
            .open(file("state"))?;
        Command::new("sh")
            .args(["-c", WRAPPER, "svlogd"])
            .arg(OsString::from(OsStr::from_bytes(command)))
            .current_dir(&self.path)
            .stdin(input)
            .stdout(output)
            .spawn()
    }

    fn keep_result(&self, base: &str) -> io::Result<()> {
        let file = |end: &str| self.path.join(format!("{base}.{end}"));
        let output = File::open(file("t"))?;
        output.sync_all()?;
        output.set_permissions(fs::Permissions::from_mode(0o744))?;
        fs::rename(self.path.join("newstate"), self.path.join("state"))?;
        fs::rename(file("t"), file("s"))?;
        fs::remove_file(file("u"))
    }
}
