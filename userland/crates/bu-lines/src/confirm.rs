//! The questions of the option confirm and of :confirm, and the copies that the option
//! backup keeps of the files that are saved. Vim's reference manual, options.txt.
use super::{
    file::{copy_to, Old, Way},
    files::expanded,
    recovery::{folders, key},
    Editor, Result, REFUSED,
};
use std::{
    ffi::OsStr,
    fs, io,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

/// Three ways to have no backup, which Vim tells apart: a file that is written in place has none,
/// or there is no room for one, and a new file has none.
pub(crate) const NO_BACKUP_COPY: &str = "Cannot create a backup file";
pub(crate) const NO_ROOM_FOR_BACKUP: &str = "Cannot write a backup file";
pub(crate) const NO_BACKUP: &str = "Cannot make a backup file";

/// Copy a file, first to a new one that then takes the place of what has the name. A link
/// that somebody put there does not lead the copy to another file.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok_and(|data| data.is_dir()) {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    let mut new = to.as_os_str().to_owned();
    new.push(format!(".{}", std::process::id()));
    copy_to(from, Path::new(&new))?;
    fs::rename(&new, to).inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })?;
    super::file::sync_name(to);
    Ok(())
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
            Some(b'y') => self.save_and_part(out)?,
            Some(b'n') => {}
            Some(_) => return Err(REFUSED),
        }
        Ok(true)
    }

    /// Ask whether the program in a terminal can end. Returns false if there is nobody to ask.
    pub(crate) fn asks_to_end(&mut self, file: usize) -> Result<bool> {
        let name = self.name_of(file).unwrap_or_default();
        let question = [b"Kill job in \"", name, b"\"?"].concat();
        match self.choose(&question, "[Y]es, (N)o, (C)ancel: ", b"ync") {
            None => Ok(false),
            Some(b'y') => Ok(true),
            Some(_) => Err(REFUSED),
        }
    }

    /// The same for all files, before the editor ends, but for those in `given`. A command of an
    /// event can change one that was saved, or that can go, and then it is asked about again.
    pub(crate) fn asks_to_save_all(
        &mut self,
        mut given: Vec<(usize, u64)>,
        out: &mut dyn Write,
    ) -> Result<bool> {
        loop {
            let mut left = self.unsaved();
            if self.buffer.modified() {
                left.insert(0, self.number);
            }
            let mut left: Vec<_> = left.into_iter().map(|n| (n, self.version_of(n))).collect();
            left.retain(|text| !given.contains(text));
            let Some(&(number, version)) = left.first() else {
                return Ok(true);
            };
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
                Some(b'n') => given.push((number, version)),
                Some(b'a') => {
                    let numbers = left.into_iter().map(|text| text.0).collect();
                    self.write_files(numbers, false, out)?;
                }
                Some(b'd') => return Ok(true),
                Some(_) => {
                    let name = self.name_of(number).unwrap_or_default().to_vec();
                    self.go_to_unsaved(number, &name, out)?;
                    return Err(REFUSED);
                }
            }
        }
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

    /// How a file gets its new text, and where the old one is meanwhile. The option backup keeps a
    /// copy of it, which is made here.
    pub(crate) fn way_to_save(&mut self, path: &Path, forced: bool) -> Result<Way> {
        let words = self.value("backupcopy").split(|&b| b == b',');
        let has = |word: &[u8]| self.options.ex && words.clone().any(|other| other == word);
        let mut way = Way {
            over: match (has(b"yes"), has(b"no")) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                // A link stays one, and so does the file that it leads to.
                _ => Some(true).filter(|_| self.options.ex && path.is_symlink()),
            },
            breaks: (has(b"breaksymlink"), has(b"breakhardlink")),
            old: Old::Nowhere,
            forced,
        };
        let Some(names) = self.backup_names(path) else {
            return Ok(way);
        };
        if !self.flag("backup") {
            if !self.options.ex || self.flag("writebackup") {
                way.old = Old::Copied(names);
            }
            return Ok(way);
        }
        let mut error = io::ErrorKind::NotFound.into();
        for name in names {
            match copy(path, &name) {
                Ok(()) => {
                    way.old = Old::Kept(name);
                    return Ok(way);
                }
                Err(e) => error = e,
            }
        }
        if forced {
            return Ok(way);
        }
        Err(self.without_backup(path, &way, &error))
    }

    /// The names for a copy of the file that a command is about to write, the best first. None
    /// if there is no file, or if nobody wants a copy of it.
    fn backup_names(&self, path: &Path) -> Option<Vec<PathBuf>> {
        fs::metadata(path).ok().filter(|data| data.is_file())?;
        let last = path.file_name().unwrap_or_default().as_bytes();
        let own = path.parent().unwrap_or(Path::new(""));
        if !self.options.ex {
            // ed has no options that say where, and cannot be told to go on without one.
            let name = [last, b"~"].concat();
            let folders = [own, Path::new("/var/tmp"), Path::new("/tmp")];
            return Some(folders.map(|dir| dir.join(OsStr::from_bytes(&name))).into());
        }
        let named = path.as_os_str().as_bytes();
        let whole = key(named).unwrap_or_else(|_| named.to_vec());
        if !self.file_rules_of("backupskip").keeps(&whole) {
            return None;
        }
        let name_in = |folder: Vec<u8>| {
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
            to.join(OsStr::from_bytes(&name))
        };
        let folders = folders(self.value("backupdir"));
        Some(folders.into_iter().map(name_in).collect())
    }

    /// Say why a file is not saved without a backup, as Vim does.
    pub(crate) fn without_backup(
        &mut self,
        path: &Path,
        way: &Way,
        error: &io::Error,
    ) -> &'static str {
        // Where no new file can take its place, a file is written in place.
        const W_OK: u32 = 2;
        let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new(".")).as_os_str().as_bytes();
        let stays = || {
            fs::metadata(path).is_ok_and(|data| data.nlink() > 1)
                || bu_sys::check_access(folder, W_OK).is_err()
        };
        // Measured, for each of the three.
        let why = match way.over {
            _ if error.kind() == io::ErrorKind::StorageFull => NO_ROOM_FOR_BACKUP,
            Some(false) => NO_BACKUP,
            None if matches!(way.old, Old::Nowhere) && !stays() => NO_BACKUP,
            _ => NO_BACKUP_COPY,
        };
        self.blame(path.as_os_str().as_bytes(), why)
    }
}
