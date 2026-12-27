//! The commands.
use crate::{list::Owners, words::split};
use bu_diag::file_error;
use bu_glob::Text;
use bu_sftp::{
    copy::{print, Copy, How},
    did, local,
    meter::Meter,
    paths, say, shown, stop, why, Result, Server,
};
use bu_ssh::sftp::{Attributes, Error, Extra, CREATES, READS, WRITES};
use std::{
    env, fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::Command,
};

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Fine,
    Failed,
    Quit,
}
pub struct Session {
    pub server: Server,
    /// The folder where the session began, and the one where it is.
    pub home: Vec<u8>,
    pub here: Vec<u8>,
    /// What the command line asks of each copy.
    pub how: How,
    pub meter: Meter,
    /// Whether what goes on is told.
    pub tells: bool,
    pub owners: Owners,
}
/// What a user can type.
pub const COMMANDS: [&str; 37] = [
    "bye", "cd", "chdir", "chgrp", "chmod", "chown", "copy", "cp", "df", "dir", "exit", "get",
    "help", "lcd", "lchdir", "lls", "lmkdir", "ln", "lpwd", "ls", "lumask", "mget", "mkdir",
    "mput", "progress", "put", "pwd", "quit", "reget", "rename", "reput", "rm", "rmdir", "symlink",
    "version", "!", "?",
];
/// The letters of each command, and how many paths it needs and can have.
fn shape(name: &str) -> Option<(&'static [u8], usize, usize)> {
    Some(match name {
        "bye" | "exit" | "quit" | "help" | "?" | "lpwd" | "progress" | "pwd" | "version" => {
            (b"", 0, 0)
        }
        "cd" | "chdir" | "lcd" | "lchdir" => (b"", 0, 1),
        "chgrp" | "chmod" | "chown" => (b"h", 2, 2),
        "copy" | "cp" | "rename" | "symlink" => (b"", 2, 2),
        "df" => (b"hi", 0, 1),
        "get" | "mget" | "put" | "mput" => (b"afpPrR", 1, 2),
        "reget" | "reput" => (b"fpPrR", 1, 2),
        "ln" => (b"s", 2, 2),
        // Debian's lists the first and leaves out the rest.
        "ls" | "dir" => (b"1afhlnrSt", 0, usize::MAX),
        "lumask" | "mkdir" | "lmkdir" | "rm" | "rmdir" => (b"", 1, 1),
        _ => return None,
    })
}
/// A number of the base 8 or 10, for a mode or an owner.
fn number(text: &[u8], base: u32) -> Option<u32> {
    let digits = std::str::from_utf8(text).ok()?;
    let fine = digits.bytes().all(|b| b.is_ascii_digit());
    fine.then(|| u32::from_str_radix(digits, base).ok())?
}
fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(bu_sys::os_str(bytes))
}

impl Session {
    /// Whether the server has an extension. If not, this is told.
    pub fn has(&self, extra: Extra) -> bool {
        let has = self.server.has(extra);
        if !has {
            let name = extra.name().0;
            say(&format!("Server does not support {name} extension"));
        }
        has
    }
    fn note(&self, line: &str) {
        if self.tells {
            print(line);
        }
    }
    fn at(&self, path: &Text) -> Vec<u8> {
        paths::join(&self.here, path.bytes())
    }

