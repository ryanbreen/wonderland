//! What a run tells its user, what it asks, and its log.
use crate::{log::Log, stop, Failure};
use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write};
use std::path::Path;

/// The widest line of a question or a notice in a frame.
const WIDTH: usize = 80;
const RULE: &str =
    "- - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - -";

pub struct Talk {
    quiet: bool,
    verbose: i64,
    /// Whether somebody can answer.
    asks: bool,
    /// Whether that is so only because there is no terminal.
    absent: bool,
    color: bool,
    log: RefCell<Option<Log>>,
    /// Why standard output lost something.
    lost: Cell<Option<std::io::Error>>,
}

/// Break the lines of a text that are too long, between words.
pub fn wrap(text: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut width = 0;
        for (index, word) in line.split(' ').enumerate() {
            let size = word.chars().count();
            if width > 0 && width + 1 + size > WIDTH {
                out.push('\n');
                width = 0;
            } else if index > 0 {
                out.push(' ');
                width += 1;
            }
            out.push_str(word);
            width += size;
        }
    }
    out
}

impl Talk {
    pub fn new(options: &crate::options::Options) -> Self {
        let quiet = options.on("quiet");
        let terminal = std::io::stdin().is_terminal();
        let forced = options.on("force_interactive");
        let silent = quiet || options.on("noninteractive");
        Self {
            quiet,
            verbose: options.number("verbose").unwrap_or(0),
            asks: !silent && (terminal || forced),
            absent: !silent && !terminal && !forced,
            color: std::io::stderr().is_terminal(),
            log: RefCell::new(None),
            lost: Cell::new(None),
        }
    }
    pub fn asks(&self) -> bool {
        self.asks
    }
    pub fn terminal(&self) -> bool {
        std::io::stdin().is_terminal()
    }
    pub fn verbose(&self) -> bool {
        self.verbose > 0
    }
    pub fn begin(&self, log: Log) {
        if !self.quiet {
            bu_sys::eprintln!("Saving debug log to {}", log.path().display());
        }
        *self.log.borrow_mut() = Some(log);
    }
    pub fn end(&self) -> Option<std::io::Error> {
        self.log.borrow_mut().take();
        self.lost.take()
    }
    pub fn log_path(&self) -> Option<std::path::PathBuf> {
        self.log
            .borrow()
            .as_ref()
            .map(|log| log.path().to_path_buf())
    }

