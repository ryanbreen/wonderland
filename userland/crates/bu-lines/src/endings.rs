//! What can end a command line that is being typed. Vim's reference manual, cmdline.txt:
//! cmdline-completion.
use super::{
    commands::{self, after_address},
    maps, more, names, settings, Editor,
};
use std::{
    collections::BTreeSet, ffi::OsStr, fs, os::unix::ffi::OsStrExt, os::unix::fs::PermissionsExt,
};

/// One way to end the last word of a command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Ending {
    /// The whole word as it goes on the line.
    pub text: Vec<u8>,
    /// Its name in a list.
    pub name: Vec<u8>,
}

/// What the arguments of a command are.
enum Kind {
    Files,
    Folders,
    Buffers,
    Options,
    /// Another command.
    Command,
}

impl Kind {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "edit" | "ex" | "visual" | "view" | "next" | "read" | "write" | "update" | "wq"
            | "xit" | "exit" | "saveas" | "split" | "vsplit" | "sview" | "new" | "vnew"
            | "tabnew" | "tabedit" | "source" | "recover" | "args" | "badd" | "file" | "wnext" => {
                Self::Files
            }
            "cd" | "chdir" => Self::Folders,
            "buffer" | "sbuffer" | "bdelete" | "bwipeout" | "bunload" => Self::Buffers,
            "set" | "setlocal" | "setglobal" => Self::Options,
            "vertical" | "aboveleft" | "leftabove" | "belowright" | "rightbelow" | "topleft"
            | "botright" | "tab" | "windo" | "tabdo" | "bufdo" | "argdo" => Self::Command,
            _ => return None,
        })
    }
}

fn plain(name: impl Into<Vec<u8>>) -> Ending {
    let name = name.into();
    Ending {
        text: name.clone(),
        name,
    }
}

/// Where a mark is that no \ is in front of, from the end.
fn last(line: &[u8], mark: impl Fn(u8) -> bool) -> Option<usize> {
    let bare = |at: usize| line[..at].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 0;
    (0..line.len()).rev().find(|&at| mark(line[at]) && bare(at))
}

fn first(line: &[u8], mark: u8) -> Option<usize> {
    let mut at = 0;
    while at < line.len() && line[at] != mark {
        at += 1 + usize::from(line[at] == b'\\');
    }
    (at < line.len()).then_some(at)
}

/// The names of all commands that do something here.
fn command_names() -> BTreeSet<&'static str> {
    let mut all: BTreeSet<_> = commands::names().chain(more::names()).collect();
    all.extend(maps::NAMES);
    all
}

/// The command that a name or a short form of it stands for.
fn command_named(name: &[u8]) -> Option<&'static str> {
    commands::name_of(name).or_else(|| more::name_of(name))
}

impl Editor {
    /// Where the last word of a command line starts, and what it can be. None where words
    /// have no names, as in a pattern.
    pub fn endings(&self, line: &[u8]) -> Option<(usize, Vec<Ending>)> {
        let mut rest = line;
        loop {
            rest = after_address(rest)?;
            let from = line.len() - rest.len();
            if let Some(shell) = rest.strip_prefix(b"!") {
                return self.shell_endings(line, line.len() - shell.len());
            }
            let letters = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            let (name, args) = rest.split_at(letters);
            if args.is_empty() {
                let all = command_names().into_iter();
                let found = all.filter(|full| full.as_bytes().starts_with(name));
                return Some((from, found.map(plain).collect()));
            }
            let name = command_named(name)?;
            let args = args.strip_prefix(b"!").unwrap_or(args);
            let after = |at: usize| args.get(at + 1..).unwrap_or_default();
            if matches!(name, "global" | "vglobal") {
                let (&delim, fields) = args.trim_ascii_start().split_first()?;
                let end = first(fields, delim)?;
                rest = &fields[end + 1..];
                continue;
            }
            if name == "substitute" {
                rest = after(commands::separator(self, b's', args).ok()??);
                continue;
            }
            let kind = Kind::of(name);
            let words = args.trim_ascii_start();
            if matches!(name, "read" | "write") && words.starts_with(b"!") {
                return self.shell_endings(line, line.len() - words.len() + 1);
            }
            if let Some(Kind::Command) = kind {
                rest = words;
                continue;
            }
            if let Some(at) = first(args, b'|').filter(|_| name != "normal") {
                rest = after(at);
                continue;
            }
            let kind = kind?;
            // Measured: a quotation mark starts a comment.
            if first(args, b'"').is_some() {
                return None;
            }
            let words = words.strip_prefix(b">>").unwrap_or(words);
            let word =
                last(words, |b| b == b' ' || b == b'\t').map_or(words, |at| &words[at + 1..]);
            let found = match kind {
                Kind::Files => self.file_endings(word),
                Kind::Folders => {
                    let mut all = self.file_endings(word);
                    all.retain(|ending| ending.name.ends_with(b"/"));
                    all
                }
                Kind::Buffers => self.buffer_endings(word),
                Kind::Options => return Some(self.option_endings(line, word)),
                Kind::Command => return None,
            };
            return Some((line.len() - word.len(), found));
        }
    }

