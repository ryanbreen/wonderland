//! Locale sources, locale(5): their files, sections, and `copy`.
use crate::charmap::{Charmap, Repertoire};
use crate::collate::Collate;
use crate::ctype::{self, garbage, Ctype, Translit};
use crate::fields::Fields;
use crate::lexer::{Lexer, Names, Token};
use crate::report::Report;
use bu_nls::format::{Category, CATEGORIES};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::rc::Rc;

/// A problem that ends the run, which has been reported.
#[derive(Debug)]
pub struct Fatal;

/// How many files may copy or include one another.
pub const MAX_DEPTH: usize = 32;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
const SYSTEM: &str = "/usr/share/i18n";

pub struct Context<'a> {
    pub charmap: &'a Charmap,
    pub repertoire: &'a Repertoire,
    pub report: &'a Report,
    /// The transliterations of the locales that others copy.
    pub translits: RefCell<HashMap<Vec<u8>, Rc<Translit>>>,
}

/// A whole file or input, up to a size that no source reaches.
pub fn read(mut from: impl Read) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    from.by_ref().take(MAX_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(io::Error::from(io::ErrorKind::FileTooLarge));
    }
    Ok(data)
}

/// Read a file by its path. A name without a slash that is not in the current directory
/// is then looked for in the `kind` folder of each directory of I18NPATH and of the system.
pub fn find(name: &[u8], kind: &str) -> io::Result<(PathBuf, Vec<u8>)> {
    let name = OsStr::from_bytes(name);
    let mut paths = vec![PathBuf::from(name)];
    let is_path = name.as_bytes().contains(&b'/');
    if !is_path {
        for dir in std::env::var_os("I18NPATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| !dir.as_os_str().is_empty())
        {
            paths.push(dir.join(kind).join(name));
            paths.push(dir.join(name));
        }
        paths.push(
            [OsStr::new(SYSTEM), OsStr::new(kind), name]
                .iter()
                .collect(),
        );
    }
    let mut result = Err(io::Error::from(io::ErrorKind::NotFound));
    for path in paths {
        match std::fs::File::open(&path).and_then(read) {
            Ok(data) => return Ok((path, data)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == io::ErrorKind::IsADirectory && !is_path => {}
            Err(e) => result = Err(e),
        }
    }
    result
}

impl<'a> Context<'a> {
    pub fn names<'b>(&'b self, translit: Option<&'b Translit>) -> Names<'b> {
        Names {
            charmap: self.charmap,
            repertoire: self.repertoire,
            translit,
        }
    }

    /// The same with another report.
    pub fn with<'b>(&'b self, report: &'b Report) -> Context<'b> {
        Context {
            charmap: self.charmap,
            repertoire: self.repertoire,
            report,
            translits: RefCell::default(),
        }
    }

    /// The transliterations of a locale that a category is copied from. What
    /// it says is written in them where the character map lacks a character,
    /// so a map that has them all needs none.
    pub fn translit(&self, name: &[u8]) -> Option<Rc<Translit>> {
        if self.charmap.is_complete() {
            return None;
        }
        if let Some(translit) = self.translits.borrow().get(name) {
            return Some(Rc::clone(translit));
        }
        let quiet = Report::silent();
        let translit = ctype::included(name, &self.with(&quiet), 0).unwrap_or_default();
        let translit = Rc::new(translit);
        self.translits
            .borrow_mut()
            .insert(name.to_vec(), Rc::clone(&translit));
        Some(translit)
    }

    pub fn open(&self, name: &[u8]) -> Result<(Vec<u8>, Vec<u8>), Fatal> {
        match find(name, "locales") {
            Ok((path, data)) => Ok((path.as_os_str().as_bytes().to_vec(), data)),
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                self.report.fatal(
                    [
                        b"cannot open locale definition file `",
                        name,
                        b"': ",
                        reason.as_bytes(),
                    ]
                    .concat(),
                );
                Err(Fatal)
            }
        }
    }

    /// The name after `copy`.
    pub fn copied(&self, lexer: &mut Lexer<'_>) -> Option<Vec<u8>> {
        let names = self.names(None);
        match lexer.next(&names) {
            Token::Text(Some(name), _) if !name.is_empty() => {
                lexer.finish_line(&names, garbage);
                Some(name)
            }
            _ => {
                lexer.error("expecting string argument for `copy'");
                lexer.skip_line();
                None
            }
        }
    }

    /// Read a category of another source with `section`.
    pub fn copy(
        &self,
        name: &[u8],
        category: Category,
        depth: usize,
        mut section: impl FnMut(&Self, &mut Lexer<'_>, usize) -> Result<(), Fatal>,
    ) -> Result<(), Fatal> {
        if depth >= MAX_DEPTH {
            self.report
                .fatal([b"locale `", name, b"' copies itself"].concat());
            return Err(Fatal);
        }
        let (file, data) = self.open(name)?;
        let mut lexer = Lexer::new(&file, &data[..], self.report);
        let mut found = false;
        self.sections(&mut lexer, |lexer, at| {
            if at != category {
                return Ok(false);
            }
            found = true;
            section(self, lexer, depth + 1).map(|_| true)
        })?;
        if !found {
            self.report.error(
                [
                    b"locale file `",
                    name,
                    b"', used in `copy' statement, has no ",
                    category.name.as_bytes(),
                    b" category",
                ]
                .concat(),
            );
        }
        Ok(())
    }

    /// Give each section of a source to `section`, which says whether it
    /// read it.
    pub fn sections(
        &self,
        lexer: &mut Lexer<'_>,
        mut section: impl FnMut(&mut Lexer<'_>, Category) -> Result<bool, Fatal>,
    ) -> Result<(), Fatal> {
        let names = self.names(None);
        loop {
            match lexer.next(&names) {
                Token::Eof => return Ok(()),
                Token::Eol => {}
                Token::Word(word) => match word.as_slice() {
                    b"escape_char" => match lexer.setting() {
                        Some(b) => lexer.escape = b,
                        None => lexer.error("bad argument"),
                    },
                    b"comment_char" => match lexer.setting() {
                        Some(b) => lexer.comment = b,
                        None => lexer.error("bad argument"),
                    },
                    b"repertoiremap" => lexer.skip_line(),
                    _ => match Category::named(&word) {
                        Some(category) => {
                            lexer.finish_line(&names, garbage);
                            if !section(lexer, category)? {
                                lexer.skip_section(&word);
                            }
                        }
                        None => outside(lexer),
                    },
                },
                _ => outside(lexer),
            }
        }
    }

    /// The rest of the line that ends a section.
    pub fn end(&self, lexer: &mut Lexer<'_>, category: Category) {
        let names = self.names(None);
        match lexer.next(&names) {
            Token::Word(name) if name == category.name.as_bytes() => {
                lexer.finish_line(&names, garbage)
            }
            Token::Eol | Token::Eof => {
                lexer.error(format!("{}: incomplete `END' line", category.name));
            }
            _ => {
                lexer.error(format!(
                    "{0}: definition does not end with `END {0}'",
                    category.name
                ));
                lexer.skip_line();
            }
        }
    }
}

fn outside(lexer: &mut Lexer<'_>) {
    lexer.error("syntax error: not inside a locale definition section");
    lexer.skip_line();
}

/// A locale that has been read.
#[derive(Default)]
pub struct Source {
    pub ctype: Ctype,
    pub collate: Collate,
    /// The other categories, in the order of `CATEGORIES`.
    pub fields: [Fields; 12],
    pub defined: [bool; 12],
}

impl Source {
    pub fn read(context: &Context<'_>, file: &[u8], data: &[u8]) -> Result<Self, Fatal> {
        let mut source = Self::default();
        // The strings of every category may need the transliterations, so
        // LC_CTYPE is read first. What is wrong outside it is said later.
        let mut lexer = Lexer::new(file, data, context.report);
        lexer.muted = true;
        context.sections(&mut lexer, |lexer, category| {
            if category.name != "LC_CTYPE" {
                return Ok(false);
            }
            lexer.muted = false;
            source.ctype.section(context, lexer, category, 0)?;
            lexer.muted = true;
            Ok(true)
        })?;
        let mut lexer = Lexer::new(file, data, context.report);
        let translit = &source.ctype.translit;
        context.sections(&mut lexer, |lexer, category| {
            let Some(at) = CATEGORIES.iter().position(|&c| c == category) else {
                return Ok(false);
            };
            source.defined[at] = true;
            match category.name {
                "LC_CTYPE" => return Ok(false),
                "LC_COLLATE" => source
                    .collate
                    .section(context, translit, lexer, category, 0)?,
                _ => {
                    // A second section takes the place of the first.
                    source.fields[at] = Fields::default();
                    source.fields[at].section(context, translit, lexer, category, 0)?
                }
            }
            Ok(true)
        })?;
        Ok(source)
    }
}
