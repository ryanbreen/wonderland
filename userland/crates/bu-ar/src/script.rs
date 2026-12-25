//! The scripts of `ar -M`: GNU Binary Utilities, "Controlling ar with a Script".
//!
//! CREATE or OPEN starts an archive, which SAVE writes. Until then it is only a list of
//! members here, so a script that fails leaves the old archive as it was.
use super::format::{self, Member, Source};
use super::{line, show, Error, Options, Result, FAILURE, NO_ARCHIVE};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
enum Token {
    Word(Vec<u8>),
    Comma,
    Open,
    Close,
}
/// The words of a line. Commas, blanks, and parentheses end one. A * or a ; starts a
/// comment, and a quote says nothing.
fn tokens(row: &[u8]) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = Vec::new();
    for &c in row.iter().chain(b" ") {
        let mark = match c {
            b',' => Some(Token::Comma),
            b'(' => Some(Token::Open),
            b')' => Some(Token::Close),
            b'"' | b'\'' => continue,
            b'*' | b';' => None,
            c if c.is_ascii_whitespace() => None,
            c => {
                word.push(c);
                continue;
            }
        };
        if !word.is_empty() {
            out.push(Token::Word(std::mem::take(&mut word)));
        }
        out.extend(mark);
        if matches!(c, b'*' | b';') {
            break;
        }
    }
    out
}

const COMMANDS: [&str; 13] = [
    "ADDLIB",
    "ADDMOD",
    "CLEAR",
    "CREATE",
    "DELETE",
    "DIRECTORY",
    "END",
    "EXTRACT",
    "LIST",
    "OPEN",
    "REPLACE",
    "SAVE",
    "VERBOSE",
];
/// The command that a word is, in capital or in small letters.
fn command(word: &[u8]) -> Option<&'static str> {
    let mut names = COMMANDS.into_iter();
    names.find(|c| c.as_bytes() == word || c.to_ascii_lowercase().as_bytes() == word)
}

/// What is wrong with a line: a word in it, or its end.
enum Fault {
    Word,
    End,
}
type Parsed<T> = std::result::Result<T, Fault>;

/// The rest of the line after a command.
struct Words(std::iter::Peekable<std::vec::IntoIter<Token>>);
impl Words {
    fn is(&mut self, token: &Token) -> bool {
        self.0.next_if_eq(token).is_some()
    }
    /// A name, which cannot be a command.
    fn name(&mut self) -> Parsed<Vec<u8>> {
        match self.0.next() {
            Some(Token::Word(word)) if command(&word).is_none() => Ok(word),
            Some(_) => Err(Fault::Word),
            None => Err(Fault::End),
        }
    }
    /// Names with blanks or single commas between them. The last can have a comma too.
    fn names(&mut self) -> Parsed<Vec<Vec<u8>>> {
        let mut names = Vec::new();
        while matches!(self.0.peek(), Some(Token::Word(_))) {
            names.push(self.name()?);
            self.is(&Token::Comma);
        }
        Ok(names)
    }
    /// The names in parentheses, if there are any.
    fn members(&mut self) -> Parsed<Vec<Vec<u8>>> {
        if !self.is(&Token::Open) {
            return Ok(Vec::new());
        }
        let names = self.names()?;
        if self.is(&Token::Close) {
            return Ok(names);
        }
        Err(self.0.next().map_or(Fault::End, |_| Fault::Word))
    }
    fn end<T>(mut self, value: T) -> Parsed<T> {
        self.0.next().map_or(Ok(value), |_| Err(Fault::Word))
    }
}

enum Command {
    AddLib(Vec<u8>, Vec<Vec<u8>>),
    AddMod(Vec<Vec<u8>>),
    Clear,
    Create(Vec<u8>),
    Delete(Vec<Vec<u8>>),
    Directory(Vec<u8>, Vec<Vec<u8>>, Option<Vec<u8>>),
    End,
    Extract(Vec<Vec<u8>>),
    List,
    Open(Vec<u8>),
    Replace(Vec<Vec<u8>>),
    Save,
    Verbose,
}
/// The command on a line, if the line is not blank.
fn parse(row: Vec<Token>) -> Parsed<Option<Command>> {
    let mut words = Words(row.into_iter().peekable());
    let Some(first) = words.0.next() else {
        return Ok(None);
    };
    let Token::Word(first) = first else {
        return Err(Fault::Word);
    };
    let parsed = match command(&first).ok_or(Fault::Word)? {
        "ADDLIB" => Command::AddLib(words.name()?, words.members()?),
        "ADDMOD" => Command::AddMod(words.names()?),
        "CLEAR" => Command::Clear,
        "CREATE" => Command::Create(words.name()?),
        "DELETE" => Command::Delete(words.names()?),
        "DIRECTORY" => {
            let (name, members) = (words.name()?, words.members()?);
            let to = words.0.peek().is_some().then(|| words.name());
            Command::Directory(name, members, to.transpose()?)
        }
        // Nothing after it counts.
        "END" => return Ok(Some(Command::End)),
        "EXTRACT" => Command::Extract(words.names()?),
        "LIST" => Command::List,
        "OPEN" => Command::Open(words.name()?),
        "REPLACE" => Command::Replace(words.names()?),
        "SAVE" => Command::Save,
        _ => Command::Verbose,
    };
    words.end(Some(parsed))
}

