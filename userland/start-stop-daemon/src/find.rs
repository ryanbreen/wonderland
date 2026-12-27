//! Look for the processes that satisfy every matching option.
use crate::{
    fatal, options::Options, say, warn, Failure, Level, NOTHING_DONE, NOT_RUNNING, UNKNOWN,
};
use bu_proc::{Proc, Stat};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

/// proc(5) keeps this much of a name on Linux and Breenix.
const NAME_LENGTH: usize = 15;

/// What a PID file says.
#[derive(Debug, PartialEq)]
enum Content {
    Missing,
    /// No number of a process, which --status cannot judge.
    Useless,
    Pid(i32),
}

/// Whether a process exists has to be seen, or the signal will tell.
#[derive(Clone, Copy, PartialEq)]
pub enum Existence {
    Checked,
    Assumed,
}

pub struct Finder<'a> {
    options: &'a Options,
    proc: Proc,
    program: Option<Program<'a>>,
}

/// The program of --exec.
struct Program<'a> {
    path: &'a Path,
    file: Metadata,
    /// Whether the file holds many commands, and the path says which one is meant.
    many: bool,
}

/// Whether a file is the bit bucket, which any user may write.
pub fn is_null(metadata: &Metadata) -> bool {
    metadata.file_type().is_char_device()
        && fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == metadata.rdev())
}

impl<'a> Finder<'a> {
    pub fn new(options: &'a Options) -> Result<Self, Failure> {
        let proc = Proc::new("/");
        let program = match &options.exec {
            None => None,
            Some(path) => {
                let file =
                    fs::metadata(path).map_err(|e| fatal("unable to stat ", path, Some(&e)))?;
                let path = Path::new(path);
                let many = proc.holds_many(path, &file);
                Some(Program { path, file, many })
            }
        };
        let cut = cfg!(any(target_os = "linux", target_os = "breenix"));
        if cut
            && options
                .name
                .as_ref()
                .is_some_and(|name| name.len() > NAME_LENGTH)
        {
            warn(format_args!(
                "this system is not able to track process names\n\
                 longer than {NAME_LENGTH} characters, please use --exec instead of --name."
            ));
        }
        Ok(Self {
            options,
            proc,
            program,
        })
    }

    /// The numbers of the processes that match. Without `Checked`, a number
    /// that is the only condition is given as it is.
    pub fn find(&self, existence: Existence) -> Result<Vec<i32>, Failure> {
        let options = self.options;
        let given = match (&options.pidfile, options.pid) {
            (Some(path), _) => match self.read_pidfile(path)? {
                Content::Pid(pid) => Some(pid),
                Content::Missing | Content::Useless => return Ok(Vec::new()),
            },
            (None, pid) => pid,
        };
        let Some(pid) = given else {
            let found = self.proc.select(|stat| self.matches(stat));
            let found = found.map_err(|e| Failure::Fatal(bu_diag::file_error(&e).into()))?;
            return Ok(found.iter().map(|stat| stat.pid as i32).collect());
        };
        let stat = self.proc.stat(pid as u32);
        if existence == Existence::Assumed && self.alone() {
            let over = stat.is_ok_and(|stat| ended(&stat));
            return Ok(if over { Vec::new() } else { vec![pid] });
        }
        Ok(match stat {
            Ok(stat) if stat.pid == pid as u32 && self.matches(&stat) => vec![pid],
            _ => Vec::new(),
        })
    }

    /// Whether nothing but a number tells which process is meant.
    fn alone(&self) -> bool {
        let options = self.options;
        options.exec.is_none()
            && options.name.is_none()
            && options.user.is_none()
            && options.ppid.is_none()
    }

    fn matches(&self, stat: &Stat) -> bool {
        let options = self.options;
        stat.pid != std::process::id()
            && stat.pid != 0
            && !ended(stat)
            && options
                .name
                .as_ref()
                .is_none_or(|name| name.as_bytes() == stat.comm)
            && options.ppid.is_none_or(|ppid| ppid as u32 == stat.ppid)
            && options
                .user
                .as_ref()
                .is_none_or(|(_, uid)| self.owner(stat.pid) == Some(*uid))
            && self
                .program
                .as_ref()
                .is_none_or(|program| self.runs(stat, program))
    }

    /// The effective user, which owns the process's directory in proc(5).
    fn owner(&self, pid: u32) -> Option<u32> {
        let fields = self.proc.status(pid).ok()?;
        let ids = fields.get(b"Uid".as_slice())?;
        let ids = ids
            .split(u8::is_ascii_whitespace)
            .filter(|id| !id.is_empty());
        std::str::from_utf8(ids.clone().nth(1).or(ids.clone().next())?)
            .ok()?
            .parse()
            .ok()
    }

    /// Whether a process runs a program. An upgrade replaces the file under a
    /// service, whose link then says that the old one is deleted. The new file
    /// of that name counts as its program. In another mount namespace, such as
    /// a container's, the same name means another file.
    ///
    /// All commands of a file such as `bu` run that file, and one of them has to be the one
    /// that the path names. Else to stop one would stop the shell too.
    fn runs(&self, stat: &Stat, program: &Program) -> bool {
        self.runs_file(stat.pid, &program.file)
            && (!program.many || self.proc.runs_command(stat, program.path))
    }

