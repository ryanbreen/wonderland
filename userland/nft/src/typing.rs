//! `nft -i`: commands that a user types, one on each line, with a history that lasts.
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    file,
    history::Entry,
    reader::{Reader, Signals, Typed},
    settings::Settings,
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
};
use std::cell::Cell;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;

/// What the original ends its commands with, and what it shows while one goes on below.
const PROMPTS: [&[u8]; 2] = [b"nft> ", b".... "];
/// The first line of a history that has its blanks and its control characters in octal.
const MARK: &[u8] = b"_HiStOrY_V2_";

/// Tab completes nothing.
struct Nothing;
impl Host for Nothing {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}

/// Whether Ctrl-C came since a count of it.
struct Interrupts(Cell<u32>);
impl Signals for Interrupts {
    fn interrupted(&self) -> bool {
        self.0.get() != caught(SIGINT)
    }
    fn clear(&self) {
        self.0.set(caught(SIGINT));
    }
}

fn plain(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some((first, after)) = rest.split_first() {
        let digits = after.get(..3).filter(|d| *first == b'\\' && d.iter().all(|b| (b'0'..=b'7').contains(b)));
        if let Some(digits) = digits {
            out.push(digits.iter().fold(0u8, |n, d| n.wrapping_mul(8) | (d - b'0')));
            rest = &after[3..];
        } else {
            out.push(*first);
            rest = after;
        }
    }
    out
}
fn coded(line: &[u8]) -> Vec<u8> {
    let one = |b: &u8| if b.is_ascii_graphic() && *b != b'\\' { vec![*b] } else { format!("\\{b:03o}").into_bytes() };
    line.iter().flat_map(one).collect()
}

struct Typing {
    reader: Reader,
    file: Option<PathBuf>,
}

impl Typing {
    fn new() -> Self {
        let mut reader = Reader::default();
        let _ = bu_sys::messages().write_all(&reader.configure("nft"));
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
        let file = home.map(|home| PathBuf::from(home).join(".nft.history"));
        let text = file.as_ref().and_then(|f| std::fs::read(f).ok()).unwrap_or_default();
        let mut lines = text.split(|b| *b == b'\n');
        if lines.next() == Some(MARK) {
            lines.filter(|l| !l.is_empty()).for_each(|l| reader.history.push(Entry::new(&plain(l), None)));
        }
        Self { reader, file }
    }
    /// The next line. Ctrl-C and the end of the input both end the program.
    fn line(&mut self, prompt: &[u8]) -> io::Result<Option<Vec<u8>>> {
        sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        let typed = self.reader.read(prompt, &mut Nothing, &Interrupts(Cell::new(caught(SIGINT))));
        // What a command does while it runs, Ctrl-C ends with the program.
        sigaction(SIGINT, Some(&Sigaction::default()), None)?;
        Ok(match typed? {
            Typed::Line(line) => Some(line),
            Typed::Interrupted | Typed::End => None,
        })
    }
    fn keep(&self) {
        let Some(file) = &self.file else { return };
        let mut text = MARK.to_vec();
        for at in 0..self.reader.history.len() {
            text.push(b'\n');
            text.extend(coded(self.reader.history.text(at).unwrap_or_default()));
        }
        text.push(b'\n');
        // Without a history the commands still did what they do.
        let _ = file::replace(file, &text);
    }
}

/// Do each command that is typed, or that comes from a file in place of a terminal.
pub fn run(mut command: impl FnMut(Vec<u8>)) -> io::Result<()> {
    let mut typing = io::stdin().is_terminal().then(Typing::new);
    let mut stdin = io::stdin().lock();
    let mut whole: Vec<u8> = Vec::new();
    loop {
        let line = match &mut typing {
            Some(typing) => typing.line(PROMPTS[usize::from(!whole.is_empty())])?,
            None => {
                let mut line = Vec::new();
                let count = stdin.read_until(b'\n', &mut line)?;
                line.pop_if(|last| *last == b'\n');
                (count > 0).then_some(line)
            }
        };
        let Some(line) = line else { break };
        if line.is_empty() {
            continue;
        }
        whole.extend(&line);
        // A backslash at the end goes on below.
        if whole.pop_if(|last| *last == b'\\').is_some() {
            continue;
        }
        if whole == b"quit" {
            break;
        }
        whole.push(b'\n');
        command(std::mem::take(&mut whole));
    }
    if let Some(typing) = &typing {
        typing.keep();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_line_comes_back_as_it_was() {
        assert_eq!(coded(b"add table ip x\\"), b"add\\040table\\040ip\\040x\\134");
        for line in [&b"list tables; quit"[..], b"\\\\040", b"\\0", b"\\400\xff", b""] {
            assert_eq!(plain(&coded(line)), line);
        }
    }
}
