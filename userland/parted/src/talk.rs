//! What the program says, what it asks, and what the user answers.
use crate::{typing::Typing, words};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Read, Write},
};

/// Why a command ends early.
#[derive(Debug)]
pub enum Stop {
    /// The user has the message already.
    Failed,
    /// A word was missing, and nobody could be asked for it.
    Missing,
    /// The user wants to leave.
    Quit,
    Io(io::Error),
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, Stop>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Ok,
    Yes,
    No,
    Retry,
    Fix,
    Ignore,
    Cancel,
}
impl Answer {
    fn name(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Yes => "Yes",
            Self::No => "No",
            Self::Retry => "Retry",
            Self::Fix => "Fix",
            Self::Ignore => "Ignore",
            Self::Cancel => "Cancel",
        }
    }
}

/// What a line had for a question.
pub enum Word {
    Is(String),
    /// Only Enter, which means the usual answer.
    Empty,
    /// There is nobody to ask, or no more input.
    Missing,
}

pub struct Talk {
    /// Never ask.
    pub script: bool,
    /// Repair a table without a question. Only a script does that.
    pub fix: bool,
    /// The commands come from the input, and not from the command line.
    pub interactive: bool,
    /// The words that no command has taken yet.
    pub queue: VecDeque<String>,
    terminal: bool,
    typing: Option<Typing>,
    /// The words that can come next, for the completion.
    pub next: Vec<&'static str>,
    /// Whether a line with the progress is on the screen.
    progress: bool,
}

/// Break a text into lines for a terminal. A blank that stays at an end is kept.
fn wrap(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut at = 0;
    for piece in text.split_inclusive([' ', '\n']) {
        let word = piece.trim_end_matches([' ', '\n']).chars().count();
        // The last word of a line leaves one column free.
        let most = if piece.ends_with(' ') { width } else { width - 1 };
        if at > 0 && at + word > most {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push('\n');
            at = 0;
        }
        out.push_str(piece);
        at = if piece.ends_with('\n') { 0 } else { at + piece.chars().count() };
    }
    out
}

impl Talk {
    pub fn new(script: bool, fix: bool) -> Self {
        Self {
            script,
            fix,
            interactive: false,
            queue: VecDeque::new(),
            terminal: io::stdin().is_terminal(),
            typing: None,
            next: Vec::new(),
            progress: false,
        }
    }

    /// The columns that a message can have.
    fn width() -> usize {
        let size = bu_sys::terminal::window_size(std::os::fd::AsFd::as_fd(&io::stderr()));
        let columns = size.ok().map(|size| usize::from(size.ws_col)).filter(|n| *n > 0);
        columns.unwrap_or(80).max(20)
    }

    /// Show a message. A script gets it in one line.
    fn message(&mut self, text: &str) -> Result<()> {
        self.clear_line()?;
        let text = match self.script {
            true => text.to_owned(),
            false => wrap(text, Self::width()),
        };
        writeln!(bu_sys::messages(), "{text}")?;
        Ok(())
    }
    pub fn error<T>(&mut self, text: impl AsRef<str>) -> Result<T> {
        self.message(&format!("Error: {}", text.as_ref()))?;
        Err(Stop::Failed)
    }
    pub fn warn(&mut self, text: impl AsRef<str>) -> Result<()> {
        self.message(&format!("Warning: {}", text.as_ref()))
    }

    pub fn bad_word(&mut self, word: &str) -> Result<()> {
        writeln!(bu_sys::messages(), "parted: invalid token: {word}")?;
        Ok(())
    }