    fn runs_file(&self, pid: u32, program: &Metadata) -> bool {
        let same = |m: &Metadata| m.dev() == program.dev() && m.ino() == program.ino();
        let link = format!("{pid}/exe");
        let file = self.proc.metadata(&link);
        if file.as_ref().is_ok_and(same) {
            return true;
        }
        let Ok(path) = self.proc.read_link(&link) else {
            return false;
        };
        let bytes = path.as_os_str().as_bytes();
        let old = bytes.strip_suffix(b" (deleted)");
        if old.is_none() && file.is_ok() {
            return false;
        }
        // Systems without such namespaces have neither link.
        let mounts = |who: &str| self.proc.read_link(format!("{who}/ns/mnt")).ok();
        mounts(&pid.to_string()) == mounts("self")
            && fs::metadata(OsStr::from_bytes(old.unwrap_or(bytes))).is_ok_and(|m| same(&m))
    }

    /// The number in a PID file. A file that others can write could name any
    /// process, and one that a service's own user wrote says nothing certain
    /// unless something else about the process matches. The same goes for a
    /// link, which that user can point at a file of root's.
    fn read_pidfile(&self, path: &OsStr) -> Result<Content, Failure> {
        let insecure = |what: &str| {
            let message = [OsStr::new(what), path, OsStr::new(" is insecure")];
            Failure::Fatal(message.into_iter().collect())
        };
        // Do not wait for the writer of a FIFO.
        let mut flags = bu_sys::OpenFlags::NONBLOCK;
        if self.alone() {
            flags |= bu_sys::OpenFlags::NOFOLLOW;
        }
        let open = OpenOptions::new()
            .read(true)
            .custom_flags(flags as i32)
            .open(path);
        let file = match open {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Content::Missing),
            Err(_) if self.alone() && Path::new(path).is_symlink() => {
                return Err(insecure("matching only on symbolic link pidfile "))
            }
            open => open.map_err(|e| fatal("unable to open pidfile ", path, Some(&e)))?,
        };
        let metadata = file
            .metadata()
            .map_err(|e| fatal("unable to stat pidfile ", path, Some(&e)))?;
        if !is_null(&metadata) {
            let insecure = |what| Err(insecure(what));
            if metadata.mode() & 0o002 != 0 {
                return insecure("matching on world-writable pidfile ");
            }
            let me = bu_sys::user_ids().1;
            if self.alone() && metadata.uid() != me && metadata.uid() != 0 {
                return insecure("matching only on non-root pidfile ");
            }
        }
        let mut bytes = Vec::new();
        // A directory opens and does not read.
        let read = file.take(64).read_to_end(&mut bytes);
        Ok(match read.ok().and_then(|_| first_number(&bytes)) {
            Some(pid) => Content::Pid(pid),
            None => Content::Useless,
        })
    }

    /// What the messages call the processes.
    pub fn what(&self) -> OsString {
        let options = self.options;
        if let Some(name) = options.name.as_ref().or(options.exec.as_ref()) {
            return name.clone();
        }
        let quoted = |before: &str, text: &OsStr| {
            [OsStr::new(before), text, OsStr::new("'")]
                .into_iter()
                .collect()
        };
        if let Some(path) = &options.pidfile {
            return quoted("process in pidfile '", path);
        }
        if let Some(pid) = options.pid {
            return format!("process with pid {pid}").into();
        }
        if let Some(ppid) = options.ppid {
            return format!("process(es) with parent pid {ppid}").into();
        }
        let owner = options
            .user
            .as_ref()
            .map_or(OsStr::new(""), |(text, _)| text);
        quoted("process(es) owned by '", owner)
    }

    /// The answer when no process was there to signal.
    pub fn none(&self) -> u8 {
        if self.options.level > Level::Quiet {
            say(&[
                b"No ",
                self.what().as_bytes(),
                b" found running; none killed.\n",
            ]);
        }
        if self.options.oknodo {
            0
        } else {
            NOTHING_DONE
        }
    }
}

/// Whether a process is over, and only its parent has not asked how it ended.
/// The first thread of a process can end before the others do.
fn ended(stat: &Stat) -> bool {
    /// proc_pid_stat(5), num_threads.
    const THREADS: usize = 20;
    matches!(stat.state, b'Z' | b'X') && stat.field(THREADS).is_none_or(|threads| threads <= 1)
}

/// The number at the start of a PID file. Zero and negative numbers mean process
/// groups to kill(2), and a file that names one is broken.
fn first_number(bytes: &[u8]) -> Option<i32> {
    let bytes = bytes.trim_ascii_start();
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let number = std::str::from_utf8(&bytes[..digits]).ok()?.parse().ok()?;
    Some(number).filter(|&pid| pid > 0)
}

/// --status, with the exit statuses of the Linux Standard Base.
pub fn status(options: &Options) -> Result<u8, Failure> {
    let finder = Finder::new(options)?;
    if let Some(path) = &options.pidfile {
        if finder.read_pidfile(path)? == Content::Useless {
            return Ok(UNKNOWN);
        }
    }
    if !finder.find(Existence::Checked)?.is_empty() {
        return Ok(0);
    }
    let left = options
        .pidfile
        .as_ref()
        .is_some_and(|path| Path::new(path).exists());
    Ok(if left { NOTHING_DONE } else { NOT_RUNNING })
}
