//! The sudoers(5) policy that sudo decides by and visudo checks: user, group,
//! and host lists, runas lists, command lists, aliases, some Defaults, and
//! include directives. Written from the manual. Names, paths, and arguments
//! are bytes throughout.
//!
//! Whatever this does not implement is an error that names it, and one error
//! refuses the whole policy. So a rule does not mean less, or more, than its
//! author reads in it.
#![forbid(unsafe_code)]
mod alias;
mod defaults;
pub mod editor;
mod load;
mod parse;
mod rules;

pub use defaults::{
    descriptor, listed, Defaults, Entry, Lecture, Listing, Remember, Scope, Setting,
};
pub use editor::Editor;
pub use load::{bounded, installed, load, trusted, File, POLICY};
pub use rules::{
    Alias, Args, Command, Grant, Host, Item, Person, Policy, Runas, Spec, Tag, Tags, Task, What,
    Who, Wish,
};

use std::{fmt, path::PathBuf};

/// What is wrong with a policy, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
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
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.bytes()))
    }
}