    fn put(&self, text: &str) {
        let mut out = bu_sys::stdout();
        if let Err(error) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            self.lost.set(Some(error));
        }
    }
    fn note(&self, level: &str, text: &str) {
        if let Some(log) = self.log.borrow_mut().as_mut() {
            log.line(level, text);
        }
    }
    /// A line on standard output.
    pub fn notice(&self, text: &str) {
        self.note("DEBUG", &format!("told: {text}"));
        if !self.quiet {
            self.put(&format!("{text}\n"));
        }
    }
    /// Lines on standard output between two rules.
    pub fn framed(&self, text: &str) {
        self.notice(&format!("\n{RULE}\n{text}\n{RULE}"));
    }
    /// What only -v shows.
    pub fn info(&self, text: &str) {
        self.note("INFO", text);
        if self.verbose > 0 && !self.quiet {
            bu_sys::eprintln!("{text}");
        }
    }
    /// What only -vv shows.
    pub fn debug(&self, text: &str) {
        self.note("DEBUG", text);
        if self.verbose > 1 && !self.quiet {
            bu_sys::eprintln!("{text}");
        }
    }
    pub fn warning(&self, text: &str) {
        self.note("WARNING", text);
        if !self.quiet {
            bu_sys::eprintln!("{text}");
        }
    }
    /// Where to go on from an error.
    pub fn hint(&self, text: &str) {
        self.note("ERROR", text);
        bu_sys::eprintln!("{text}");
    }
    pub fn error(&self, text: &str) {
        self.note("ERROR", text);
        if self.color {
            for line in text.split('\n') {
                bu_sys::eprintln!("\x1b[31m{line}\x1b[0m");
            }
        } else {
            bu_sys::eprintln!("{text}");
        }
    }

    /// One line of an answer. None is the end of the input.
    fn answer(&self) -> Result<Option<String>, Failure> {
        let mut line = Vec::new();
        loop {
            let mut byte = [0];
            match bu_sys::shell::read(0, &mut byte) {
                Ok(0) if line.is_empty() => return Ok(None),
                Ok(0) => break,
                Ok(_) if byte[0] == b'\n' => break,
                Ok(_) => line.push(byte[0]),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => stop::check()?,
                Err(error) => return Err(Failure::io("standard input", &error)),
            }
        }
        let text = String::from_utf8_lossy(&line).trim().to_string();
        self.note("DEBUG", "an answer came");
        Ok(Some(text))
    }
    /// What an option could have said, where nobody can be asked.
    fn missing(&self, question: &str, option: &str) -> Failure {
        let hint = match option {
            "" => String::new(),
            _ => format!("\n\n(You can set this with the {option} flag)"),
        };
        Failure::Plain(format!(
            "Missing command line flag or config entry for this setting:\n{question}{hint}"
        ))
    }
    /// The same for a choice of one certificate, or of several.
    pub fn unnamed(&self, question: &str, names: &[String], one: bool) -> Failure {
        let names = if one {
            let names: Vec<_> = names.iter().map(|name| format!("'{name}'")).collect();
            format!("Choices: [{}]", names.join(", "))
        } else {
            let names: Vec<_> = names.iter().map(|name| format!("{name}?")).collect();
            names.join(" ")
        };
        self.missing(&format!("{question}\n{names}"), "--cert-name")
    }
    /// Whether to take the usual answer, as nobody can be asked.
    pub fn alone(&self) -> bool {
        if self.absent {
            self.warning(&format!(
                "Skipped user interaction because {} doesn't appear to be running in a terminal. \
                 You should probably include --non-interactive or --force-interactive on the \
                 command line.",
                crate::title()
            ));
        }
        !self.asks
    }
    fn ended(&self) -> Failure {
        Failure::Plain("standard input ended before the answer".into())
    }

    /// Ask for a line of text. None if the user cancels.
    pub fn input(&self, question: &str, option: &str) -> Result<Option<String>, Failure> {
        if self.alone() {
            return Err(self.missing(question, option));
        }
        self.put(&wrap(&format!("{question} (Enter 'c' to cancel): ")));
        let answer = self.answer()?.ok_or_else(|| self.ended())?;
        Ok(Some(answer).filter(|answer| !answer.eq_ignore_ascii_case("c")))
    }
    /// Ask with two words, each known by its letter in parentheses.
    pub fn choose(
        &self,
        question: &str,
        [yes, no]: [&str; 2],
        option: &str,
        usual: Option<bool>,
    ) -> Result<bool, Failure> {
        if self.alone() {
            return usual.ok_or_else(|| self.missing(question, option));
        }
        self.put(&format!("\n{RULE}\n{}\n{RULE}\n", wrap(question)));
        let letter = |word: &str| word.chars().nth(1).map(|c| c.to_ascii_lowercase());
        loop {
            self.put(&format!("{yes}/{no}: "));
            let answer = self.answer()?.ok_or_else(|| self.ended())?.to_lowercase();
            // The letter, or the word as far as it is given.
            let is = |word: &str| {
                let whole: String = word.chars().filter(|c| c.is_ascii_alphabetic()).collect();
                let begins = whole.to_lowercase().starts_with(&answer);
                !answer.is_empty() && begins && answer.chars().next() == letter(word)
            };
            if is(yes) {
                return Ok(true);
            }
            if is(no) {
                return Ok(false);
            }
        }
    }
    /// Ask for one of several. None if the user cancels.
    pub fn menu(&self, question: &str, choices: &[String]) -> Result<Option<usize>, Failure> {
        self.put(&format!("\n{question}\n{RULE}\n"));
        for (index, choice) in choices.iter().enumerate() {
            self.put(&format!("{}\n", wrap(&format!("{}: {choice}", index + 1))));
        }
        self.put(&format!("{RULE}\n"));
        let last = choices.len();
        loop {
            self.put(&match last {
                1 => "Press 1 [enter] to confirm the selection (press 'c' to cancel): ".into(),
                _ => format!(
                    "Select the appropriate number [1-{last}] then [enter] (press 'c' to cancel): "
                ),
            });
            let answer = self.answer()?.ok_or_else(|| self.ended())?;
            if answer.eq_ignore_ascii_case("c") {
                return Ok(None);
            }
            match answer.parse::<usize>() {
                Ok(number) if (1..=last).contains(&number) => return Ok(Some(number - 1)),
                _ => self.put("\n** Invalid input **\n"),
            }
        }
    }
    /// Ask for any of several. None if the user cancels.
    pub fn list(&self, question: &str, choices: &[String]) -> Result<Option<Vec<usize>>, Failure> {
        loop {
            self.put(&format!("\n{question}\n{RULE}\n"));
            for (index, choice) in choices.iter().enumerate() {
                self.put(&format!("{}: {choice}\n", index + 1));
            }
            self.put(&format!("{RULE}\n"));
            self.put(&wrap(
                "Select the appropriate numbers separated by commas and/or spaces, or leave input \
                 blank to select all options shown (Enter 'c' to cancel): ",
            ));
            let answer = self.answer()?.ok_or_else(|| self.ended())?;
            if answer.eq_ignore_ascii_case("c") {
                return Ok(None);
            }
            let words = answer.split([',', ' ']).filter(|word| !word.is_empty());
            let numbers: Option<Vec<usize>> = words
                .map(|word| {
                    let number: usize = word.parse().ok()?;
                    (1..=choices.len()).contains(&number).then(|| number - 1)
                })
                .collect();
            match numbers {
                Some(numbers) if numbers.is_empty() => {
                    return Ok(Some((0..choices.len()).collect()))
                }
                Some(mut numbers) => {
                    numbers.sort_unstable();
                    numbers.dedup();
                    return Ok(Some(numbers));
                }
                None => self.put("** Error - Invalid selection **\n"),
            }
        }
    }
    /// Wait for Enter.
    pub fn pause(&self, text: &str) -> Result<(), Failure> {
        self.framed(text);
        if !self.alone() {
            self.put("Press Enter to continue: ");
            self.answer()?;
        }
        Ok(())
    }
}

/// A file as messages show it.
pub fn shown(path: &Path) -> String {
    path.display().to_string()
}