    /// The files whose names start with a word, or match it when it is a pattern.
    fn file_endings(&self, word: &[u8]) -> Vec<Ending> {
        let whole = |name: Vec<u8>| {
            let end = name.len() - usize::from(name.ends_with(b"/"));
            let start = name[..end].iter().rposition(|&b| b == b'/');
            Ending {
                text: Self::escaped(&name),
                name: name[start.map_or(0, |at| at + 1)..].to_vec(),
            }
        };
        let slash = word.iter().rposition(|&b| b == b'/');
        let (folder, start) = word.split_at(slash.map_or(0, |at| at + 1));
        let Ok(mut pattern) = self.pattern_of(word) else {
            return Vec::new();
        };
        if !pattern.wild.is_empty() {
            // More can come after the word.
            pattern.wild.push(pattern.text.len());
            pattern.text.push(b'*');
            return pattern.files().into_iter().map(whole).collect();
        }
        if last(start, |b| b"%#".contains(&b)).is_some() {
            return vec![whole(pattern.text)];
        }
        let named = last(folder, |b| b"%#".contains(&b)).is_some();
        let Ok(place) = self.pattern_of(folder) else {
            return Vec::new();
        };
        let start = &pattern.text[place.text.len().min(pattern.text.len())..];
        let folder = match named {
            true => Self::escaped(&place.text),
            false => folder.to_vec(),
        };
        let found = super::names_in(&place.text, start);
        let (last, mut found): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|name| names::is_last(name));
        found.extend(last);
        let ending = |name: Vec<u8>| Ending {
            text: [&folder[..], &Self::escaped(&name)].concat(),
            name,
        };
        found.into_iter().map(ending).collect()
    }

    /// The files of the list whose names have a word in them.
    fn buffer_endings(&self, word: &[u8]) -> Vec<Ending> {
        let names = self.listed().into_iter().filter_map(|n| self.name_of(n));
        let holds =
            |name: &[u8]| word.is_empty() || name.windows(word.len()).any(|part| part == word);
        let ending = |name: &[u8]| Ending {
            text: Self::escaped(name),
            name: name.to_vec(),
        };
        let found = names.filter(|name| !name.is_empty() && holds(name));
        found.map(ending).collect()
    }

    /// The names of options, or what one of them is set to.
    fn option_endings(&self, line: &[u8], word: &[u8]) -> (usize, Vec<Ending>) {
        if let Some(at) = word.iter().position(|b| b"=:".contains(b)) {
            let (name, typed) = (&word[..at], &word[at + 1..]);
            let name = name.strip_suffix(b"+").unwrap_or(name);
            let name = name.strip_suffix(b"-").unwrap_or(name);
            let name = name.strip_suffix(b"^").unwrap_or(name);
            let found = self.values_of(name).into_iter();
            let found = found.filter(|value| !value.is_empty() && value.starts_with(typed));
            return (line.len() - typed.len(), found.map(plain).collect());
        }
        let mut off = [&b"no"[..], b"inv"].into_iter();
        let off = off.find(|off| word.starts_with(off));
        let name = &word[off.map_or(0, <[u8]>::len)..];
        let mut found = settings::names(name, off.is_some());
        if off.is_none() && b"all".starts_with(name) {
            found.insert(0, "all");
        }
        let start = line.len() - name.len();
        (start, found.into_iter().map(plain).collect())
    }

    /// A command of the shell: a program at the start, and files after it.
    fn shell_endings(&self, line: &[u8], from: usize) -> Option<(usize, Vec<Ending>)> {
        let words = line[from..].trim_ascii_start();
        let at = last(words, |b| b" \t<>|;&".contains(&b)).map(|at| at + 1);
        let word = &words[at.unwrap_or(0)..];
        let start = line.len() - word.len();
        if at.is_some() {
            return Some((start, self.file_endings(word)));
        }
        if word.contains(&b'/') {
            let mut found = self.file_endings(word);
            found.retain(|ending| {
                let path = self.pattern_of(&ending.text).unwrap_or_default().text;
                ending.name.ends_with(b"/") || runs(&path)
            });
            return Some((start, found));
        }
        let mut found = Vec::new();
        for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let folder = folder.as_os_str().as_bytes();
            for name in super::names_in(folder, word) {
                let path = [folder, b"/", &name].concat();
                let ending = plain(name);
                if !ending.name.ends_with(b"/") && !found.contains(&ending) && runs(&path) {
                    found.push(ending);
                }
            }
        }
        Some((start, found))
    }
}

/// Whether a file is a program.
fn runs(path: &[u8]) -> bool {
    fs::metadata(OsStr::from_bytes(path)).is_ok_and(|about| about.permissions().mode() & 0o111 != 0)
}
