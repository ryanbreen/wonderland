//! Who else has a file open. Each editor keeps an empty file, locked as long as it has the
//! file open, in the folder of the copies for -r. Its name has the process and a number made
//! from the name of the file, so that nobody else reads that name there.
use super::{
    recovery::{key, opened, remove_own, PREFIX},
    settings::Local,
    Editor, Result,
};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// What another editor does, or did, with the file that is edited here.
#[derive(Debug, PartialEq)]
pub struct Opener {
    pub process: u32,
    /// Whether it still has the file open, or else ended without saving its edits.
    pub running: bool,
    pub modified: bool,
    /// The copy of the edits, if they were not saved.
    copy: Option<PathBuf>,
}

/// What the user says to the question about that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Edit,
    OnlyRead,
    Recover,
    /// Delete the copy of the edits, and ask about the next one if there is another.
    Delete,
    /// Not to open the file, and nothing else of the command line that wanted it.
    Quit,
    /// Nothing more of anything that runs, as with Ctrl-C.
    Abort,
}

/// Who puts the question to the user. The command that opens the file waits for the answer.
pub trait Asks {
    fn ask(&self, name: &[u8], opener: &Opener) -> Answer;
    /// Ask something whose answers are letters, the first of them for Enter. None is for
    /// Escape.
    fn choose(&self, question: &[u8], keys: &str, letters: &[u8]) -> Option<u8>;
    /// Ask something whose answer is y or n, and nothing else. Also returns the lines that the
    /// question left on the screen, one for each other key.
    /// `above` is what the question is about, on lines above it.
    fn agree(&self, above: &[u8], question: &str) -> (bool, String);
    /// The same as `choose`, below the output of a shell command if that is on the terminal,
    /// with a text of whole lines. Also returns whether that text stays there.
    fn warn(&self, text: &[u8], keys: &str, letters: &[u8]) -> (Option<u8>, bool);
    /// The command that starts next writes below the text, which stays on the screen.
    fn stay(&self) {}
    /// Another program gets the terminal, or can. What it does not expect there ends.
    fn lend(&self) {}
    /// Show a message while the command that said it goes on.
    fn tell(&self, _text: &[u8]) {}
    /// Show the screen as it is now, with the cursor at a row and a column from 1, while the
    /// command that wants it goes on: :redraw.
    fn draw(&self, _lines: Vec<Vec<u8>>, _at: (usize, usize)) {}
    /// Read a line that starts with a text that is already there: input().
    fn read(&self, _prompt: &[u8], _text: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The same for what nobody is to see: inputsecret().
    fn read_secret(&self, _prompt: &[u8], _text: &[u8]) -> Option<Vec<u8>> {
        None
    }
    /// The next key, as the terminal sends it: getchar(). Without `wait` it is one that was
    /// typed already, or nothing.
    fn key(&self, _wait: bool) -> Vec<u8> {
        Vec::new()
    }
    /// How many rows and columns the screen has.
    fn size(&self) -> (usize, usize) {
        (0, 0)
    }
    /// What the user does with a menu that is shown, within some time if there is one.
    fn press(&self, _limit: Option<Duration>) -> Press {
        Press::Gone
    }
    /// Whether the last question ended because of Ctrl-C, or because nobody is there to answer
    /// any more. What asks again and again has to end then.
    fn stopped(&self) -> bool {
        false
    }
}

/// What comes while a menu is shown that a function or a file opened.
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// A key, as `Asks::key` has it.
    Key(Vec<u8>),
    /// What the terminal says of the mouse, as it sends that.
    Mouse(Vec<u8>),
    /// The screen has so many rows and columns now, and nothing is on it.
    Screen(usize, usize),
    /// The time is over.
    Nothing,
    /// Nobody can answer.
    Gone,
}

/// What comes next of the keys that were typed by something else than the user.
pub enum Coming {
    /// A key, as the terminal sends it.
    Key(Vec<u8>),
    /// :normal has no more keys, and others do not count.
    End,
    /// Only the user is to type: inputsave().
    User,
    Nothing,
}
/// The keys of mappings, registers, and :normal that are still to be used.
pub trait KeysAhead {
    fn take(&self) -> Coming;
    /// Keys, as their first one and the others.
    fn split(&self, keys: &[u8]) -> (Vec<u8>, Vec<u8>);
    /// Leave those that are there for later, or end that.
    fn hold(&self, on: bool);
}

/// A file was not opened because the user said so. Nothing has to be said about it.
pub const REFUSED: &str = "The file was not opened";

/// The locked file that says that this editor has a file open.
pub(crate) struct Marker {
    file: File,
    path: PathBuf,
}

impl Drop for Marker {
    fn drop(&mut self) {
        remove_own(&self.file, &self.path);
    }
}

/// What comes after the prefix of the copies and before the process.
const KIND: &str = "open-";

/// The number that stands for a file, by whichever name it is opened.
fn number_of(name: &[u8]) -> Result<u64> {
    let whole = match Path::new(OsStr::from_bytes(name)).canonicalize() {
        Ok(path) => path.into_os_string().as_bytes().to_vec(),
        Err(_) => key(name)?,
    };
    let mut hasher = DefaultHasher::new();
    whole.hash(&mut hasher);
    Ok(hasher.finish())
}

/// The number and the process in the name of a marker.
fn parts(name: &OsStr) -> Option<(u64, u32)> {
    let rest = name.to_str()?.strip_prefix(PREFIX)?.strip_prefix(KIND)?;
    let (number, process) = rest.split_once('-')?;
    let number = u64::from_str_radix(number, 16).ok()?;
    Some((number, process.parse().ok()?))
}

