//! Editing in place: the library that -i inplace names, and the functions
//! inplace::begin and inplace::end. The manual pages gawk(1) and inplace(3am)
//! say what they are for. The rest was observed in runs of Debian's gawk
//! 5.2.1 on files made for it.
//!
//! The library has no text in awk. It is a place in the program, and the
//! operations here run between the rules in front of it and those behind it.
//! What the program prints for a file goes to a new file next to it, which
//! takes the name when the next file starts, or at the END rules.
use super::{
    code::{Op, ERRNO},
    modules::reason,
    streams::{Lost, Stream},
    value::Value,
    vm::Vm,
    ByteSlice, Flow, OsStr, OsStrExt, Res,
};
use bu_sys::ScratchFile;
use std::{
    collections::HashMap,
    env,
    fs::{self, File, Permissions},
    io,
    os::{
        fd::OwnedFd,
        unix::fs::{fchown, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// The file that the name stands for. Nothing has to be there.
pub const LIBRARY: &str = "/usr/share/awk/inplace.awk";

/// Messages of the original name these lines of its library: the one that
/// loads the module, and the ones whose operations finish and start a file.
const LOAD: usize = 30;
pub const AT_FILE: [(usize, Op); 2] = [(57, Op::FinishEdit), (59, Op::StartEdit)];
pub const AT_END: [(usize, Op); 1] = [(66, Op::FinishEdit)];

/// The library as a source: the line that loads the module, among empty ones
/// that give messages their place.
pub fn text() -> String {
    let after = "\n".repeat(AT_END[0].0 - LOAD + 1);
    format!("{}@load \"inplace\"{after}", "\n".repeat(LOAD - 1))
}

#[derive(Default)]
pub(super) struct Edits {
    active: Option<Edit>,
    /// The file that the library started, and its place in ARGV. Its editing
    /// need not be active, if it was no file to edit.
    started: Option<(usize, Vec<u8>)>,
    /// This process comes from a fork() during an edit, so the library edits nothing here.
    left: bool,
    /// The suffix before an assignment among the operands took it away.
    suffix: Vec<u8>,
    /// The files that this run wrote, and the older ones that it kept of each.
    kept: HashMap<Identity, Vec<Identity>>,
    /// How many names of new files were tried.
    names: usize,
}

struct Edit {
    /// Where the names start, whatever folder is the current one later.
    folder: PathBuf,
    /// Nothing in a process that fork() made, because the old one finishes the edit.
    new: Option<ScratchFile>,
    file: File,
    /// Where standard output went before, and its buffer.
    stdout: (OwnedFd, Stream),
}

fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

/// The device and the inode.
type Identity = (u64, u64);

fn identity(file: &Path) -> io::Result<Identity> {
    let data = fs::symlink_metadata(file)?;
    Ok((data.dev(), data.ino()))
}

impl Edits {
    /// Whether standard output is a new file that is to replace another.
    pub(super) fn editing(&self) -> bool {
        self.active.is_some()
    }
    /// Leave the edit to the process that this one is a copy of, and the files behind it too.
    /// The name of the new file, and the old contents under the suffix, exist only once.
    /// Return the path of the new file, if this process prints to it.
    pub(super) fn leave(&mut self) -> Option<PathBuf> {
        let new = self.active.as_mut()?.new.take()?;
        self.left = true;
        let path = new.path().to_owned();
        // Only this process forgets it.
        let _ = new.keep();
        Some(path)
    }
    /// A new name in the folder of FILE.
    fn name(&mut self, file: &Path) -> PathBuf {
        self.names += 1;
        file.with_file_name(format!(".gawk-{}-{}", std::process::id(), self.names))
    }
    /// Create an empty file in the folder of FILE.
    pub(super) fn create(&mut self, file: &Path) -> io::Result<(ScratchFile, File)> {
        loop {
            match ScratchFile::create(self.name(file)) {
                // An earlier process of this number was killed.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                result => return result,
            }
        }
    }
    /// Give FILE the name BACKUP too. A file that has it already is replaced
    /// at once, unless it is one of those that this run KEPT of FILE.
    fn keep(&mut self, file: &Path, backup: &Path, kept: &mut Vec<Identity>) -> io::Result<()> {
        let id = identity(file)?;
        if let Err(e) = fs::hard_link(file, backup) {
            let there = fs::symlink_metadata(backup);
            if e.kind() != io::ErrorKind::AlreadyExists || there.is_ok_and(|m| m.is_dir()) {
                return Err(e);
            }
            let old = identity(backup)?;
            if kept.contains(&old) {
                return Ok(());
            }
            if old != id {
                let link = self.name(backup);
                fs::hard_link(file, &link)?;
                fs::rename(&link, backup).inspect_err(|_| {
                    let _ = fs::remove_file(&link);
                })?;
            }
        }
        kept.push(id);
        Ok(())
    }
}

/// A file never gets its name back with a part missing, whatever PROCINFO says.
fn cut_short(lost: Lost) -> Res<()> {
    Err(Flow::Fail(Box::new(crate::Failure::Write(lost.text))))
}

impl Vm {
    /// The folder where names start now, if the program can change it later.
    /// Only chdir() does that, and without it a name works as it is.
    pub(super) fn folder(&self) -> Res<PathBuf> {
        if !self.cfg.modules.iter().any(|m| m == "filefuncs") {
            return Ok(PathBuf::new());
        }
        env::current_dir().map_err(|e| {
            let why = reason(&e);
            format!("inplace::begin: cannot find the current folder ({why})").into()
        })
    }

    /// Let the output replace the file that starts, unless the program has
    /// turned this off.
    pub(super) fn start_edit(&mut self) -> Res<()> {
        if self.edits.left || !self.get("inplace::enable").truth(self.exact) {
            return Ok(());
        }
        // A rule can change FILENAME, but not which file is read.
        let (index, name) = self.input.current();
        let name = name.to_vec();
        let folder = self.input.folder.clone();
        let file = folder.join(path(&name));
        let regular = fs::metadata(&file).is_ok_and(|m| m.is_file());
        if regular && File::open(&file).is_err() {
            // The message is up to whoever wants to read it.
            return Ok(());
        }
        self.begin_edit(&name, folder)?;
        if name != b"-" {
            self.edits.started = Some((index, name));
        }
        Ok(())
    }

    /// Put the output in the place of the file that the library started.
    pub(super) fn finish_edit(&mut self) -> Res<()> {
        let held = std::mem::take(&mut self.edits.suffix);
        let Some((_, name)) = self.edits.started.take() else {
            return Ok(());
        };
        let suffix = self.edit_suffix()?;
        self.end_edit(&name, if suffix.is_empty() { &held } else { &suffix })?;
        Ok(())
    }

    /// Remember the suffix, because an operand is about to assign a variable
    /// and the file in front of it is not finished yet.
    pub(super) fn hold_suffix(&mut self) -> Res<()> {
        if self.edits.started.is_some() {
            let suffix = self.edit_suffix()?;
            if !suffix.is_empty() {
                self.edits.suffix = suffix;
            }
        }
        Ok(())
    }

    fn edit_suffix(&self) -> Res<Vec<u8>> {
        let suffix = self.text(&self.get("inplace::suffix"))?.to_vec();
        if suffix.is_empty() {
            return Ok(self.text(&self.get("INPLACE_SUFFIX"))?.to_vec());
        }
        Ok(suffix)
    }

    /// Leave the current file as it is, if nothing was printed for it. A
    /// BEGINFILE rule has ended its turn before a record was read.
    pub(super) fn skip_edit(&mut self) -> Res<()> {
        let index = self.input.current().0;
        if !matches!(self.edits.started, Some((i, _)) if i == index) {
            return Ok(());
        }
        self.streams.flush_standard().map_or(Ok(()), cut_short)?;
        let edit = self.edits.active.as_ref();
        if edit.is_some_and(|e| e.file.metadata().is_ok_and(|m| m.len() == 0)) {
            self.drop_edit()?;
        }
        Ok(())
    }

    /// Remove a new file that is not finished. The old one stays. In a process that fork()
    /// made, this only ends what it prints there.
    pub(super) fn drop_edit(&mut self) -> Res<()> {
        self.edits.started = None;
        let Some(edit) = self.edits.active.take() else {
            return Ok(());
        };
        match (self.streams.restore(edit.stdout), edit.new) {
            (Ok(Some(lost)), None) => cut_short(lost),
            _ => Ok(()),
        }
    }

    /// Send standard output to a new file, which is to replace NAME in FOLDER.
    pub(super) fn begin_edit(&mut self, name: &[u8], folder: PathBuf) -> Res<Value> {
        if self.edits.active.is_some() {
            return Err("inplace::begin: in-place editing already active".into());
        }
        let shown = name.diagnostic();
        let failed = Value::Num(-1.);
        if matches!(name, b"" | b"-") {
            self.warn(&format!(
                "inplace::begin: disabling in-place editing for invalid FILENAME `{shown}'"
            ));
            return Ok(failed);
        }
        let file = &folder.join(path(name));
        let data = match fs::metadata(file) {
            Ok(data) => data,
            Err(e) => return Ok(self.refused("stat", name, &e)),
        };
        // These can lead to a regular file, but are not its name.
        let descriptor = name == b"/dev/stdin" || name.starts_with(b"/dev/fd/");
        if !data.is_file() || descriptor {
            self.warn(&format!("inplace::begin: `{shown}' is not a regular file"));
            return Ok(failed);
        }
        if let Err(e) = File::open(file) {
            return Ok(self.refused("read", name, &e));
        }
        let fatal = |what: &str, e: io::Error| {
            format!("inplace::begin: cannot {what} `{shown}' ({})", reason(&e))
        };
        let (new, output) = self
            .edits
            .create(file)
            .map_err(|e| fatal("create a file next to", e))?;
        // Who may not give files away can still have the group. The rights of
        // an account or a group go only to a file that belongs to it.
        let (uid, gid) = (data.uid(), data.gid());
        let mode = match fchown(&output, Some(uid), Some(gid)) {
            Ok(()) => data.mode() & 0o7777,
            Err(_) => {
                let _ = fchown(&output, None, Some(gid));
                data.mode() & 0o1777
            }
        };
        output
            .set_permissions(Permissions::from_mode(mode))
            .map_err(|e| fatal("set the mode for", e))?;
        let stdout = self.streams.redirect(&output)?;
        self.edits.active = Some(Edit {
            folder,
            new: Some(new),
            file: output,
            stdout,
        });
        Ok(Value::Num(0.))
    }

    fn refused(&mut self, what: &str, name: &[u8], e: &io::Error) -> Value {
        let (name, why) = (name.diagnostic(), reason(e));
        self.warn(&format!("inplace::begin: Cannot {what} `{name}' ({why})"));
        self.globals[ERRNO as usize] = Value::text(why.as_bytes());
        Value::Num(-1.)
    }

    /// Give standard output back, and the new file the name NAME. The old one
    /// gets the name with SUFFIX if there is one. What the program printed to
    /// other files is written first, because it can come from the old one.
    pub(super) fn end_edit(&mut self, name: &[u8], suffix: &[u8]) -> Res<Value> {
        let Some(edit) = self.edits.active.take() else {
            self.warn("inplace::end: in-place editing not active");
            return Ok(Value::Num(0.));
        };
        self.streams
            .restore(edit.stdout)?
            .map_or(Ok(()), cut_short)?;
        let Some(new) = edit.new else {
            return Ok(Value::Num(-1.));
        };
        for (path, lost) in self.streams.flush_files() {
            self.unwritten(lost.by("flush to", &path))?;
        }
        let shown = name.diagnostic();
        if !new.path().exists() {
            // See Streams::share().
            let what = "a process that fork() made could not write all of it";
            return Err(format!("inplace::end: cannot replace `{shown}' ({what})").into());
        }
        let file = edit.folder.join(path(name));
        let before = identity(&file).ok().and_then(|id| self.edits.kept.get(&id));
        let mut kept = before.cloned().unwrap_or_default();
        if !suffix.is_empty() {
            let backup = [name, suffix].concat();
            let old = edit.folder.join(path(&backup));
            self.edits.keep(&file, &old, &mut kept).map_err(|e| {
                let (backup, why) = (backup.diagnostic(), reason(&e));
                format!("inplace::end: link(`{shown}', `{backup}') failed ({why})")
            })?;
        }
        fs::rename(new.path(), &file)
            .map_err(|e| format!("inplace::end: cannot replace `{shown}' ({})", reason(&e)))?;
        new.keep()?;
        if let Ok(data) = edit.file.metadata() {
            self.edits.kept.insert((data.dev(), data.ino()), kept);
        }
        Ok(Value::Num(0.))
    }
}
