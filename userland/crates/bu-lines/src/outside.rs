//! What other programs do to the files that are open: Vim's reference manual, timestamp and
//! autoread. Vim looks after each shell command, at a file that is entered, and for :checktime.
use super::{
    buffers::{Leaving, Other},
    files::Disk,
    format::Forced,
    seen,
    value::Value,
    Editor, Result, WRITE,
};
use std::{ffi::OsStr, fs, io::Write, os::unix::ffi::OsStrExt, os::unix::fs::MetadataExt};

/// What the user knows of the file of a text, where that is not what the text was read from.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Known {
    /// What the last question was about.
    disk: Option<Disk>,
    /// Who could do what with it when it was read, written, or looked at.
    mode: Option<u32>,
}

impl Known {
    /// What is known of a file that was read or written just now.
    pub(crate) fn of(name: &[u8]) -> Self {
        let mode = mode_of(name);
        Self { disk: None, mode }
    }
}

/// What another program did to a file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Gone,
    /// It is there, and was not when the text was read.
    New,
    Mode,
    /// It has other text. Whether the text that is here was changed too.
    Text(bool),
}

const KEYS: &str = "[O]K, (L)oad File, Load File (a)nd Options: ";

fn mode_of(name: &[u8]) -> Option<u32> {
    fs::metadata(OsStr::from_bytes(name))
        .ok()
        .map(|data| data.mode())
}

impl Editor {
    /// Other programs run next, which can change the files that are open.
    pub fn expect_changes(&mut self) {
        if let Some(asker) = &self.asker {
            asker.lend();
        }
        self.unsure = self.ask;
    }

    /// Whether something happened that can have changed files, since they were looked at.
    pub fn is_unsure(&self) -> bool {
        self.unsure
    }

    /// Look at the files that a window shows, and ask what to do about each that is another one
    /// now. `only` has the numbers of those that count.
    pub(crate) fn look_at_files(&mut self, only: Option<usize>, out: &mut dyn Write) -> Result<()> {
        self.unsure = false;
        if self.aside.is_some() {
            return Ok(());
        }
        // Measured: a file that no window shows has its turn when it is entered.
        let shown = |other: &&Other| self.elsewhere.contains(&other.number);
        let others = self.others.iter().filter(shown);
        let mut numbers: Vec<_> = others.map(|other| other.number).collect();
        numbers.push(self.number);
        numbers.sort_unstable();
        numbers.retain(|number| only.is_none_or(|only| only == *number));
        for number in numbers {
            let mut look = |editor: &mut Self| editor.look_at_file(out);
            match number == self.number {
                true => look(self)?,
                false => {
                    let went = self.went;
                    let result = self.within(number, look);
                    self.went = went;
                    result.unwrap_or(Ok(()))?;
                }
            }
        }
        Ok(())
    }

    /// The same for a screen, after a command.
    pub fn look_around(&mut self, out: &mut dyn Write) -> Result<()> {
        self.look_at_files(None, out)
    }

    fn change_of_file(&mut self) -> Option<Change> {
        if !self.value("buftype").is_empty() {
            return None;
        }
        let before = self.known.disk.unwrap_or(self.disk);
        let mode = self.known.mode;
        if !matches!(before, Disk::File(..) | Disk::Missing) {
            return None;
        }
        let now = Disk::now(&self.name);
        if now == before {
            let now = mode_of(&self.name);
            self.known.mode = now;
            return (mode.is_some() && mode != now).then_some(Change::Mode);
        }
        match now {
            Disk::Missing => {
                // Without a file there is no mode that could be another one.
                (self.known.disk, self.known.mode) = (Some(now), None);
                return Some(Change::Gone);
            }
            Disk::File(..) if before == Disk::Missing && self.known.disk.is_none() => {
                self.known.disk = Some(now);
                return Some(Change::New);
            }
            Disk::File(..) => {}
            _ => return None,
        }
        let edited = self.buffer.modified();
        if !edited {
            // Measured: a file that was only touched, or written with the same text, is the one
            // that it was.
            let len = self.buffer.len();
            let own = self.in_form(self.buffer.form, self.buffer.range(1, len), true);
            let data = fs::read(OsStr::from_bytes(&self.name));
            if data.is_ok_and(|data| own.is_ok_and(|own| own == data)) {
                (self.disk, self.known) = (now, Known::of(&self.name));
                return None;
            }
        }
        self.known = Known {
            disk: Some(now),
            mode: mode_of(&self.name),
        };
        Some(Change::Text(edited))
    }