    /// How far something is, on a terminal.
    pub fn show_progress(&mut self, text: &str) -> Result<()> {
        if self.script || !io::stdout().is_terminal() {
            return Ok(());
        }
        self.end_progress()?;
        let mut out = bu_sys::stdout();
        write!(out, "{text}")?;
        out.flush()?;
        self.progress = true;
        Ok(())
    }
    /// Take the progress off the screen.
    pub fn end_progress(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.progress) {
            write!(bu_sys::stdout(), "\r{:74}\r", "")?;
        }
        bu_sys::stdout().flush()
    }
    /// The same before a message or a question. Without a terminal to say so, there can always
    /// be something on the line.
    fn clear_line(&mut self) -> io::Result<()> {
        self.progress |= !self.script && !self.terminal;
        self.end_progress()
    }

    /// Ask a question with these answers. Without a user, the answer is what a script does: it
    /// goes on where nothing is lost, and never says yes to what could lose data.
    pub fn ask(&mut self, text: &str, answers: &[Answer]) -> Result<Answer> {
        use Answer::*;
        self.message(text)?;
        let fallback = match answers {
            [Fix, ..] if self.script && self.fix => {
                writeln!(bu_sys::stdout(), "Fixing, due to --fix")?;
                return Result::Ok(Fix);
            }
            [Fix, ..] => Ignore,
            [Yes, No, Cancel] => Yes,
            [Answer::Ok, ..] => Answer::Ok,
            [Ignore, ..] => Ignore,
            _ => answers.last().copied().unwrap_or(Cancel),
        };
        if self.script || !self.terminal {
            return Result::Ok(fallback);
        }
        let names: Vec<_> = answers.iter().map(|a| a.name()).collect();
        let prompt = format!("{}? ", names.join("/"));
        loop {
            self.next = names.clone();
            let Some(line) = self.line(&prompt)? else {
                let safe = answers.contains(&Fix);
                return Result::Ok(if safe { Ignore } else { answers.last().copied().unwrap_or(Cancel) });
            };
            let Some(word) = words::split(&line).into_iter().next() else {
                continue;
            };
            let found = words::find(names.iter().copied(), &word);
            match answers.iter().find(|a| Some(a.name()) == found) {
                Some(answer) => return Result::Ok(*answer),
                None => self.bad_word(&word)?,
            }
        }
    }

    /// The same for a question that only a user can answer with anything but the last.
    pub fn ask_user(&mut self, text: &str, answers: &[Answer]) -> Result<Answer> {
        if self.script || !self.terminal {
            self.message(text)?;
            return Ok(answers.last().copied().unwrap_or(Answer::Cancel));
        }
        self.ask(text, answers)
    }

    /// The next line that the user types, or that the input has.
    pub fn line(&mut self, prompt: &str) -> Result<Option<String>> {
        self.clear_line()?;
        let mut out = bu_sys::stdout();
        if self.terminal {
            out.flush()?;
            if self.typing.is_none() {
                self.typing = Some(Typing::new()?);
            }
            let next = std::mem::take(&mut self.next);
            let typing = self.typing.as_mut().ok_or(Stop::Quit)?;
            return Ok(typing.line(prompt.as_bytes(), next)?);
        }
        write!(out, "{prompt}")?;
        out.flush()?;
        // Not one byte more than the line: the rest can be for another program.
        let mut line = Vec::new();
        let mut byte = [0];
        let mut input = io::stdin().lock();
        while input.read(&mut byte)? == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
            byte[0] = 0;
        }
        if line.is_empty() && byte[0] != b'\n' {
            return Ok(None);
        }
        let line = String::from_utf8_lossy(&line).into_owned();
        writeln!(out, "{line}")?;
        Ok(Some(line))
    }

    /// The next word of the command, or the answer of the user to this question.
    pub fn word(&mut self, prompt: &str) -> Result<Word> {
        if let Some(word) = self.queue.pop_front() {
            return Ok(Word::Is(word));
        }
        if self.script {
            return Ok(Word::Missing);
        }
        let Some(line) = self.line(prompt)? else {
            return Ok(Word::Missing);
        };
        self.queue = words::split(&line).into();
        Ok(self.queue.pop_front().map_or(Word::Empty, Word::Is))
    }

    /// Ask for one word of a list, some of which the question shows. `None` means that there is
    /// nobody to ask.
    pub fn choose(
        &mut self,
        question: &str,
        usual: Option<&'static str>,
        shown: &[&'static str],
        list: &[&'static str],
    ) -> Result<Option<&'static str>> {
        let mut choices: Vec<_> = usual.iter().map(|word| format!("[{word}]")).collect();
        choices.extend(shown.iter().filter(|word| Some(**word) != usual).map(|word| word.to_string()));
        let prompt = match choices.is_empty() {
            true => format!("{question} "),
            false => format!("{question}  {}? ", choices.join("/")),
        };
        loop {
            self.next = list.to_vec();
            let word = match self.word(&prompt)? {
                Word::Is(word) => word,
                Word::Empty => match usual {
                    Some(word) => return Ok(Some(word)),
                    None => continue,
                },
                Word::Missing => return Ok(None),
            };
            if let Some(found) = words::find(list.iter().copied(), &word) {
                return Ok(Some(found));
            }
            self.bad_word(&word)?;
            self.queue.clear();
            if self.script {
                return Ok(None);
            }
        }
    }

    /// Ask for a text. Enter alone means the usual one, if there is one.
    pub fn text(&mut self, question: &str, usual: Option<&str>) -> Result<String> {
        let prompt = match usual {
            Some(usual) => format!("{question}  [{usual}]? "),
            None => format!("{question} "),
        };
        loop {
            match (self.word(&prompt)?, usual) {
                (Word::Is(word), _) => return Ok(word),
                (Word::Empty, Some(usual)) => return Ok(usual.to_owned()),
                (Word::Empty, None) => {}
                (Word::Missing, _) => return Err(Stop::Missing),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn a_message_is_wrapped_at_its_blanks() {
        let text = "Error: The backup GPT table is corrupt, but the primary appears OK, so that will be used.";
        let (first, rest) = wrap(text, 80).split_once('\n').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap();
        assert!(first.ends_with("so that will"));
        assert_eq!(rest, "be used.");
        let text = text.replace("will be", "will\nbe");
        assert!(wrap(&text, 80).ends_with("so that\nwill\nbe used."));
        assert_eq!(wrap("a b\nc d", 4), "a b\nc d");
        assert_eq!(wrap("go on? ", 80), "go on? ");
    }
}
