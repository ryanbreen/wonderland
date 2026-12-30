//! The line that a user edits at a terminal, the history, and the words that Tab completes.
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    reader::{Reader, Signals, Typed},
    settings::Settings,
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
};
use std::{cell::Cell, io, io::Write};

/// Counts the interrupt key.
struct Keys(Cell<u32>);
impl Signals for Keys {
    fn interrupted(&self) -> bool {
        caught(SIGINT) != self.0.get()
    }
    fn clear(&self) {
        self.0.set(caught(SIGINT));
    }
}

pub struct Typing(Reader);
impl Typing {
    pub fn new() -> io::Result<Self> {
        sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        let mut reader = Reader::default();
        let messages = reader.configure("parted");
        bu_sys::messages().write_all(&messages)?;
        Ok(Self(reader))
    }
    /// The next line, or nothing at the end. The interrupt key gives an empty one.
    pub fn line(&mut self, prompt: &[u8], words: Vec<&'static str>) -> io::Result<Option<String>> {
        let keys = Keys(Cell::new(caught(SIGINT)));
        Ok(match self.0.read(prompt, &mut Words(words), &keys)? {
            Typed::Line(line) => Some(String::from_utf8_lossy(&line).into_owned()),
            Typed::Interrupted => Some(String::new()),
            Typed::End => None,
        })
    }
}

/// The words that can come next.
struct Words(Vec<&'static str>);
impl Host for Words {
    fn matches(&mut self, line: &[u8], point: usize, _: Kind, _: &Settings) -> Option<Matches> {
        let before = &line[..point];
        let start = before.iter().rposition(u8::is_ascii_whitespace).map_or(0, |at| at + 1);
        let typed = &before[start..];
        // What can follow the first word depends on it.
        let first = line.split(u8::is_ascii_whitespace).find(|word| !word.is_empty());
        let after = first.filter(|_| !before[..start].trim_ascii().is_empty());
        let list = match after {
            Some(first) => crate::help::follows(&String::from_utf8_lossy(first)),
            None => self.0.clone(),
        };
        let fits = |word: &&&str| {
            let start = word.as_bytes().get(..typed.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(typed))
        };
        let names = list.iter().filter(fits).map(|word| word.as_bytes().to_vec());
        Some(Matches {
            start,
            typed: typed.len(),
            names: names.collect(),
            suffix: b" ".to_vec(),
            ready: true,
            ..Matches::default()
        })
    }
    fn has_braces(&self) -> bool {
        false
    }
}