/// The archive that the script is making.
struct Output {
    path: PathBuf,
    members: Vec<Member>,
}
fn stop(text: &[u8], name: &[u8]) -> Error {
    Error([text, name].concat(), NO_ARCHIVE)
}
fn unopened(name: &[u8]) -> Error {
    stop(b"can't open file ", name)
}
/// Say that an archive has no such member. The script goes on.
fn missing(name: &[u8]) -> io::Result<()> {
    let text = [b"No entry ", name, b" in archive.\n"].concat();
    bu_sys::messages().lock().write_all(&text)
}

impl Options {
    /// The members of an archive, which keep it open.
    fn members(&self, name: &[u8]) -> Result<Vec<Member>> {
        let path = Path::new(OsStr::from_bytes(name));
        let mut file = File::open(path).map_err(|e| {
            let mut error = Error::file(path, e);
            error.1 = NO_ARCHIVE;
            error
        })?;
        let (_, mut members) = format::read(&mut file, path).map_err(|e| e.context(path))?;
        for m in &mut members {
            m.name = self.key(&m.name).to_vec();
        }
        Ok(format::keep(file, members))
    }

    /// A new member with the contents of a file.
    fn module(&self, name: &[u8]) -> Result<Member> {
        let path = Path::new(OsStr::from_bytes(name));
        let meta = File::open(path).and_then(|f| f.metadata());
        let meta = meta.ok().filter(fs::Metadata::is_file);
        let meta = meta.ok_or_else(|| unopened(name))?;
        Ok(self.member(path, self.key(name).to_vec(), &meta))
    }

    fn list(&self, out: &mut dyn Write, m: &Member, long: bool) -> Result<()> {
        if long {
            show::header(m, out)?;
        }
        out.write_all(&super::shown(&m.name))?;
        out.write_all(b"\n")?;
        Ok(())
    }

