//! Messages: to standard output in the foreground, to a log file when one is
//! named, and otherwise to the system log.
use crate::config;
use bu_sys::Entry;
use bu_time::{Timestamp, Zone};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::fchown,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(any(target_os = "linux", target_os = "breenix"))]
use std::{
    ffi::OsString,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::Component,
};

pub(super) struct Log {
    /// Standard output is where the messages go.
    pub foreground: bool,
    file: Option<(PathBuf, File)>,
    /// The classes and kinds that logconfig lets through.
    pub mask: u16,
    /// How much -d and -D ask for.
    pub debug: u32,
    /// With -u, as long as this is the superuser: see `open`.
    pub guard: Guard,
    zone: Option<Zone>,
}

/// The user and the group of -u.
pub(super) type Guard = Option<(u32, u32)>;

/// Open a file to write at its end, and say in which folder it is. The account of -u can
/// own a folder and put symbolic links in it, and the superuser opens the file before it
/// becomes that account. So with a guard, only links of the superuser are followed in front
/// of the file, and none in its place. A new file belongs to the account, which has to
/// open it again later.
pub(super) fn open(path: &Path, guard: Guard) -> io::Result<(File, File)> {
    let name = Path::new(path.file_name().ok_or(io::ErrorKind::IsADirectory)?);
    let Some((uid, gid)) = guard else {
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        let folder = Entry { parent: None, name: above(path) }.pin_directory()?;
        return Ok((file, folder));
    };
    let folder = folder(above(path))?;
    let entry = Entry { parent: Some(&folder), name };
    match entry.create_new(0o666) {
        // Without the superuser, it is the account's already.
        Ok(file) => drop(fchown(&file, Some(uid), Some(gid))),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let file = entry.open_append_nofollow(0o666)?;
    Ok((file, folder))
}
fn above(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}
/// A folder that is reached without a link of another account than this one or the
/// superuser.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn folder(path: &Path) -> io::Result<File> {
    /// The most links on the way.
    const LINKS: usize = 40;
    let start = |path: &Path| {
        let name = Path::new(if path.is_absolute() { "/" } else { "." });
        Entry { parent: None, name }.pin_directory()
    };
    let steps = |path: &Path| -> Vec<OsString> {
        let steps = path.components().rev();
        steps.filter(|c| !matches!(c, Component::RootDir)).map(|c| c.as_os_str().into()).collect()
    };
    let (mut at, mut rest, mut links) = (start(path)?, steps(path), 0);
    while let Some(step) = rest.pop() {
        let next = Entry { parent: Some(&at), name: Path::new(&step) }.pin(false, false)?;
        let Some(target) = target(&next)? else {
            at = next;
            continue;
        };
        links += 1;
        if links > LINKS {
            return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
        }
        if target.is_absolute() {
            at = start(&target)?;
        }
        rest.extend(steps(&target));
    }
    Ok(at)
}
/// Where a link leads, if this is one and not that of another account. All is asked of the open
/// link itself, as its name can be another link a moment later.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn target(link: &File) -> io::Result<Option<PathBuf>> {
    let status = link.metadata()?;
    if !status.is_symlink() {
        return Ok(None);
    }
    if ![0, bu_sys::user_ids().1].contains(&status.uid()) {
        return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
    }
    let name = Entry { parent: Some(link), name: Path::new("") }.read_link(4096)?;
    Ok(Some(PathBuf::from(OsString::from_vec(name))))
}
/// There is no -u here.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn folder(path: &Path) -> io::Result<File> {
    Entry { parent: None, name: path }.pin_directory()
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn a_link_is_read_by_its_handle() {
    use std::os::unix::fs::symlink;
    let folder = std::env::temp_dir().join(format!("ntpd-link-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let [name, other] = ["name", "other"].map(|name| folder.join(name));
    symlink("first", &name).unwrap();
    symlink("second", &other).unwrap();
    let link = Entry { parent: None, name: &name }.pin(false, false).unwrap();
    std::fs::rename(&other, &name).unwrap();
    assert_eq!(target(&link).unwrap().unwrap(), Path::new("first"));
    assert!(target(&File::open(&folder).unwrap()).unwrap().is_none());
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Everything but the events of single servers and of the system, which
/// `logconfig =all` adds.
pub(super) const USUAL: u16 = !(config::PEER_EVENTS | config::SYSTEM_EVENTS);

impl Log {
    pub fn new(foreground: bool, debug: u32) -> Self {
        // Take the zone now: the file may be out of reach after a chroot.
        let tz = std::env::var("TZ").ok();
        let zone = Zone::load(tz.as_deref()).ok();
        Self { foreground, file: None, mask: USUAL, debug, guard: None, zone }
    }

    pub fn open(&mut self, path: &Path) -> io::Result<()> {
        let (file, _) = open(path, self.guard)?;
        self.file = Some((path.to_owned(), file));
        Ok(())
    }
    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }
    /// SIGHUP: the file may have been moved, so take it by its name again.
    /// When that fails, the old one goes on.
    pub fn reopen(&mut self) {
        if let Some((path, _)) = &self.file {
            let path = path.clone();
            if let Err(e) = self.open(&path) {
                let name = bu_quote::locale(path.as_os_str());
                self.error(&format!("cannot reopen {name}: {}", bu_diag::file_error(&e)));
            }
        }
    }

    fn write(&mut self, class: &str, text: &str, error: bool) {
        // Names from the network are in some messages. Keep each on its line.
        let text: String = text.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        let pid = std::process::id();
        if self.file.is_none() && !self.foreground {
            let body = format!("{class}: {text}");
            // daemon.err and daemon.notice.
            let priority = if error { 27 } else { 29 };
            let _ = bu_syslog::local(priority, format!("ntpd[{pid}]").as_bytes(), body.as_bytes());
            return;
        }
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let stamp = Timestamp::new(since.as_secs() as i64, 0).ok();
        let stamp = stamp.zip(self.zone.as_ref());
        let stamp = stamp.and_then(|(t, zone)| zone.format(t, "%Y-%m-%dT%H:%M:%S").ok());
        let line = format!("{} ntpd[{pid}]: {class}: {text}\n", stamp.unwrap_or_default());
        let _ = match &mut self.file {
            Some((_, file)) => file.write_all(line.as_bytes()),
            None => bu_sys::stdout().write_all(line.as_bytes()),
        };
    }
    pub fn say(&mut self, class: &str, text: &str) {
        self.write(class, text, false);
    }
    /// The same for a message that logconfig can turn off.
    pub fn kind(&mut self, bits: u16, class: &str, text: &str) {
        if self.mask & bits != 0 {
            self.say(class, text);
        }
    }
    /// Whoever waits for -q sees this, also when the messages go to a file.
    pub fn tell(&mut self, class: &str, text: &str) {
        self.say(class, text);
        if self.foreground && self.file.is_some() {
            bu_sys::eprintln!("ntpd: {text}");
        }
    }
    pub fn error(&mut self, text: &str) {
        self.write("ERR", text, true);
    }
    /// What -d shows.
    pub fn debug(&self, level: u32, text: impl FnOnce() -> String) {
        if self.debug >= level && self.foreground {
            let _ = writeln!(bu_sys::stdout(), "{}", text());
        }
    }
}
