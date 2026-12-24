//! Where messages go, and which of them -q and -nv leave.
use super::*;
use std::{cell::Cell, fmt::Arguments, os::fd::AsFd};

/// The file of -o or -a, or standard error.
#[derive(Default)]
pub(super) struct Log {
    file: Option<File>,
    chosen: Option<OsString>,
    /// Nothing is said, for requests that the original does not make.
    muted: Cell<bool>,
    /// What the messages say, for an archive.
    pub copy: Option<File>,
}
impl Log {
    pub fn mute(&self, on: bool) {
        self.muted.set(on);
    }
    /// The columns of the terminal that the messages go to.
    pub fn columns(&self) -> Option<u16> {
        let columns = match &self.file {
            Some(file) => bu_sys::terminal_columns(file.as_fd()),
            None => bu_sys::terminal_columns(io::stderr().as_fd()),
        };
        columns.map(|n| if n == 0 { 80 } else { n })
    }
}
impl Options {
    /// Every message ends up here. No one is left to tell if it fails.
    pub fn always(&self, text: Arguments<'_>) {
        if self.log.muted.get() {
            return;
        }
        let text = text.to_string();
        let text = text.as_bytes();
        if let Some(mut copy) = self.log.copy.as_ref() {
            let _ = copy.write_all(text);
        }
        let _ = match &self.log.file {
            Some(file) => (&*file).write_all(text),
            None => io::stderr().lock().write_all(text),
        };
    }
    /// What only a run without -q and -nv says.
    pub fn say(&self, text: Arguments<'_>) {
        if !self.quiet && !self.terse {
            self.always(text)
        }
    }
    /// What only -q hides.
    pub fn note(&self, text: Arguments<'_>) {
        if !self.quiet {
            self.always(text)
        }
    }
    /// What -nv says in place of the rest.
    pub fn brief(&self, text: Arguments<'_>) {
        if !self.quiet && self.terse {
            self.always(text)
        }
    }
    pub fn columns(&self) -> Option<u16> {
        self.log.columns()
    }
    /// The first line about a request.
    pub fn head(&self, url: &Url, tries: u64) {
        let turn = match tries {
            0 | 1 => String::new(),
            _ => format!("(try:{tries:2})  "),
        };
        self.say(format_args!("--{}--  {turn}{}\n", clock(), show(url)));
    }
    /// The file that -b takes for the log on its own.
    pub fn chosen(&self) -> Option<&OsStr> {
        self.log.chosen.as_deref()
    }
    /// Open the file that -o or -a names, or `wget-log` for -b.
    pub fn open_log(&mut self) -> Result<()> {
        let mut given = self.log_name.clone();
        if given.is_none() && self.background && !self.quiet {
            let taken = |index: u32| match index {
                0 => OsString::from("wget-log"),
                _ => format!("wget-log.{index}").into(),
            };
            let free = (0..).map(taken).find(|name| !Path::new(name).exists());
            given = free.map(|name| (name, false));
            self.log.chosen = given.clone().map(|given| given.0);
        }
        let Some((name, append)) = given else {
            return Ok(());
        };
        self.log.file = Some(if name == "-" {
            io::stdout().as_fd().try_clone_to_owned()?.into()
        } else {
            OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&name)
                .map_err(|e| {
                    let reason = bu_inet::reason(&e);
                    io::Error::new(e.kind(), format!("{}: {reason}", name.to_string_lossy()))
                })?
        });
        Ok(())
    }
}
