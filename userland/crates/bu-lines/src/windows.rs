//! The commands that make a window for a file of the argument list or of the buffer list, or
//! one for each of them: Vim's reference manual, windows.txt and editing.txt.
use super::{
    address::number,
    buffers::{Leaving, Step},
    commands::first_command,
    maps::{Side, WindowCommand},
    Editor, Input, Result,
};
use std::io::Write;

/// Which file gets a window, or which files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Opens {
    Argument,
    Next,
    Previous,
    First,
    Last,
    Buffer(Step),
    /// All files of the argument list.
    Arguments,
    /// All files of the buffer list, or those whose text is here.
    Buffers {
        loaded: bool,
    },
    /// The window that shows a file already, if there is one.
    Drop,
}

impl Editor {
    pub(crate) fn open_for(
        &mut self,
        what: Opens,
        force: bool,
        count: Option<usize>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if matches!(what, Opens::Arguments | Opens::Buffers { .. }) {
            let mut rest = args;
            let most = number(&mut rest)?.or(count).filter(|&most| most > 0);
            if !rest.is_empty() {
                return Err(self.blame(rest, "Trailing characters"));
            }
            return self.open_all(what, most.unwrap_or(usize::MAX), out);
        }
        let mut args = args;
        let first = first_command(&mut args)?;
        if what == Opens::Drop {
            self.drop_files(args, force, out)?;
            return self.run_first(first, input, out);
        }
        if let Opens::Buffer(step) = what {
            let mut rest = args;
            let count = number(&mut rest)?.or(count).unwrap_or(1);
            let to = self.step_to(step, count)?;
            if self.finds_window(to, out)? {
                return self.run_first(first, input, out);
            }
        }
        let from = self.number;
        self.make_window(false, None, b"", out)?;
        let made = self.window_id;
        let result = self.open_one(what, force, count, args, out);
        self.settle_window(from, made, result, first, input, out)
    }

    fn open_one(
        &mut self,
        what: Opens,
        force: bool,
        count: Option<usize>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut rest = args;
        match what {
            Opens::Next => return self.advance(false, force, count.unwrap_or(1), args, out),
            Opens::Buffer(step) => {
                let count = number(&mut rest)?.or(count).unwrap_or(1);
                let number = self.step_to(step, count)?;
                return self.go_to_buffer(number, Leaving::default(), out);
            }
            _ => {}
        }
        let given = number(&mut rest)?.or(count);
        if !rest.is_empty() {
            return Err(self.blame(rest, "Trailing characters"));
        }
        let last = self.arguments.len();
        let to = match what {
            Opens::Argument => given.map_or(self.index, |at| at.saturating_sub(1)),
            Opens::First => 0,
            Opens::Last => last.saturating_sub(1),
            _ => self.argument_before(given.unwrap_or(1))?,
        };
        self.go_to_argument(to, force, out)
    }

    /// The place in the argument list so many files back.
    pub(crate) fn argument_before(&self, count: usize) -> Result<usize> {
        let to = self.index.checked_sub(count);
        to.ok_or(match self.arguments.len() {
            0 | 1 => "Only one file",
            _ => "Cannot go before first file",
        })
    }

    /// :drop: the files become the argument list, and the first of them is edited.
    fn drop_files(&mut self, args: &[u8], force: bool, out: &mut dyn Write) -> Result<()> {
        let names = self.filenames(args)?;
        let first = names.first().ok_or("Argument required")?.clone();
        self.arguments = names;
        self.all_seen = false;
        self.list_arguments();
        if matches!(self.shape.0, Side::Page(_)) {
            let mut files = self.numbers_of_arguments(usize::MAX);
            self.open_these(&mut files, usize::MAX, true, out)?;
            if let Some(&file) = files.first() {
                self.find_window(file, true, out)?;
            }
            self.note = self.describe();
        } else {
            let file = self.number_of(&first).unwrap_or(0);
            let shown = file == self.number || self.elsewhere.contains(&file);
            if shown {
                self.find_window(file, true, out)?;
            } else {
                let kept = self.hides(self.number) || self.elsewhere.contains(&self.number);
                if self.buffer.modified() && !kept && !force {
                    self.make_window(false, None, b"", out)?;
                }
                self.go_to_file(0, &first, force, out)?;
            }
        }
        self.go_on_from(0);
        Ok(())
    }