pub(crate) fn is_alive(process: u32) -> bool {
    let sent = i32::try_from(process).map(|process| bu_sys::process::kill(process, 0));
    // The process of another user is there, though it takes no signal.
    let denied = |error: &std::io::Error| error.kind() == std::io::ErrorKind::PermissionDenied;
    sent.is_ok_and(|sent| sent.as_ref().err().is_none_or(denied))
}

/// Whether the editor that made a marker still has it. One that an editor left behind when it
/// was killed goes away.
fn is_held(path: &Path, process: u32) -> bool {
    let Ok(file) = opened(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let held = match file.try_lock_shared() {
        _ if !meta.is_file() => false,
        Ok(()) => false,
        Err(TryLockError::WouldBlock) => true,
        // This file system has no locks.
        Err(TryLockError::Error(_)) => is_alive(process),
    };
    if !held && meta.uid() == bu_sys::user_ids().0 && !is_alive(process) {
        remove_own(&file, path);
    }
    held
}

impl Editor {
    /// Whether another editor matters for the file that is edited.
    fn is_shared(&self, name: &[u8], readonly: bool, swapfile: bool) -> bool {
        self.options.ex && !self.options.script && !readonly && !name.is_empty() && swapfile
    }

    /// Say to other editors that this one has the file open.
    pub(crate) fn mark_open(&mut self) {
        let options = (self.options.readonly, self.flag("swapfile"));
        if self.recovery.marked == self.name || !self.is_shared(&self.name, options.0, options.1) {
            return;
        }
        self.recovery.marked.clone_from(&self.name);
        self.recovery.marker = None;
        let Ok(number) = number_of(&self.name) else {
            return;
        };
        let name = format!("{PREFIX}{KIND}{number:016x}-{}", std::process::id());
        let mut folders = self.recovery_folders(&self.name).into_iter();
        self.recovery.marker = folders.find_map(|dir| {
            let path = dir.join(&name);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o644);
            let marker = Marker {
                file: options.open(&path).ok()?,
                path,
            };
            match marker.file.try_lock() {
                Err(TryLockError::WouldBlock) => None,
                _ => Some(marker),
            }
        });
    }

    /// Take the markers away, because the program ends without its usual way out.
    pub fn unmark(&mut self) {
        self.recovery.marker = None;
        for other in &mut self.others {
            other.recovery.marker = None;
        }
    }

    /// Find out how to open a file whose text was read, but which is not edited yet: ask if
    /// another editor has it. Measured: Vim asks inside the command that opens the file. What
    /// comes after that goes on as if there had been no question, except that the keys of
    /// mappings and of :normal that were not typed yet are forgotten. After Quit the command
    /// has failed, and after Abort all that runs ends.
    pub(crate) fn answer_for(
        &mut self,
        name: &[u8],
        text: &[u8],
        options: &Local,
    ) -> Result<Answer> {
        let Some(asker) = self.asker.clone() else {
            return Ok(Answer::Edit);
        };
        let swapfile = options.flag("swapfile").unwrap_or(true);
        if !self.is_shared(name, options.is_readonly(), swapfile) {
            return Ok(Answer::Edit);
        }
        while let Some(opener) = self.opener(name, text) {
            if opener.running && self.value("shortmess").contains(&b'A') {
                // Vim's reference manual, shortmess: nobody wants to know of it.
                return Ok(Answer::Edit);
            }
            self.asked += 1;
            match asker.ask(name, &opener) {
                Answer::Delete => delete_copy(&opener)?,
                answer @ (Answer::Quit | Answer::Abort) => {
                    self.aborted |= answer == Answer::Abort;
                    return Err(REFUSED);
                }
                answer => return Ok(answer),
            }
        }
        Ok(Answer::Edit)
    }

    /// Whether another editor has the file open, or ended without saving what it did to it.
    fn opener(&self, name: &[u8], text: &[u8]) -> Option<Opener> {
        let number = number_of(name).ok()?;
        let own = std::process::id();
        let mut holders = Vec::new();
        for dir in self.recovery_folders(name) {
            for entry in fs::read_dir(dir).ok()?.flatten() {
                match parts(&entry.file_name()) {
                    Some((other, process)) if process != own => {
                        if is_held(&entry.path(), process) && other == number {
                            holders.push(process);
                        }
                    }
                    _ => {}
                }
            }
        }
        let target = key(name).ok()?;
        let mut copies: Vec<_> = self.records(name).collect();
        copies.retain(|copy| copy.name == target && copy.process.is_some_and(|p| p != own));
        if let Some(&process) = holders.first() {
            return Some(Opener {
                process,
                running: true,
                modified: copies.iter().any(|copy| copy.process == Some(process)),
                copy: None,
            });
        }
        let last = copies.into_iter().max_by_key(|copy| copy.time)?;
        let (process, path) = (last.process?, last.path.clone());
        let copy = last.text().ok()?.0.text;
        // A copy has a newline after each line.
        let newline: &[u8] = match text.last() {
            None | Some(b'\n') => b"",
            _ => b"\n",
        };
        let same = copy == [text, newline].concat();
        (!same).then_some(Opener {
            process,
            running: false,
            modified: true,
            copy: Some(path),
        })
    }
}

/// Delete the copy that a question was about. There can be older ones, with other edits, and
/// each has its own question.
fn delete_copy(opener: &Opener) -> Result<()> {
    match &opener.copy {
        Some(copy) => fs::remove_file(copy).map_err(|_| "Cannot delete the copy"),
        None => Err("Cannot delete the copy"),
    }
}