    fn look_at_file(&mut self, out: &mut dyn Write) -> Result<()> {
        match self.silent() {
            true => self.unseen(Self::tell_of_file),
            false => self.tell_of_file(out),
        }
    }

    fn tell_of_file(&mut self, out: &mut dyn Write) -> Result<()> {
        let Some(change) = self.change_of_file() else {
            return Ok(());
        };
        let name = Self::quoted(&self.name.clone());
        let (code, text) = match change {
            Change::Gone => {
                let text = format!("E211: File {name} no longer available");
                self.messages.push(text.clone().into_bytes());
                return writeln!(out, "{text}").map_err(|_| WRITE);
            }
            Change::Text(false) if self.flag("autoread") => {
                return self.read_again(true, Some(out));
            }
            Change::Text(false) => {
                let text = format!("File {name} has changed since editing started");
                ("W11", text)
            }
            Change::Text(true) => {
                let text =
                    format!("File {name} has changed and the buffer was changed in Vim as well");
                ("W12", text)
            }
            Change::New => {
                let text = format!("File {name} has been created after editing started");
                ("W13", text)
            }
            Change::Mode => {
                let text = format!("Mode of file {name} has changed since editing started");
                ("W16", text)
            }
        };
        let _ = self.set_variable(
            b"v:warningmsg",
            Value::Text(format!("{code}: Warning: {text}").into_bytes()),
        );
        let Some(asker) = self.asker.clone().filter(|_| self.ask) else {
            return writeln!(out, "{code}: Warning: {text}").map_err(|_| WRITE);
        };
        let more = format!("See \":help {code}\" for more info.\n");
        let more = if change == Change::New { "" } else { &more };
        let text = format!("{code}: Warning: {text}\n{more}");
        let text = seen(text.as_bytes()).into_owned();
        let (answer, stays) = asker.warn(&text, KEYS, b"ola");
        // The screen is as it was after a question over the text.
        self.redrawn |= !stays;
        match answer {
            Some(b @ (b'l' | b'a')) => self.read_again(b == b'l', Some(out).filter(|_| stays)),
            _ if stays => writeln!(out, "{KEYS}").map_err(|_| WRITE),
            // Measured: over the text the question goes away with its answer.
            _ => Ok(()),
        }
    }

    /// Take the text of the file again, which an undo can take back. What there is to say of it
    /// goes where the question was, or else on the message line. With `same` it is read in the
    /// format and the encoding that it has here, and otherwise as a file that is opened.
    fn read_again(&mut self, same: bool, out: Option<&mut dyn Write>) -> Result<()> {
        let place = (self.buffer.dot.max(1), self.cursor);
        let how = Leaving {
            force: true,
            ..Default::default()
        };
        let (note, went) = (self.take_note(), self.went.take());
        let form = self.buffer.form;
        let mut asked = Forced::default();
        if same {
            (asked.ends, asked.encoding) = (Some(form.ends), Some(form.encoding));
        }
        let forced = std::mem::replace(&mut self.forced, asked);
        let only_read = self.readonly();
        let result = self.visit(&self.name.clone(), how, &mut std::io::sink());
        self.forced = forced;
        if only_read && result.is_ok() {
            // Measured: what the user said of the file stays, after both answers.
            self.set_flag("readonly", true);
        }
        self.arrive_at(place);
        self.went = went.or(self.went);
        let said = std::mem::replace(&mut self.note, note);
        result?;
        match out {
            Some(out) => writeln!(out, "{said}").map_err(|_| WRITE),
            None => {
                self.note = said;
                Ok(())
            }
        }
    }
}