    /// Do what a line says.
    pub fn run(&mut self, line: &[u8]) -> Result<End> {
        stop::clear();
        // A blank at the end can be part of a name, with a \ in front.
        let line = line.trim_ascii_start();
        let end = |fine| Ok(if fine { End::Fine } else { End::Failed });
        if let Some(command) = line.strip_prefix(b"!") {
            return end(shell(command));
        }
        let Some(words) = split(line) else {
            say("Unterminated quoted argument");
            return Ok(End::Failed);
        };
        let Some((name, rest)) = words.split_first() else {
            return Ok(End::Fine);
        };
        let name = shown(name.bytes()).to_ascii_lowercase();
        if name == "lls" {
            let rest = &line[line.iter().take_while(|b| !b.is_ascii_whitespace()).count()..];
            return end(shell(&[b"ls", rest].concat()));
        }
        let Some((letters, least, most)) = shape(&name) else {
            say("Invalid command.");
            return Ok(End::Failed);
        };
        // Options come first, and -- ends them. A quoted - begins a name.
        let mut chosen = Vec::new();
        let mut rest = rest.iter().peekable();
        while let Some(word) = rest
            .next_if(|word| word.bytes().len() > 1 && word.bytes()[0] == b'-' && !word.is_quoted(0))
        {
            if word.bytes() == b"--" {
                break;
            }
            for letter in &word.bytes()[1..] {
                if !letters.contains(letter) {
                    say(&format!("{name}: Invalid flag -{}", shown(&[*letter])));
                    return Ok(End::Failed);
                }
                chosen.push(*letter);
            }
        }
        let words: Vec<&Text> = rest.collect();
        if words.len() < least {
            say(&match (&name[..], least) {
                ("chgrp" | "chmod" | "chown" | "lumask", _) => {
                    format!("You must supply a numeric argument to the {name} command.")
                }
                (_, 2) => format!("You must specify two paths after a {name} command."),
                ("get" | "mget" | "put" | "mput" | "reget" | "reput", _) => {
                    format!("You must specify at least one path after a {name} command.")
                }
                _ => format!("You must specify a path after a {name} command."),
            });
            return Ok(End::Failed);
        }
        if words.len() > most {
            say(&format!("Too many arguments for the {name} command."));
            return Ok(End::Failed);
        }
        let has = |letter| chosen.contains(&letter);
        end(match (&name[..], &words[..]) {
            ("bye" | "exit" | "quit", _) => return Ok(End::Quit),
            ("help" | "?", _) => {
                print(include_str!("commands.txt").trim_end());
                true
            }
            ("version", _) => {
                print(&format!("SFTP protocol version {}", self.server.version));
                true
            }
            ("progress", _) => {
                self.meter.on = !self.meter.on;
                let now = if self.meter.on { "enabled" } else { "disabled" };
                print(&format!("Progress meter {now}"));
                true
            }
            ("pwd", _) => {
                print(&format!("Remote working directory: {}", shown(&self.here)));
                true
            }
            ("lpwd", _) => match env::current_dir() {
                Ok(here) => {
                    print(&format!("Local working directory: {}", local(&here)));
                    true
                }
                Err(error) => {
                    let why = file_error(&error);
                    say(&format!("Couldn't get local cwd: {why}"));
                    false
                }
            },
            ("cd" | "chdir", words) => self.enter(words.first().copied())?,
            ("lcd" | "lchdir", words) => enter(words.first().copied()),
            ("ls" | "dir", words) => self.list(&chosen, words.first().copied())?,
            ("df", words) => self.space(&chosen, words.first().copied())?,
            ("get" | "mget" | "reget" | "put" | "mput" | "reput", [from, to @ ..]) => {
                let how = How {
                    recurses: self.how.recurses || has(b'r') || has(b'R'),
                    keeps: self.how.keeps || has(b'p') || has(b'P'),
                    resumes: self.how.resumes || has(b'a') || name.starts_with("re"),
                    syncs: self.how.syncs || has(b'f'),
                    ..self.how
                };
                match name.ends_with("get") {
                    true => self.get(from, to.first().map(|to| to.bytes()), how)?,
                    false => self.put(from, to.first().map(|to| to.bytes()), how)?,
                }
            }
            ("mkdir", [name]) => {
                let path = self.at(name);
                let done = self.server.make_dir(&path, 0o777);
                did(done, || format!("remote mkdir \"{}\"", shown(&path)))?.is_some()
            }
            ("rmdir", [name]) => {
                let path = self.at(name);
                let done = self.server.remove_dir(&path);
                did(done, || format!("remote rmdir \"{}\"", shown(&path)))?.is_some()
            }
            ("rm", [pattern]) => self.each(pattern, |this, path| {
                this.note(&format!("Removing {}", shown(path)));
                let done = this.server.remove(path);
                Ok(did(done, || format!("remote delete {}", shown(path)))?.is_some())
            })?,
            ("rename", [old, new]) => {
                let (old, new) = (self.at(old), self.at(new));
                let done = match self.server.has(Extra::Replace) {
                    true => self.server.replace(&old, &new),
                    false => self.server.rename(&old, &new),
                };
                let what = || format!("remote rename \"{}\" to \"{}\"", shown(&old), shown(&new));
                did(done, what)?.is_some()
            }
            ("ln" | "symlink", [old, new]) if name == "symlink" || has(b's') => {
                let new = self.at(new);
                // The target counts from the folder of the link.
                let done = self.server.link(old.bytes(), &new);
                let old = shown(old.bytes());
                let what = || format!("remote symlink file \"{old}\" to \"{}\"", shown(&new));
                did(done, what)?.is_some()
            }
            ("ln", [old, new]) => {
                let (old, new) = (self.at(old), self.at(new));
                if !self.has(Extra::Hardlink) {
                    return Ok(End::Failed);
                }
                let done = self.server.hard_link(&old, &new);
                let what = || format!("remote link \"{}\" to \"{}\"", shown(&old), shown(&new));
                did(done, what)?.is_some()
            }
            ("copy" | "cp", [old, new]) => self.copy(old, new)?,
            ("lmkdir", [name]) => {
                let own = path(name.bytes());
                match fs::DirBuilder::new().mode(0o777).create(&own) {
                    Ok(()) => true,
                    Err(error) => {
                        let (own, why) = (local(&own), file_error(&error));
                        say(&format!("Couldn't create local directory \"{own}\": {why}"));
                        false
                    }
                }
            }
            ("lumask", [mask]) => match number(mask.bytes(), 8).filter(|mask| *mask <= 0o777) {
                Some(mask) => {
                    bu_sys::replace_umask(mask);
                    print(&format!("Local umask: {mask:03o}"));
                    true
                }
                None => {
                    say("You must supply a numeric argument to the lumask command.");
                    false
                }
            },
            ("chgrp" | "chmod" | "chown", [value, pattern]) => {
                self.change(&name, value, pattern, has(b'h'))?
            }
            _ => false,
        })
    }

