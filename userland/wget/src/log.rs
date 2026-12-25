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
/// Text of a server without anything that a terminal obeys.
pub(super) fn plain(text: &[u8]) -> String {
    String::from_utf8_lossy(&bu_quote::shown(text, true)).into_owned()
}
/// The same for a message, which has rows and columns of its own.
pub(super) fn harmless(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut left = text;
    while let Some(at) = left.find(|c: char| c.is_control() && !matches!(c, '\n' | '\t')) {
        let (before, rest) = left.split_at(at);
        out += before;
        let size = rest.chars().next().map_or(0, char::len_utf8);
        // The end of a row in what a server says.
        out += &match rest.starts_with("\r\n") {
            true => "\r".into(),
            false => plain(rest[..size].as_bytes()),
        };
        left = &rest[size..];
    }
    out + left
}

impl Options {
    /// Every message ends up here, and what a server has in it cannot move the
    /// cursor or rewrite the screen.
    pub fn always(&self, text: Arguments<'_>) {
        self.draw(&harmless(&text.to_string()))
    }
    /// The same for a bar, which rewrites its own row. A reader of the log that
    /// goes away ends the program, and a full disk under the log does not.
    pub fn draw(&self, text: &str) {
        if self.log.muted.get() {
            return;
        }
        let text = text.as_bytes();
        if let Some(mut copy) = self.log.copy.as_ref() {
            let _ = copy.write_all(text);
        }
        let result = match &self.log.file {
            Some(file) => (&*file).write_all(text),
            None => io::stderr().lock().write_all(text),
        };
        if result.is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe) {
            std::process::exit(1)
        }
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
    /// What -d adds, also to -q.
    pub fn trace(&self, text: Arguments<'_>) {
        if self.debug {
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
    /// Say that HTTP has no patterns for a URL that looks like one.
    pub fn patterns(&self, url: &Url) {
        let pattern = url.path().iter().any(|b| b"*[]".contains(b));
        if pattern && !self.no_glob && !url.scheme.is_ftp() {
            self.say(format_args!("Warning: wildcards not supported in HTTP.\n"));
        }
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
        if self.log_name.is_none() && self.background && !self.quiet {
            for index in 0u32.. {
                let name = match index {
                    0 => "wget-log".into(),
                    _ => format!("wget-log.{index}"),
                };
                // A link of that name does not get to say where the log goes.
                let file = OpenOptions::new().write(true).create_new(true).open(&name);
                match file {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        let reason = bu_inet::reason(&e);
                        return Err(io::Error::new(e.kind(), format!("{name}: {reason}")));
                    }
                    Ok(file) => self.log.file = Some(file),
                }
                self.log.chosen = Some(name.into());
                break;
            }
        }
        let Some((name, append)) = self.log_name.clone() else {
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
