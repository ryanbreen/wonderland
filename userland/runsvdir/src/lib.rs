//! runsvdir: run one runsv for each service directory. Written from
//! runsvdir(8) and the capture image's runit, run as a black box.
#![forbid(unsafe_code)]
mod title;

use bu_service::{complain, event::Signals, reason, Stop, TROUBLE};
use bu_sys::signal::{SIGCHLD, SIGHUP, SIGTERM};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    process::{Child, Command, ExitCode},
    time::{Duration, Instant, SystemTime},
};

const USAGE: &str = "runsvdir [-P] dir [log]";
const HELP: &str = "Run runsv for each subdirectory of dir, and look for new and removed ones.\n\
    \x20 -P   run each runsv in a new session and process group\n\
    \x20 log  show standard error in place of these characters, as ps lists them";
/// How often to look at the services directory.
const LOOK: Duration = Duration::from_secs(5);
/// How often one runsv may start.
const PAUSE: Duration = Duration::from_secs(1);
const MOST: usize = 1000;

struct Service {
    name: OsString,
    device: u64,
    inode: u64,
    child: Option<Child>,
    started: Option<Instant>,
}

impl Service {
    fn due(&self) -> Option<Instant> {
        match self.child {
            Some(_) => None,
            None => Some(self.started.map_or_else(Instant::now, |at| at + PAUSE)),
        }
    }
}

struct Directory<'a> {
    path: &'a OsStr,
    session: bool,
    services: Vec<Service>,
    /// Told to end because their directories are gone.
    leaving: Vec<Child>,
    /// The device, inode, and change time at the last look.
    seen: Option<[i64; 4]>,
}

impl Directory<'_> {
    fn say(&self, level: &str, what: &str, on: &OsStr, error: &io::Error) {
        complain(&[
            b"runsvdir ",
            self.path.as_bytes(),
            format!(": {level}: {what} ").as_bytes(),
            on.as_bytes(),
            b": ",
            reason(error).as_bytes(),
        ]);
    }

    /// Start a runsv for each new directory, and end those of removed ones.
    fn look(&mut self) {
        let found = match fs::metadata(self.path) {
            Ok(found) => found,
            Err(e) => return self.say("warning", "unable to stat", self.path, &e),
        };
        let stamp = [
            found.dev() as i64,
            found.ino() as i64,
            found.mtime(),
            found.mtime_nsec(),
        ];
        if self.seen == Some(stamp) {
            return;
        }
        if !found.is_dir() {
            let e = io::ErrorKind::NotADirectory.into();
            return self.say("warning", "unable to change directory to", self.path, &e);
        }
        let entries = match fs::read_dir(self.path).and_then(Iterator::collect::<Result<Vec<_>, _>>)
        {
            Ok(entries) => entries,
            Err(e) => return self.say("warning", "unable to open directory", self.path, &e),
        };
        // A change in the same tick of a coarse clock would leave the time as
        // it is, so look again until the last change is a second old.
        let age = found
            .modified()
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok());
        self.seen = age.is_some_and(|age| age > PAUSE).then_some(stamp);
        let mut present = Vec::new();
        for entry in entries {
            let name = entry.file_name();
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            // This follows a link, and skips one that leads nowhere.
            let Ok(target) = fs::metadata(entry.path()) else {
                continue;
            };
            if target.is_dir() {
                present.push((name, target.dev(), target.ino()));
            }
        }
        let (kept, gone) = std::mem::take(&mut self.services)
            .into_iter()
            .partition(|s| {
                present
                    .iter()
                    .any(|p| (&p.0, p.1, p.2) == (&s.name, s.device, s.inode))
            });
        self.services = kept;
        for child in gone.into_iter().filter_map(|s: Service| s.child) {
            let _ = bu_sys::process::kill(child.id() as i32, SIGTERM);
            self.leaving.push(child);
        }
        for (name, device, inode) in present {
            if self.services.iter().any(|s| s.name == name) {
                continue;
            }
            if self.services.len() == MOST {
                complain(&[
                    b"runsvdir ",
                    self.path.as_bytes(),
                    b": warning: unable to start runsv ",
                    name.as_bytes(),
                    b": too many services",
                ]);
                continue;
            }
            self.services.push(Service {
                name,
                device,
                inode,
                child: None,
                started: None,
            });
        }
    }

    fn reap(&mut self) {
        self.leaving
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        for service in &mut self.services {
            if let Some(child) = &mut service.child {
                if !matches!(child.try_wait(), Ok(None)) {
                    service.child = None;
                }
            }
        }
    }

    fn start(&mut self) {
        let now = Instant::now();
        for at in 0..self.services.len() {
            if self.services[at].due().is_none_or(|due| due > now) {
                continue;
            }
            let service = &mut self.services[at];
            service.started = Some(now);
            let mut cmd = Command::new("runsv");
            cmd.arg(&service.name).current_dir(self.path);
            if self.session {
                bu_sys::launch::new_session(&mut cmd, false);
            }
            match cmd.spawn() {
                Ok(child) => service.child = Some(child),
                Err(e) => {
                    let name = service.name.clone();
                    self.say("fatal", "unable to start runsv", &name, &e);
                }
            }
        }
    }
}

fn serve(path: &OsStr, session: bool) -> io::Result<ExitCode> {
    let mut signals = Signals::catch(&[SIGCHLD, SIGHUP, SIGTERM])?;
    let mut dir = Directory {
        path,
        session,
        services: Vec::new(),
        leaving: Vec::new(),
        seen: None,
    };
    let mut next_look = Instant::now();
    loop {
        for signal in signals.take() {
            match signal {
                SIGTERM => return Ok(ExitCode::SUCCESS),
                SIGHUP => {
                    for child in dir.services.iter().filter_map(|s| s.child.as_ref()) {
                        let _ = bu_sys::process::kill(child.id() as i32, SIGTERM);
                    }
                    return Ok(TROUBLE.into());
                }
                _ => (),
            }
        }
        dir.reap();
        if next_look <= Instant::now() {
            dir.look();
            next_look = Instant::now() + LOOK;
        }
        dir.start();
        let due = dir.services.iter().filter_map(Service::due).min();
        let until = due.map_or(next_look, |due| due.min(next_look));
        signals.wait(&[], Some(until))?;
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<_> = argv.skip(1).collect();
    if let [flag, text] = args.as_slice() {
        if flag == title::FLAG {
            return title::hold(text);
        }
    }
    let parsed = match bu_service::options(&args, b"P", b"") {
        Ok(parsed) => parsed,
        Err(Stop::Bad(_)) => return bu_service::wrong_use(USAGE, 1),
        Err(stop) => {
            return bu_service::stop("runsvdir", env!("CARGO_PKG_VERSION"), USAGE, HELP, stop, 1)
        }
    };
    let Some(path) = parsed.operands.first() else {
        return bu_service::wrong_use(USAGE, 1);
    };
    let say = |text: &str| complain(&[b"runsvdir ", path.as_bytes(), b": ", text.as_bytes()]);
    if let Some(log) = parsed.operands.get(1) {
        if log.len() < title::LEAST {
            say("warning: log must have at least seven characters.");
            say("warning: log service disabled.");
        } else if let Err(e) = title::start(Path::new("/"), log) {
            say(&format!("warning: unable to start the log: {}", reason(&e)));
        }
    }
    match serve(path, !parsed.given.is_empty()) {
        Ok(status) => status,
        Err(e) => {
            say(&format!("fatal: unable to wait: {}", reason(&e)));
            TROUBLE.into()
        }
    }
}
