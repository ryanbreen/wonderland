//! Where the lines come from: files, the command line, and standard input, each with its own loops
//! and conditions.
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    history::Entry,
    reader::{Reader, Signals, Typed},
    settings::Settings,
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, IsTerminal, Write},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
};

/// The most lines of the history that a file keeps.
const MOST: usize = 500;

/// A person who types.
pub struct Typing {
    reader: Reader,
    file: Option<PathBuf>,
}
/// The interrupt key ends the program, as it does while a command runs.
struct Keys(u32);
impl Signals for Keys {
    fn interrupted(&self) -> bool {
        caught(SIGINT) != self.0
    }
    fn clear(&self) {}
}
struct Nothing;
impl Host for Nothing {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}
impl Typing {
    pub fn new(file: Option<PathBuf>) -> Self {
        let mut reader = Reader::default();
        let raw = file.as_ref().and_then(|own| fs::read(own).ok());
        for line in raw.unwrap_or_default().split(|b| *b == b'\n') {
            if !line.is_empty() {
                reader.history.push(Entry::new(line, None));
            }
        }
        Self { reader, file }
    }
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        let keys = Keys(caught(SIGINT));
        let mut before = Sigaction::default();
        sigaction(SIGINT, Some(&Sigaction::counted()), Some(&mut before))?;
        let typed = self.reader.read(b"> ", &mut Nothing, &keys);
        sigaction(SIGINT, Some(&before), None)?;
        match typed? {
            Typed::Line(line) => Ok(Some(line)),
            Typed::End => Ok(None),
            Typed::Interrupted => Err(io::ErrorKind::Interrupted.into()),
        }
    }
    fn clear(&mut self) {
        self.reader.history.clear();
    }
    /// Write the history, which is nobody else's business.
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.file else {
            return Ok(());
        };
        let all = self.reader.history.iter();
        let from = all.len().saturating_sub(MOST);
        let mut text = Vec::new();
        for own in all.skip(from) {
            text.extend(&own.text);
            text.push(b'\n');
        }
        let mut beside = path.clone().into_os_string().into_vec();
        beside.extend(format!(".{}", std::process::id()).bytes());
        let beside = PathBuf::from(std::ffi::OsString::from_vec(beside));
        let done = private(&beside).and_then(|mut to| to.write_all(&text));
        let done = done.and_then(|()| fs::rename(&beside, path));
        if done.is_err() {
            let _ = fs::remove_file(&beside);
        }
        done
    }
}
fn private(path: &std::path::Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut how = fs::OpenOptions::new();
    how.write(true).create_new(true).mode(0o600).open(path)
}

enum From {
    File(BufReader<File>),
    Words(std::vec::IntoIter<Vec<u8>>),
    Piped(BufReader<io::StdinLock<'static>>),
    Typed(Box<Typing>),
}
/// A block that is open.
struct Block {
    /// Where the lines of a loop begin on the tape, and its condition.
    again: Option<(usize, Vec<u8>)>,
}
pub struct Lines {
    from: From,
    /// The lines of the loops that are open, and the place of the next one.
    tape: Vec<Vec<u8>>,
    at: usize,
    blocks: Vec<Block>,
}
impl Lines {
    fn new(from: From) -> Self {
        Self {
            from,
            tape: Vec::new(),
            at: 0,
            blocks: Vec::new(),
        }
    }
    pub fn file(own: File) -> Self {
        Self::new(From::File(BufReader::new(own)))
    }
    pub fn words(all: Vec<Vec<u8>>) -> Self {
        Self::new(From::Words(all.into_iter()))
    }
    /// Standard input, with `history` for a person's lines.
    pub fn input(history: Option<PathBuf>) -> Self {
        Self::new(match io::stdin().is_terminal() {
            true => From::Typed(Box::new(Typing::new(history))),
            false => From::Piped(BufReader::new(io::stdin().lock())),
        })
    }
    /// Whether the next line may take its time, so that everything has to be seen before.
    pub fn waits(&self) -> bool {
        match &self.from {
            From::Piped(own) => self.at == self.tape.len() && !own.buffer().contains(&b'\n'),
            From::Typed(_) => true,
            _ => false,
        }
    }
    pub fn typing(&mut self) -> Option<&mut Typing> {
        match &mut self.from {
            From::Typed(own) => Some(own),
            _ => None,
        }
    }
    pub fn forget(&mut self) {
        if let Some(own) = self.typing() {
            own.clear();
        }
    }
    /// The next line, without its end.
    pub fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        if let Some(own) = self.tape.get(self.at) {
            self.at += 1;
            return Ok(Some(own.clone()));
        }
        let read = |from: &mut dyn BufRead| {
            let mut line = Vec::new();
            loop {
                match from.read_until(b'\n', &mut line) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                    Ok(_) => break,
                }
            }
            let has_end = line.last() == Some(&b'\n');
            line.truncate(line.len() - usize::from(has_end));
            Ok((has_end || !line.is_empty()).then_some(line))
        };
        let line = match &mut self.from {
            From::File(own) => read(own)?,
            From::Piped(own) => read(own)?,
            From::Words(own) => own.next(),
            From::Typed(own) => own.next()?,
        };
        if let Some(line) = &line {
            if self.blocks.iter().any(|own| own.again.is_some()) {
                self.tape.push(line.clone());
                self.at += 1;
            } else {
                self.tape.clear();
                self.at = 0;
            }
        }
        Ok(line)
    }
    /// A block begins. Its lines are passed over if its condition does not hold.
    pub fn begin(&mut self, is_loop: bool, condition: &[u8], is_so: bool) -> io::Result<()> {
        if !is_so {
            return self.skip();
        }
        let again = is_loop.then(|| (self.at, condition.to_vec()));
        self.blocks.push(Block { again });
        Ok(())
    }
    fn skip(&mut self) -> io::Result<()> {
        let mut deep = 1;
        while deep > 0 {
            let Some(line) = self.next()? else {
                break;
            };
            match crate::words::first(line.trim_ascii_start()).0 {
                b"/if" | b"/while" => deep += 1,
                b"/end" => deep -= 1,
                _ => {}
            }
        }
        Ok(())
    }
    /// The condition of the loop that ends here, None within for another block, or None if there
    /// is no block.
    pub fn end(&self) -> Option<Option<&[u8]>> {
        let own = self.blocks.last()?;
        Some(own.again.as_ref().map(|own| &own.1[..]))
    }
    /// The block is over, or its lines come once more.
    pub fn ended(&mut self, again: bool) {
        let Some(own) = self.blocks.last() else {
            return;
        };
        match &own.again {
            Some((start, _)) if again => self.at = *start,
            _ => drop(self.blocks.pop()),
        }
    }
}

#[test]
fn loops_have_their_lines_again() {
    let text = ["a", "/while", "b", "/if", "c", "/end", "/end", "d", "/end"];
    let mut own = Lines::words(text.map(|own| own.as_bytes().to_vec()).into());
    let mut left = 2;
    let mut seen = String::new();
    while let Some(line) = own.next().unwrap() {
        match &line[..] {
            b"/while" => own.begin(true, b"x", true).unwrap(),
            b"/if" => own.begin(false, b"", left == 2).unwrap(),
            b"/end" => match own.end() {
                Some(is_loop) => {
                    let again = is_loop.is_some() && left > 0;
                    left -= i32::from(again);
                    own.ended(again);
                }
                None => seen += "!",
            },
            line => seen += &String::from_utf8_lossy(line),
        }
    }
    assert_eq!(seen, "abcbbd!");
}
