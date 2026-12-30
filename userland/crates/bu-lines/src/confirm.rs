//! The questions of the option confirm and of :confirm, and the copies that the option
//! backup keeps of the files that are saved. Vim's reference manual, options.txt.
use super::{
    file::{pass_attributes, Way},
    files::expanded,
    recovery::{folders, key},
    Editor, Result, REFUSED,
};
use std::{
    ffi::OsStr,
    fs, io,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

pub(crate) const NO_BACKUP: &str = "Cannot make a backup file";

/// Copy a file, first to a new one that then takes the place of what has the name. A link
/// that somebody put there does not lead the copy to another file. The copy lets nobody read it
/// who could not read the file, and nobody is another user by running it.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok_and(|data| data.is_dir()) {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    let mut new = to.as_os_str().to_owned();
    new.push(format!(".{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    let mut fill = || {
        let mut from = fs::File::open(from)?;
        io::copy(&mut from, &mut file)?;
        let (old, made) = (from.metadata()?, file.metadata()?);
        let (owner, group) = (old.uid(), old.gid());
        if owner != made.uid() {
            // Only root can do this. The copy belongs to who made it otherwise.
            let _ = fchown(&file, Some(owner), None);
        }
        let shared = group == made.gid() || fchown(&file, None, Some(group)).is_ok();
        // What the group may do is for that of the file. Another one may do what all may.
        let mode = match (shared, old.mode() & 0o777) {
            (true, mode) => mode,
            (false, mode) => mode & 0o707 | (mode & 7) << 3,
        };
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        let _ = pass_attributes(&from, &file);
        fs::rename(&new, to)
    };
    fill().inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

impl Editor {
    /// Ask a question whose answers are letters, the first of them for Enter. None if
    /// nobody wants to be asked.
    fn choose(&mut self, question: &[u8], keys: &str, letters: &[u8]) -> Option<u8> {
        if !self.ask || !self.confirming && !self.flag("confirm") {
            return None;
        }
        let asker = self.asker.clone()?;
        // Escape is to do nothing.
        Some(asker.choose(question, keys, letters).unwrap_or(b'c'))
    }

    /// See to it that text is saved, or may be lost, before a command goes on. Returns
    /// false if there is nobody to ask.
    pub(crate) fn asks_to_save(&mut self, out: &mut dyn Write) -> Result<bool> {
        let name = match &self.name[..] {
            b"" => b"Untitled",
            name => name,
        };
        let question = [b"Save changes to \"", name, b"\"?"].concat();
        match self.choose(&question, "[Y]es, (N)o, (C)ancel: ", b"ync") {
            None => return Ok(false),
            Some(b'y') => self.save(out)?,
            Some(b'n') => {}
            Some(_) => return Err(REFUSED),
        }
        Ok(true)
    }

    /// The same for all files, before the editor ends, or for all but the one that is edited.
    pub(crate) fn asks_to_save_all(&mut self, own: bool, out: &mut dyn Write) -> Result<bool> {
        let mut left = self.unsaved();
        if own && self.buffer.modified() {
            left.insert(0, self.number);
        }
        while let Some(&number) = left.first() {
            let name = match self.name_of(number) {
                None | Some(b"") => b"Untitled",
                Some(name) => name,
            };
            let question = [b"Save changes to \"", name, b"\"?"].concat();
            let (keys, letters) = match left.len() {
                1 => ("[Y]es, (N)o, (C)ancel: ", &b"ync"[..]),
                _ => (
                    "[Y]es, (N)o, Save (A)ll, (D)iscard All, (C)ancel: ",
                    &b"ynadc"[..],
                ),
            };
            match self.choose(&question, keys, letters) {
                None => return Ok(false),
                Some(b'y') if number == self.number => self.save(out)?,
                Some(b'y') => {
                    let saved = self.within(number, |editor| editor.save(&mut io::sink()));
                    saved.unwrap_or(Ok(()))?;
                }
                Some(b'n') => {}
                Some(b'a') => {
                    self.write_files(left, false, out)?;
                    break;
                }
                Some(b'd') => break,
                Some(_) => {
                    let name = self.name_of(number).unwrap_or_default().to_vec();
                    self.go_to_unsaved(number, &name, out)?;
                    return Err(REFUSED);
                }
            }
            left.remove(0);
        }
        Ok(true)
    }

    /// Ask something with yes or no, where no is what a plain Enter says unless `yes`.
    /// Returns false if there is nobody to ask, and fails after a no.
    pub(crate) fn asks_whether(&mut self, question: &[u8], yes: bool) -> Result<bool> {
        let (keys, letters) = match yes {
            true => ("[Y]es, (N)o: ", b"yn"),
            false => ("(Y)es, [N]o: ", b"ny"),
        };
        match self.choose(question, keys, letters) {
            None => Ok(false),
            Some(b'y') => Ok(true),
            Some(_) => Err(REFUSED),
        }
    }

    /// Write the text to its file.
    pub(crate) fn save(&mut self, out: &mut dyn Write) -> Result<()> {
        // What ++ff= asks for is for the command, and not for this file.
        let forced = std::mem::take(&mut self.forced);
        let result = self.file_command(b'w', None, b"", false, out);
        self.forced = forced;
        result
    }

    /// How a file gets its new text.
    pub(crate) fn way_to_save(&self, path: &Path) -> Way {
        let words = self.value("backupcopy").split(|&b| b == b',');
        let has = |word: &[u8]| self.options.ex && words.clone().any(|other| other == word);
        Way {
            over: match (has(b"yes"), has(b"no")) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                // A link stays one, and so does the file that it leads to.
                _ => Some(true).filter(|_| self.options.ex && path.is_symlink()),
            },
            breaks: (has(b"breaksymlink"), has(b"breakhardlink")),
        }
    }

    /// Keep a copy of the file that a command is about to write.
    pub(crate) fn back_up(&mut self, path: &Path) -> Result<()> {
        let old = fs::metadata(path).is_ok_and(|data| data.is_file());
        if !self.flag("backup") || !old {
            return Ok(());
        }
        let named = path.as_os_str().as_bytes();
        let whole = key(named).unwrap_or_else(|_| named.to_vec());
        if !self.file_rules_of("backupskip").keeps(&whole) {
            return Ok(());
        }
        let last = path.file_name().unwrap_or_default().as_bytes();
        let own = path.parent().unwrap_or(Path::new(""));
        for folder in folders(self.value("backupdir")) {
            let relative = folder == b"." || folder.starts_with(b"./");
            let mut to = PathBuf::from(OsStr::from_bytes(&expanded(&folder)));
            if relative {
                to = own.join(to);
            }
            // With two slashes at the end the name says where the file was.
            let mut name = match folder.ends_with(b"//") {
                true => {
                    let part = |&b: &u8| if b == b'/' { b'%' } else { b };
                    whole.iter().map(part).collect()
                }
                false => last.to_vec(),
            };
            name.extend(self.value("backupext"));
            let to = to.join(OsStr::from_bytes(&name));
            if copy(path, &to).is_ok() {
                return Ok(());
            }
        }
        Err(self.blame(named, NO_BACKUP))
    }
}
