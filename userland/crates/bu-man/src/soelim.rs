//! Replacing `.so` requests with the files they name (zsoelim(1)). A `.lf`
//! request before and after each file keeps a formatter's messages right.
use crate::{command, page};
use bu_roff::Reach;
use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// How deep files may include each other.
const DEPTH: usize = 10;

/// Why the text of a page has no end.
pub enum Endless {
    /// Too many files are open inside one another.
    Deep,
    /// The files hold too much text.
    Large,
}

impl Endless {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Deep => "too many nested .so requests",
            Self::Large => "its .so requests make a page over 64 MiB",
        }
    }
}

pub struct Expander<'a> {
    pub command: &'a str,
    /// Look for each name from the current directory first.
    pub here: bool,
    /// The hierarchies to search, in order. A name without a slash is that of
    /// a page in the directory of its section.
    pub hierarchies: Vec<PathBuf>,
    /// The directory in which any name is looked up last.
    pub root: Option<PathBuf>,
    /// The files that the text may name.
    pub reach: Reach,
}

fn control<'a>(line: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    line.strip_prefix(b".")?.strip_prefix(name)
}

fn word(text: &[u8]) -> &[u8] {
    text.trim_ascii()
        .split(|b| b.is_ascii_whitespace())
        .next()
        .unwrap_or_default()
}

impl Expander<'_> {
    fn warn(&self, name: &[u8], line: usize, text: &str) {
        let place = format!(":{line}: {text}");
        command::report(self.command, &command::message(&[name, place.as_bytes()]));
    }

    /// Append `text`, the contents of `name`, to `out`.
    pub fn expand(&self, name: &OsStr, text: &[u8], out: &mut Vec<u8>) -> Result<(), Endless> {
        self.level(name, text, out, 1)
    }

    fn level(
        &self,
        name: &OsStr,
        text: &[u8],
        out: &mut Vec<u8>,
        depth: usize,
    ) -> Result<(), Endless> {
        let mut name: OsString = name.to_owned();
        let mut line = 1;
        let mark = |out: &mut Vec<u8>, line: usize, name: &OsStr| {
            out.extend_from_slice(format!(".lf {line} ").as_bytes());
            out.extend_from_slice(name.as_bytes());
            out.push(b'\n');
        };
        let mut lines = text.split(|&b| b == b'\n').peekable();
        // man(1) looks for a preprocessor or coding comment on the first
        // line, so one stays there.
        if depth == 1 && (text.starts_with(b"'\\\"") || text.starts_with(b".\\\"")) {
            let first = lines.next().unwrap_or_default();
            out.extend_from_slice(first);
            out.push(b'\n');
            line = 2;
        }
        mark(out, line, &name);
        // The limit is for text that files put together.
        let mut joined = depth > 1;
        let large = |name: &OsStr, line| {
            let problem = "the page and the files that it includes hold too much text";
            self.warn(name.as_bytes(), line, problem);
            Err(Endless::Large)
        };
        let mut definition = false;
        while let Some(row) = lines.next() {
            if row.is_empty() && lines.peek().is_none() {
                break;
            }
            line += 1;
            let mut keep = true;
            if definition {
                definition = !row.starts_with(b"..");
            } else if let Some(rest) = control(row, b"de") {
                definition =
                    rest.first().is_some_and(u8::is_ascii_whitespace) && !word(rest).is_empty();
            } else if let Some(rest) = control(row, b"lf") {
                let mut words = rest.trim_ascii().splitn(2, u8::is_ascii_whitespace);
                let number = words
                    .next()
                    .and_then(|w| std::str::from_utf8(w).ok())
                    .and_then(|w| w.parse().ok());
                if let Some(number) = number {
                    line = number;
                    if let Some(new) = words.next().map(word).filter(|w| !w.is_empty()) {
                        name = OsStr::from_bytes(new).to_owned();
                    }
                }
            } else if let Some(rest) = control(row, b"so") {
                let target = word(rest);
                keep = false;
                if target.is_empty() {
                    self.warn(
                        name.as_bytes(),
                        line - 1,
                        "warning: newline in .so request, ignoring",
                    );
                    out.push(b'\n');
                } else if depth == DEPTH {
                    self.warn(
                        name.as_bytes(),
                        line - 1,
                        ".so requests nested too deeply or are recursive",
                    );
                    return Err(Endless::Deep);
                } else {
                    let target = OsStr::from_bytes(target);
                    match self.included(target) {
                        Ok(text) => {
                            if out.len() + text.len() > page::MOST {
                                return large(&name, line - 1);
                            }
                            joined = true;
                            self.level(target, &text, out, depth + 1)?;
                            mark(out, line, &name);
                        }
                        Err(e) => {
                            self.cannot_open(target, &e);
                            self.warn(name.as_bytes(), line - 1, "warning: failed .so request");
                            out.extend_from_slice(b".so ");
                            out.extend_from_slice(target.as_bytes());
                            out.push(b'\n');
                        }
                    }
                }
            }
            if keep {
                if joined && out.len() + row.len() >= page::MOST {
                    return large(&name, line - 1);
                }
                out.extend_from_slice(row);
                out.push(b'\n');
            }
        }
        Ok(())
    }

    /// The contents of a file that a request names.
    fn included(&self, name: &OsStr) -> io::Result<Vec<u8>> {
        let path = Path::new(name);
        let page = !name.as_bytes().contains(&b'/');
        let here = self.here.then(|| page::find(path));
        let hierarchies = self.hierarchies.iter().map(|root| match page {
            true => page::in_section(root, name),
            false => page::find(&root.join(path)),
        });
        let last = self.root.iter().map(|root| page::find(&root.join(path)));
        let mut problem = io::Error::from(io::ErrorKind::NotFound);
        for found in here.into_iter().chain(hierarchies).chain(last) {
            let opened = found.and_then(|file| {
                bu_roff::regular(&file)?;
                Ok((self.reach.open(&file)?, file))
            });
            match opened {
                Ok((open, file)) => return page::read_open(open, &file),
                // One that cannot be read says more than one that is missing.
                Err(e) if problem.kind() == io::ErrorKind::NotFound => problem = e,
                Err(_) => (),
            }
        }
        Err(problem)
    }

    pub fn cannot_open(&self, name: &OsStr, error: &io::Error) {
        let reason = bu_diag::file_error(error);
        command::report(
            self.command,
            &command::message(&[b"can't open ", name.as_bytes(), b": ", reason.as_bytes()]),
        );
    }
}