    /// Do something with each file that a pattern names. A name that no file has goes to the
    /// server too, which says why.
    fn each(
        &mut self,
        pattern: &Text,
        mut act: impl FnMut(&mut Self, &[u8]) -> Result<bool>,
    ) -> Result<bool> {
        let (mut found, mut fine) = paths::chosen(&mut self.server, &self.here, pattern)?;
        if fine && found.is_empty() {
            found.push(self.at(pattern));
        }
        for path in found {
            if stop::interrupted() {
                return Ok(false);
            }
            fine &= act(self, &path)?;
        }
        Ok(fine)
    }
    fn change(&mut self, name: &str, value: &Text, pattern: &Text, link: bool) -> Result<bool> {
        let base = if name == "chmod" { 8 } else { 10 };
        let value = number(value.bytes(), base).filter(|value| base == 10 || *value <= 0o7777);
        let Some(value) = value else {
            say(&format!(
                "You must supply a numeric argument to the {name} command."
            ));
            return Ok(false);
        };
        if link && !self.has(Extra::Setlink) {
            return Ok(false);
        }
        self.each(pattern, |this, path| {
            let mut set = Attributes::default();
            let what = if name == "chmod" {
                set.mode = Some(value);
                "mode"
            } else {
                // Both owners go out together.
                let known = this.server.stat(path, !link);
                let what = || format!("remote stat \"{}\"", shown(path));
                let Some(known) = did(known, what)? else {
                    return Ok(false);
                };
                let Some((user, group)) = known.owner else {
                    say(&format!(
                        "Can't get current ownership of remote file \"{}\"",
                        shown(path)
                    ));
                    return Ok(false);
                };
                let user_changes = name == "chown";
                set.owner = Some(match user_changes {
                    true => (value, group),
                    false => (user, value),
                });
                if user_changes {
                    "owner"
                } else {
                    "group"
                }
            };
            this.note(&format!("Changing {what} on {}", shown(path)));
            let done = match link {
                true => this.server.set_link(path, &set),
                false => this.server.set(path, &set),
            };
            Ok(did(done, || format!("remote setstat \"{}\"", shown(path)))?.is_some())
        })
    }
    /// Go to another folder of the server.
    pub fn enter(&mut self, to: Option<&Text>) -> Result<bool> {
        let Some(to) = to else {
            self.here = self.home.clone();
            return Ok(true);
        };
        let path = self.at(to);
        let real = self.server.real(&path);
        let Some(real) = did(real, || format!("realpath {}", shown(&path)))? else {
            return Ok(false);
        };
        let known = did(self.server.stat(&real, true), || "stat remote".to_owned())?;
        let Some(known) = known else {
            return Ok(false);
        };
        if !known.is_dir() {
            let real = shown(&real);
            say(&format!(
                "Can't change directory: \"{real}\" is not a directory"
            ));
            return Ok(false);
        }
        self.here = real;
        Ok(true)
    }
    fn copy(&mut self, old: &Text, new: &Text) -> Result<bool> {
        if !self.has(Extra::Copy) {
            return Ok(false);
        }
        let (old, new) = (self.at(old), self.at(new));
        let known = did(self.server.stat(&old, true), || "stat remote".to_owned())?;
        let Some(known) = known else {
            return Ok(false);
        };
        if known.mode.is_some_and(|mode| mode & 0o170000 != 0o100000) {
            say(&format!("Cannot copy non-regular file \"{}\"", shown(&old)));
            return Ok(false);
        }
        let from = self.server.open(&old, READS, None);
        let what = || format!("remote open \"{}\"", shown(&old));
        let Some(from) = did(from, what)? else {
            return Ok(false);
        };
        let mode = known.mode.map(|mode| mode & 0o777);
        // It can be the same file, which stays whole when only the rest of it is cut off.
        let to = self.server.open(&new, WRITES | CREATES, mode);
        let what = || format!("remote open \"{}\"", shown(&new));
        let Some(to) = did(to, what)? else {
            did(self.server.close(from), || "close remote".to_owned())?;
            return Ok(false);
        };
        let mut done = self.server.copy(&from, &to);
        if done.is_ok() {
            done = self.server.known(&from, &old).and_then(|(known, _)| {
                let size = Attributes {
                    size: Some(known.size.ok_or(Error::Status(8))?),
                    ..Attributes::default()
                };
                self.server.set_open(&to, &size)
            });
        }
        let what = || format!("remote copy \"{}\" to \"{}\"", shown(&old), shown(&new));
        let mut fine = did(done, what)?.is_some();
        for handle in [from, to] {
            let closed = self.server.close(handle);
            fine &= did(closed, || "close remote".to_owned())?.is_some();
        }
        Ok(fine)
    }

