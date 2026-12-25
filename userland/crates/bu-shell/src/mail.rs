//! The look for new mail before a prompt of bash, which bash(1) describes
//! with `MAILCHECK`, `MAIL`, and `MAILPATH`.
use crate::{ast::Bytes, shell::Shell, toggles::Toggle};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Time(i64, i64);

/// A mail file at the last look.
#[derive(Clone, Copy)]
struct Seen {
    changed: Time,
    read: Time,
    size: u64,
}

impl Seen {
    fn now(name: &[u8]) -> Self {
        let file = fs::metadata(OsStr::from_bytes(name)).ok();
        let file = file.filter(|file| !file.is_dir());
        file.map_or(
            Self {
                changed: Time(0, 0),
                read: Time(0, 0),
                size: 0,
            },
            |file| Self {
                changed: Time(file.mtime(), file.mtime_nsec()),
                read: Time(file.atime(), file.atime_nsec()),
                size: file.len(),
            },
        )
    }

    /// Whole seconds count, so that a new file is not mail that waits.
    fn is_unread(&self) -> bool {
        self.size > 0 && self.changed.0 > self.read.0
    }
}

#[derive(Default)]
pub struct Mail {
    last: Option<Instant>,
    files: HashMap<Bytes, Seen>,
}

impl Shell {
    /// Tell the user about new mail, if the last look was long enough ago.
    pub fn check_mail(&mut self) {
        let wait = self.value(b"MAILCHECK").unwrap_or_default();
        let wait = std::str::from_utf8(&wait).ok();
        let Some(wait) = wait.and_then(|wait| wait.parse::<u64>().ok()) else {
            return;
        };
        let last = self.mail.last;
        if last.is_some_and(|last| last.elapsed().as_secs() < wait) {
            return;
        }
        self.mail.last = Some(Instant::now());
        let files = match self.value(b"MAILPATH") {
            Some(list) => list.split(|&b| b == b':').map(<[u8]>::to_vec).collect(),
            None => Vec::from_iter(self.value(b"MAIL")),
        };
        for file in files {
            let mut parts = file.splitn(2, |&b| b == b'?');
            let name = parts.next().unwrap_or_default().to_vec();
            let message = parts.next().map(<[u8]>::to_vec);
            if name.is_empty() {
                continue;
            }
            let name = match self.value(b"PWD") {
                Some(here) if !name.starts_with(b"/") => [&here[..], b"/", &name].concat(),
                _ => name,
            };
            let now = Seen::now(&name);
            // The first look only learns how the file is.
            let Some(before) = self.mail.files.insert(name.clone(), now) else {
                continue;
            };
            if now.size == 0 {
                continue;
            }
            if now.changed > before.changed && !before.is_unread() {
                let text = match message {
                    Some(message) => self.mail_message(message, &name),
                    None => [b"You have new mail in ", &name[..]].concat(),
                };
                self.error_text(&[&text[..], b"\n"].concat());
            } else if self.toggles.is(Toggle::MailWarn) && now.read > before.read {
                let text = [b"The mail in ", &name[..], b" has been read\n"].concat();
                self.error_text(&text);
            }
        }
    }

    /// The user's own message, where `$_` is the name of the file.
    fn mail_message(&mut self, message: Bytes, name: &[u8]) -> Bytes {
        let word = std::mem::replace(&mut self.last_word, name.to_vec());
        let text = self.expand_prompt(message.clone());
        self.last_word = word;
        text.unwrap_or(message)
    }
}