    /// Carry out one command. The result is false at the end of the script.
    fn command(&mut self, command: Command, open: &mut Option<Output>) -> Result<bool> {
        let closed = || Error(b"no open output archive".to_vec(), NO_ARCHIVE);
        match command {
            Command::End => return Ok(false),
            Command::Verbose => self.verbose = !self.verbose,
            Command::Create(name) => {
                let path = PathBuf::from(OsStr::from_bytes(&name));
                let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
                if let Err(e) = dir.map_or(Ok(()), |dir| fs::metadata(dir).map(drop)) {
                    let reason = bu_sys::errno::reason(&e);
                    let text = format!("Can't open temporary file ({reason})");
                    return Err(Error(text.into_bytes(), NO_ARCHIVE));
                }
                let members = Vec::new();
                *open = Some(Output { path, members });
            }
            Command::Open(name) => {
                let path = PathBuf::from(OsStr::from_bytes(&name));
                if !fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                    return Err(stop(b"Can't open input archive ", &name));
                }
                let members = self.members(&name)?;
                *open = Some(Output { path, members });
            }
            Command::AddLib(name, wanted) => {
                let unset = || stop(b"no output archive specified yet", b"");
                let output = open.as_mut().ok_or_else(unset)?;
                let mut found = self.members(&name)?;
                if wanted.is_empty() {
                    output.members.splice(..0, found.into_iter().rev());
                    return Ok(true);
                }
                for name in wanted.iter().rev() {
                    match self.find(&found, name) {
                        Some(i) => output.members.insert(0, found.remove(i)),
                        None => missing(name)?,
                    }
                }
            }
            Command::Directory(name, wanted, to) => {
                let found = self.members(&name)?;
                let mut out: Box<dyn Write> = Box::new(bu_sys::stdout());
                if let Some(to) = to {
                    match File::create(OsStr::from_bytes(&to)) {
                        Ok(file) => out = Box::new(file),
                        Err(_) => {
                            let text = [&b"Can't open file "[..], &to, b"\n"].concat();
                            bu_sys::messages().lock().write_all(&text)?;
                        }
                    }
                }
                if wanted.is_empty() {
                    for m in &found {
                        self.list(&mut out, m, self.verbose)?;
                    }
                }
                for name in wanted.iter().rev() {
                    match self.find(&found, name) {
                        Some(i) => self.list(&mut out, &found[i], self.verbose)?,
                        None => missing(name)?,
                    }
                }
            }
            Command::Extract(names) => {
                let output = open.as_ref();
                let output = output.ok_or_else(|| stop(b"no open archive", b""))?;
                for name in names.iter().rev() {
                    let Some(i) = self.find(&output.members, name) else {
                        super::warning(&[b"can't find module file ", &name[..]].concat())?;
                        continue;
                    };
                    let m = &output.members[i];
                    show::extract(&mut None, m, &m.name, Path::new("."), self.preserve)?;
                    self.action(b'x', &m.name)?;
                }
            }
            Command::AddMod(names) => {
                let output = open.as_mut().ok_or_else(closed)?;
                let new = names.iter().map(|name| self.module(name));
                let new = new.collect::<Result<Vec<_>>>()?;
                output.members.splice(..0, new);
            }
            Command::Replace(names) => {
                let output = open.as_mut().ok_or_else(closed)?;
                for name in &names {
                    let there = self.find(&output.members, name).is_some();
                    if !there {
                        super::warning(&[b"can't find module file ", &name[..]].concat())?;
                    }
                    let new = self.module(name)?;
                    if !there {
                        output.members.push(new);
                        continue;
                    }
                    // Every member with the name is replaced. Neighbors become one.
                    let same = |m: &Member| m.name == new.name;
                    output.members.dedup_by(|b, a| same(a) && same(b));
                    for m in output.members.iter_mut().filter(|m| same(m)) {
                        *m = self.module(name)?;
                    }
                }
            }
            Command::Delete(names) => {
                let output = open.as_mut().ok_or_else(closed)?;
                for name in &names {
                    if self.find(&output.members, name).is_none() {
                        return Err(stop(b"can't find module file ", name));
                    }
                    output.members.retain(|m| m.name != self.key(name));
                }
            }
            Command::Clear => {
                if let Some(output) = open {
                    output.members.clear();
                }
            }
            Command::List => {
                let output = open.as_ref().ok_or_else(closed)?;
                let path = output.path.as_os_str().as_bytes();
                line(&[b"Current open archive is ", &super::shown(path)[..]].concat())?;
                for m in &output.members {
                    let stored = matches!(m.source, Source::Kept(..));
                    self.list(&mut bu_sys::stdout(), m, stored)?;
                }
                // In the reference too, the commands that follow say more.
                self.verbose = true;
            }
            Command::Save => {
                let output = open.take().ok_or_else(closed)?;
                let original = fs::metadata(&output.path).ok();
                if original.as_ref().is_some_and(fs::Metadata::is_dir) {
                    let is_dir = io::ErrorKind::IsADirectory.into();
                    return Err(Error::file(&output.path, is_dir));
                }
                self.store(&output.path, original.as_ref(), &mut None, &output.members)?;
            }
        }
        Ok(true)
    }

    /// Carry out the script on standard input.
    pub(super) fn script(mut self) -> Result<()> {
        // A script writes archives with the data in them, whatever -T says. An archive it
        // opens can have the only copy.
        self.thin = false;
        let mut input = io::stdin().lock();
        let mut open = None;
        let mut text = Vec::new();
        let mut row = Vec::new();
        for number in 1.. {
            text.clear();
            if input.read_until(b'\n', &mut text)? == 0 && row.is_empty() {
                break;
            }
            row.extend(tokens(&text));
            // A line that ends with a + of its own goes on in the next one.
            if text.ends_with(b"+\n") && row.pop_if(|t| *t == Token::Word(b"+".to_vec())).is_some()
            {
                continue;
            }
            let command = match parse(std::mem::take(&mut row)) {
                Ok(None) => continue,
                Ok(Some(command)) => command,
                Err(fault) => {
                    // The end of a line belongs to the next one, as in the reference.
                    let number = number + usize::from(matches!(fault, Fault::End));
                    let text = format!("Syntax error in archive script, line {number}");
                    return Err(Error(text.into_bytes(), FAILURE));
                }
            };
            if !self.command(command, &mut open)? {
                break;
            }
        }
        Ok(())
    }
}
