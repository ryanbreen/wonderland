//! The sudoers(5) policy that sudo decides by and visudo checks: user, group,
//! and host lists, runas lists, command lists, aliases, Defaults, and include
//! directives. Written from the manual, and from runs of Debian's sudo. Names,
//! paths, and arguments are bytes throughout.
//!
//! A mistake costs the policy the line, or the setting, that has it, and the
//! rest goes on. The exception is a mistake that could lift a restriction: it
//! refuses the whole policy, and so does a setting that restricts someone and
//! that nothing here carries out. So nobody gets more than the author wrote.
#![forbid(unsafe_code)]
mod alias;
mod date;
mod defaults;
pub mod editor;
mod load;
mod parse;
pub mod root;
mod rules;

pub use date::shown as date;
pub use defaults::{
    descriptor, escaped, listed, prompt, seconds, written, Ceiling, Defaults, Descriptor, Entry, Lecture,
    Listing, Remember, Scope, Setting,
};
pub use editor::Editor;
pub use bu_sys::accounts::services;
pub use load::{installed, load, trusted, whole, File, POLICY};
pub use rules::{
    Alias, Args, Command, Digest, Expression, Grant, Host, Item, Options, Person, Policy, Roots,
    Runas, Site, Spec, Tag, Tags, Task, What, Who, Wish,
};

use std::{fmt, path::PathBuf};

/// What a mistake does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It refuses the policy, because going on could lift a restriction.
    Stop,
    /// sudo says so and goes on without the line or the setting.
    Broken,
    /// The same for a setting that sudoers(5) does not have, which
    /// `ignore_unknown_defaults` keeps quiet.
    Unknown,
    /// Nothing is wrong, but this does not carry it out.
    Lacking,
}

/// What is wrong with a policy, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub file: PathBuf,
    /// The line and the column, both from 1, unless the whole file is at fault.
    pub at: Option<(usize, usize)>,
    /// For a whole file, this starts with the punctuation behind the name.
    pub why: String,
}

impl Error {
    /// `FILE:LINE:COLUMN: WHY` or `FILE WHY`, with the file name's own bytes.
    pub fn bytes(&self) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        let mut text = self.file.as_os_str().as_bytes().to_vec();
        if let Some((line, column)) = self.at {
            text.extend(format!(":{line}:{column}: ").bytes());
        }
        text.extend(self.why.bytes());
        text
    }

    /// Whether the message comes with the line and a mark. That is so for all but
    /// the values of settings.
    fn marked(&self) -> bool {
        let others = [
            "invalid timeout",
            "invalid not",
            "values for \"CWD\"",
            "values for \"CHROOT\"",
            "empty netgroup",
            "unterminated",
            "command too long",
        ];
        self.why.starts_with("syntax error") || others.iter().any(|own| self.why.starts_with(own))
    }

    /// The same as sudo and visudo print it. A syntax error shows its line,
    /// with a mark below the wrong word. Without a place in a file, the
    /// program's own name has to come first.
    pub fn explain(&self, files: &[File]) -> Vec<u8> {
        if self.why == "too many levels of includes" {
            return [
                self.file.as_os_str().as_encoded_bytes(),
                b": ",
                self.why.as_bytes(),
            ]
            .concat();
        }
        let (Some((row, mut column)), true) = (self.at, self.marked()) else {
            let unread = self.at.is_none() && self.why.starts_with(": ");
            let open: &[u8] = if unread { b"unable to open " } else { b"" };
            return [open, &self.bytes()].concat();
        };
        let text = files.iter().find(|f| f.path == self.file);
        let line = text
            .and_then(|f| f.text.split(|&b| b == b'\n').nth(row - 1))
            .unwrap_or_default();
        let quote = self.why.ends_with("unclosed quote");
        if quote || self.why.ends_with("unknown directive") {
            column = line.len() + 1;
        }
        let word = line
            .get(column - 1..)
            .unwrap_or_default()
            .iter()
            .take_while(|b| !b.is_ascii_whitespace() && !b",=:()!\"#".contains(b))
            .count();
        let why = if word > 0 && self.why.ends_with("path or ALL was expected") {
            "expected a fully-qualified path name"
        } else if quote {
            "unexpected line break in string"
        } else if self.why.starts_with("syntax error") {
            "syntax error"
        } else {
            &self.why
        };
        // A backslash is a word of its own.
        let word = if line.get(column - 1) == Some(&b'\\') && why == "syntax error" {
            1
        } else {
            word
        };
        let mut shown = self.file.as_os_str().as_encoded_bytes().to_vec();
        shown.extend(format!(":{row}:{column}: {why}\n").bytes());
        shown.extend(line);
        let mark = "~".repeat(word.max(1) - 1);
        shown.extend(format!("\n{}^{mark}", " ".repeat(column - 1)).bytes());
        shown
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.bytes()))
    }
}