    /// Copy what a pattern names to this computer.
    pub fn get(&mut self, from: &Text, to: Option<&[u8]>, how: How) -> Result<bool> {
        let (found, mut fine) = paths::chosen(&mut self.server, &self.here, from)?;
        if found.is_empty() {
            if fine {
                say(&format!("File \"{}\" not found.", shown(&self.at(from))));
            }
            return Ok(false);
        }
        let to = to.map(path);
        let folder = to.as_deref().is_some_and(Path::is_dir);
        if let (Some(to), true) = (&to, found.len() > 1 && !folder) {
            let to = local(to);
            say(&format!(
                "Multiple source paths, but destination \"{to}\" is not a directory"
            ));
            return Ok(false);
        }
        for from in found {
            if stop::interrupted() {
                return Ok(false);
            }
            let name = paths::inner(&from);
            let own = match (&to, name) {
                (Some(to), Some(name)) if folder => to.join(path(name)),
                (Some(to), _) => to.clone(),
                (None, name) => path(name.unwrap_or(b".")),
            };
            let is_folder = paths::is_folder(&mut self.server, &from)?;
            let what = if how.resumes { "Resuming" } else { "Fetching" };
            let slash = if is_folder { "/" } else { "" };
            self.note(&format!(
                "{what} {}{slash} to {}",
                shown(&from),
                local(&own)
            ));
            let mut copy = Copy {
                how,
                meter: &mut self.meter,
            };
            fine &= match is_folder && how.recurses {
                true => copy.get_tree(&mut self.server, &from, &own, 0)?,
                false => copy.get(&mut self.server, &from, &own, None)?,
            };
        }
        Ok(fine)
    }
    /// Copy what a pattern names to the server.
    fn put(&mut self, from: &Text, to: Option<&[u8]>, how: How) -> Result<bool> {
        let found = paths::here(from);
        if found.is_empty() {
            say(&format!(
                "stat {}: No such file or directory",
                shown(from.bytes())
            ));
            return Ok(false);
        }
        if how.syncs && !self.server.has(Extra::Sync) {
            say("the server cannot put files on its disk at once: -f does nothing");
        }
        let to = to.map(|to| paths::join(&self.here, to));
        let folder = match &to {
            Some(to) => paths::is_folder(&mut self.server, to)?,
            None => false,
        };
        if let (Some(to), true) = (&to, found.len() > 1 && !folder) {
            say(&format!(
                "Multiple paths match, but destination \"{}\" is not a directory",
                shown(to)
            ));
            return Ok(false);
        }
        let mut fine = true;
        for own in found {
            if stop::interrupted() {
                return Ok(false);
            }
            let name = paths::inner(own.as_os_str().as_bytes());
            let to = match (&to, name) {
                (Some(to), Some(name)) if folder => paths::join(to, name),
                (Some(to), _) => to.clone(),
                (None, Some(name)) => paths::join(&self.here, name),
                (None, None) => self.here.clone(),
            };
            let what = match how.resumes {
                true => "Resuming upload of",
                false => "Uploading",
            };
            let is_folder = own.is_dir();
            let slash = if is_folder { "/" } else { "" };
            self.note(&format!("{what} {}{slash} to {}", local(&own), shown(&to)));
            let mut copy = Copy {
                how,
                meter: &mut self.meter,
            };
            fine &= match is_folder && how.recurses {
                true => copy.put_tree(&mut self.server, &own, &to, 0)?,
                false => copy.put(&mut self.server, &own, &to)?,
            };
        }
        Ok(fine)
    }
    /// The folder or the file that the address on the command line names. The status of a copy
    /// is the end of the program.
    pub fn begin(&mut self, path: &[u8], to: Option<&[u8]>) -> Result<Option<bool>> {
        // Nothing in it is a pattern if it is a name.
        let mut plain = Text::default();
        plain.add(path, true);
        let whole = self.at(&plain);
        if to.is_none() && paths::is_folder(&mut self.server, &whole)? {
            self.note(&format!("Changing to: {}", shown(&whole)));
            return match self.enter(Some(&plain))? {
                true => Ok(None),
                false => Ok(Some(false)),
            };
        }
        Ok(Some(self.get(&Text::pattern(path), to, self.how)?))
    }
}
/// Go to another folder of this computer.
fn enter(to: Option<&Text>) -> bool {
    let to = match to {
        Some(to) => path(to.bytes()),
        None => match env::var_os("HOME") {
            Some(home) => home.into(),
            None => {
                say("HOME has no value");
                return false;
            }
        },
    };
    match env::set_current_dir(&to) {
        Ok(()) => true,
        Err(error) => {
            let (to, why) = (local(&to), file_error(&error));
            say(&format!(
                "Couldn't change local directory to \"{to}\": {why}"
            ));
            false
        }
    }
}
/// Run a command here, or a shell for an empty one.
fn shell(command: &[u8]) -> bool {
    let shell = env::var_os("SHELL").filter(|shell| !shell.is_empty());
    let mut run = Command::new(shell.unwrap_or_else(|| "/bin/sh".into()));
    if !command.trim_ascii().is_empty() {
        run.arg("-c").arg(bu_sys::os_str(command));
    }
    let _ = io::stdout().flush();
    match run.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            say(&match status.code() {
                Some(code) => format!("Shell exited with status {code}"),
                None => "Shell exited abnormally".to_owned(),
            });
            false
        }
        Err(error) => {
            let shell = local(Path::new(run.get_program()));
            say(&format!("{shell}: {}", file_error(&error)));
            false
        }
    }
}
impl Session {
    /// The folder where the session begins.
    pub fn new(mut server: Server, how: How, meter: Meter, tells: bool) -> Result<Option<Self>> {
        let home = match server.real(b".") {
            Ok(home) => home,
            Err(error) => {
                say(&format!("Need cwd: {}", why(error)?));
                return Ok(None);
            }
        };
        Ok(Some(Self {
            server,
            here: home.clone(),
            home,
            how,
            meter,
            tells,
            owners: Owners::default(),
        }))
    }
}