    /// The files of the argument list by their numbers. Measured: one that :bwipeout took away
    /// gets another number, if it is among the first `most`.
    fn numbers_of_arguments(&mut self, most: usize) -> Vec<usize> {
        let mut files = Vec::new();
        for name in self.arguments.clone() {
            if files.len() < most && self.number_of(&name).is_none() {
                self.expect(&name, None);
            }
            match self.number_of(&name) {
                Some(file) if !files.contains(&file) => files.push(file),
                _ => {}
            }
        }
        files
    }

    fn open_all(&mut self, what: Opens, most: usize, out: &mut dyn Write) -> Result<()> {
        let arguments = what == Opens::Arguments;
        let mut files = match what {
            Opens::Buffers { loaded: true } => self.loaded(),
            Opens::Buffers { loaded: false } => self.listed(),
            _ => self.numbers_of_arguments(most),
        };
        if files.is_empty() {
            return Ok(());
        }
        let across = self.shape.1;
        let pages = matches!(self.shape.0, Side::Page(_));
        // Measured: a window with a file that is not one of them goes away, but not one with a
        // file that comes later in the list than there are to be windows.
        let keep = WindowCommand::Keep(files.clone());
        if !self.window_command(keep, out)? {
            self.go_to_buffer(files[0], Leaving::default(), out)?;
            if arguments {
                self.go_on_from(0);
            }
        }
        // Measured: this many files of the arguments, but this many windows for the buffers.
        let windows = match arguments {
            true => {
                files.truncate(most);
                usize::MAX
            }
            false => most,
        };
        let result = self.open_these(&mut files, windows, arguments, out);
        if arguments && result == Ok(false) {
            self.note = self.describe();
        }
        if !pages {
            let line = WindowCommand::Line {
                files,
                across,
                top: !arguments,
            };
            self.window_command(line, out)?;
        } else {
            // Measured: the first window of the page that the buffers end on.
            let to = match files.first() {
                Some(&file) if arguments => WindowCommand::Find { file, pages: true },
                _ => WindowCommand::Go(1),
            };
            self.window_command(to, out)?;
        }
        if !arguments && result == Ok(false) {
            self.note = self.describe();
        }
        result.map(|_| ())
    }

    /// Make windows for those of some files that have none, and leave out the files that come
    /// after the last window that there is to be. Returns whether the last one was read.
    /// `numbered` tells that they are the argument list. Measured: when there are as many tab
    /// pages as tabpagemax says, the first file gets one all the same, and those after it get
    /// windows on the last one that was made.
    fn open_these(
        &mut self,
        files: &mut Vec<usize>,
        most: usize,
        numbered: bool,
        out: &mut dyn Write,
    ) -> Result<bool> {
        let pages = matches!(self.shape.0, Side::Page(_));
        let mut fresh = true;
        let mut opened = false;
        for at in 0..files.len() {
            let file = files[at];
            let shown = match pages {
                true => self.elsewhere.contains(&file),
                false => self.window_command(WindowCommand::Shows(file), out)?,
            };
            if shown || file == self.number {
                continue;
            }
            let count = match pages {
                true => self.elsewhere.len() + 1,
                false => self.windows.max(1),
            };
            if count >= most {
                files.truncate(at);
                break;
            }
            let paged = pages && (!opened || self.tabs < self.num("tabpagemax"));
            opened = true;
            let from = self.number;
            fresh = self.loaded().binary_search(&file).is_err();
            let split = WindowCommand::Split {
                across: self.shape.1,
                side: match paged {
                    true => Side::Page(self.tabs.max(1)),
                    false => Side::After,
                },
                size: None,
            };
            self.window_command(split, out)?;
            let made = self.window_id;
            let result = self.go_to_buffer(file, Leaving::default(), out);
            let mut nothing = std::io::empty();
            self.settle_window(
                from,
                made,
                result,
                None,
                &mut Input::typed(&mut nothing),
                out,
            )?;
            if numbered {
                self.go_on_from(at);
            }
        }
        Ok(fresh)
    }
}
