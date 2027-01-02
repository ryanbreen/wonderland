//! What 'errorformat' says of the output of a compiler: Vim's reference manual, quickfix.txt,
//! error-file-format and quickfix-directory-stack. What a line changes in the lines after it is
//! measured.
use super::{builtin::path_of, files::expanded, Editor, Pattern, Result};
use bu_bytes::find_byte;
use std::rc::Rc;

/// The format that errorformat has at first: a file that is included from another one, the
/// folders that make enters and leaves, and a file with its line, with or without a column.
pub(crate) const USUAL: &str = concat!(
    r"%-GIn file included from %.%#,",
    r"%-G%*[ ]from %f:%l%.%#,",
    r"%Dmake: Entering directory '%f',",
    r"%Dmake[%*\d]: Entering directory '%f',",
    r"%Xmake: Leaving directory '%f',",
    r"%Xmake[%*\d]: Leaving directory '%f',",
    r"%-Gmake: *** %.%#,",
    r"%-Gmake[%*\d]: *** %.%#,",
    r"%f:%l:%c: %m,",
    r"%f:%l:%c:%m,",
    r"%f:%l: %m,",
    r"%f:%l:%m",
);

const TOO_MANY: &str = "E372: Too many %%s in format string";
const UNEXPECTED: &str = "E373: Unexpected %%s in format string";
const NO_BRACKET: &str = "E374: Missing ] in format string";
const UNSUPPORTED: &str = "E375: Unsupported %%s in format string";
const BAD_PREFIX: &str = "E376: Invalid %%s in format string prefix";
const BAD: &str = "E377: Invalid %%s in format string";
const NOTHING: &str = "E378: 'errorformat' contains no pattern";
const NO_FOLDER: &str = "E379: Missing or empty directory name";

/// What the letters in a format find.
const ITEMS: &[u8; 14] = b"fbnlectmrpvsok";
/// The ones that a format cannot have which finds no error.
const ONLY_ERRORS: &[u8] = b"blectnmk";
/// What a format can start with to say what its line is.
const PREFIXES: &[u8] = b"DXAEWINCZGOPQ";
/// Vim's reference manual: only so much of a line counts.
const LONGEST: usize = 4095;

/// One of the formats.
#[derive(Clone)]
pub(crate) struct Format {
    /// The letter that says what the line is, or 0, and the sign in front of it.
    prefix: u8,
    sign: u8,
    /// The formats before this one have no turn at the next line.
    again: bool,
    pattern: Rc<Pattern>,
    /// The letters, in the order of their groups.
    items: Vec<u8>,
}

/// What the lines before say about the next one.
#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    /// A message can go on, and it is one that nobody wants.
    goes_on: bool,
    ignored: bool,
    /// The folders that make is in, the innermost one last.
    folders: Vec<Vec<u8>>,
    files: Vec<Vec<u8>>,
    /// The format that is tried first.
    first: usize,
}

/// What a line says.
#[derive(Clone, Debug)]
pub(crate) struct Said {
    pub file: Vec<u8>,
    pub buffer: Option<usize>,
    pub line: i64,
    pub end_line: i64,
    pub col: i32,
    pub end_col: i32,
    /// The column is one of the screen.
    pub on_screen: bool,
    pub number: i32,
    pub kind: u8,
    pub pattern: Vec<u8>,
    pub module: Vec<u8>,
    pub text: Vec<u8>,
    pub valid: bool,
}
impl Default for Said {
    fn default() -> Self {
        Self {
            file: Vec::new(),
            buffer: None,
            line: 0,
            end_line: 0,
            col: 0,
            end_col: 0,
            on_screen: false,
            number: -1,
            kind: 0,
            pattern: Vec::new(),
            module: Vec::new(),
            text: Vec::new(),
            valid: false,
        }
    }
}

/// What becomes of a line.
#[derive(Clone, Debug)]
pub(crate) enum Made {
    Nothing,
    Entry(Said),
    /// It belongs to the entry before it.
    More(Said),
}

/// The formats of a text, up to each comma without a backslash.
fn parts(text: &[u8]) -> Vec<&[u8]> {
    let (mut parts, mut start, mut at) = (Vec::new(), 0, 0);
    while at < text.len() {
        match text[at] {
            b'\\' => at += 1,
            b',' => {
                parts.push(&text[start..at]);
                let blanks = text[at + 1..].iter().take_while(|b| **b == b' ').count();
                start = at + 1 + blanks;
                at = start;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// A format as a pattern, before that is compiled.
struct Spelled {
    prefix: u8,
    sign: u8,
    again: bool,
    pattern: Vec<u8>,
    items: Vec<u8>,
}

/// Read a format. An error is about the letter with it.
fn spelled(text: &[u8]) -> std::result::Result<Spelled, (&'static str, Option<u8>)> {
    let mut made = Spelled {
        prefix: 0,
        sign: 0,
        again: false,
        pattern: b"^".to_vec(),
        items: Vec::new(),
    };
    let mut at = 0;
    while let Some(&b) = text.get(at) {
        at += 1;
        match b {
            b'\\' => {
                made.pattern.extend(text.get(at));
                at += 1;
                continue;
            }
            b'%' => {}
            _ => {
                if b".*^$~[".contains(&b) {
                    made.pattern.push(b'\\');
                }
                made.pattern.push(b);
                continue;
            }
        }
        let starts = at == 1;
        let letter = text.get(at).copied();
        at += 1;
        match letter {
            Some(item) if ITEMS.contains(&item) => {
                if made.items.contains(&item) {
                    return Err((TOO_MANY, letter));
                }
                let of_file = b"OPQ".contains(&made.prefix);
                let of_folder = b"DX".contains(&made.prefix);
                let wrong = match item {
                    b'r' => made.prefix == 0 || !of_file,
                    item => (of_file || of_folder) && ONLY_ERRORS.contains(&item),
                };
                if wrong {
                    return Err((UNEXPECTED, letter));
                }
                made.items.push(item);
                made.pattern.extend_from_slice(b"\\(");
                made.pattern.extend_from_slice(match (item, text.get(at)) {
                    (b'f', Some(b'%' | b'\\')) => b"\\f\\+",
                    (b'f', _) => b".\\{-1,}",
                    (b'm' | b's' | b'o', _) => b".\\+",
                    (b'r', _) => b".*",
                    (b'p', _) => b"[-\t .]*",
                    (b't', _) => b".",
                    _ => b"\\d\\+",
                });
                made.pattern.extend_from_slice(b"\\)");
            }
            Some(b'*') => {
                match text.get(at) {
                    Some(b'[') => {
                        let mut end = at + 1;
                        if text.get(end) == Some(&b'^') {
                            end += 1;
                        }
                        if text.get(end) == Some(&b']') {
                            end += 1;
                        }
                        let close = find_byte(text.get(end..).unwrap_or_default(), b']');
                        let Some(close) = close.or((end >= text.len()).then_some(0)) else {
                            return Err((NO_BRACKET, None));
                        };
                        let end = (end + close + 1).min(text.len());
                        made.pattern.extend_from_slice(&text[at..end]);
                        at = end;
                    }
                    Some(b'\\') => {
                        made.pattern.push(b'\\');
                        made.pattern.extend(text.get(at + 1));
                        at += 2;
                    }
                    letter => return Err((UNSUPPORTED, letter.copied())),
                }
                made.pattern.extend_from_slice(b"\\+");
            }
            Some(b'#') => made.pattern.push(b'*'),
            Some(b'>') => made.again = true,
            Some(b @ (b'%' | b'\\' | b'.' | b'^' | b'$' | b'~' | b'[')) => made.pattern.push(b),
            letter if starts => {
                let sign = letter.filter(|b| matches!(b, b'+' | b'-'));
                let letter = match sign {
                    Some(_) => text.get(at).copied(),
                    None => letter,
                };
                at += usize::from(sign.is_some());
                match letter {
                    Some(prefix) if PREFIXES.contains(&prefix) => made.prefix = prefix,
                    letter => return Err((BAD_PREFIX, letter)),
                }
                made.sign = sign.unwrap_or(0);
            }
            letter => return Err((BAD, letter)),
        }
    }
    made.pattern.push(b'$');
    Ok(made)
}

/// A number as far as it fits.
fn number(text: &[u8]) -> i64 {
    let digits = text.iter().filter(|b| b.is_ascii_digit());
    digits.fold(0, |sum: i64, b| {
        sum.saturating_mul(10).saturating_add(i64::from(b - b'0'))
    })
}

/// The column after a text of blanks and signs, from 1.
fn pointed(text: &[u8]) -> i32 {
    let end = text.iter().fold(0usize, |at, b| match b {
        b'\t' => (at / 8 + 1) * 8,
        _ => at + 1,
    });
    i32::try_from(end + 1).unwrap_or(i32::MAX)
}

fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let sign = if folder.ends_with(b"/") { "" } else { "/" };
    [folder, sign.as_bytes(), name].concat()
}

impl State {
    /// Vim's reference manual, quickfix-directory-stack.
    fn enter(&mut self, name: Vec<u8>) {
        if name.starts_with(b"/") {
            self.folders.push(name);
            return;
        }
        let there = |folder: &Vec<u8>| path_of(&join(folder, &name)).is_dir();
        match self.folders.iter().rposition(there) {
            Some(at) => {
                let inner = join(&self.folders[at], &name);
                self.folders.truncate(at + 1);
                self.folders.push(inner);
            }
            None => {
                self.folders.clear();
                self.folders.push(name);
            }
        }
    }
    /// The file that a name stands for. Measured: the folders where it was looked for in vain
    /// do not count any more, except the one that make is in. None if it is in none of them.
    fn found(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name.starts_with(b"/") || self.folders.is_empty() {
            return Some(name.to_vec());
        }
        let there = |folder: &Vec<u8>| path_of(&join(folder, name)).exists();
        let last = self.folders.len() - 1;
        let at = self.folders.iter().rposition(there);
        if at == Some(last) {
            return Some(join(&self.folders[last], name));
        }
        self.folders.drain(at.map_or(0, |at| at + 1)..last);
        at.map(|at| join(&self.folders[at], name))
    }
}

impl Editor {
    /// Compile the formats of an option.
    pub(crate) fn formats_of(&mut self, text: &[u8]) -> Result<Vec<Format>> {
        if text.is_empty() {
            return Err(NOTHING);
        }
        let mut formats = Vec::new();
        let parts = parts(text);
        for (at, part) in parts.iter().enumerate() {
            let made = spelled(part).map_err(|(error, letter)| {
                // Measured: what comes after the format is named too.
                let letter =
                    letter.or((at + 1 < parts.len() || text.ends_with(b",")).then_some(b','));
                self.detail = letter.into_iter().collect();
                match (error, letter) {
                    (UNSUPPORTED, None) => "E375: Unsupported %",
                    (BAD_PREFIX, None) => "E376: Invalid %",
                    (BAD, None) => "E377: Invalid %",
                    (error, _) => error,
                }
            })?;
            formats.push(Format {
                prefix: made.prefix,
                sign: made.sign,
                again: made.again,
                pattern: Rc::new(self.compile_with(&made.pattern, Some(true), true)?),
                items: made.items,
            });
        }
        Ok(formats)
    }
    /// What a format finds in a line, and the rest of the line, if it fits.
    fn fits_format(&self, format: &Format, line: &[u8]) -> Result<Option<(Said, Vec<u8>)>> {
        let Some(found) = format.pattern.find_text(line, 0)? else {
            return Ok(None);
        };
        let group = |at: usize| {
            let (from, to) = found.groups.get(at + 1).copied().flatten()?;
            line.get(from.col..to.col)
        };
        // Measured: a number goes on after what the format takes of it.
        let digits = |at: usize| {
            let (from, _) = found
                .groups
                .get(at + 1)
                .copied()
                .flatten()
                .unwrap_or_default();
            let rest = line.get(from.col..).unwrap_or_default();
            number(&rest[..rest.iter().take_while(|b| b.is_ascii_digit()).count()])
        };
        let mut said = Said::default();
        let mut rest = Vec::new();
        let mut by_eye = None;
        for (at, item) in format.items.iter().enumerate() {
            let text = group(at).unwrap_or_default();
            match item {
                b'f' => said.file = expanded(text.trim_ascii_start()),
                b'b' => {
                    let number = usize::try_from(digits(at) as i32).unwrap_or(0);
                    if self.name_of(number).is_none() {
                        return Ok(None);
                    }
                    said.buffer = Some(number);
                }
                b'n' => said.number = digits(at) as i32,
                b'l' => said.line = digits(at),
                b'e' => said.end_line = digits(at),
                b'c' => said.col = digits(at) as i32,
                b'k' => said.end_col = digits(at) as i32,
                b't' => said.kind = text.first().copied().unwrap_or(0),
                b'm' => said.text = text.to_vec(),
                b'o' => said.module = text.to_vec(),
                b's' => said.pattern = [b"^\\V", text, b"\\$"].concat(),
                b'r' => rest = text.trim_ascii_start().to_vec(),
                b'p' => by_eye = by_eye.or(Some(pointed(text))),
                // A column of the screen counts before the other one.
                _ => by_eye = Some(digits(at) as i32),
            }
        }
        if let Some(col) = by_eye {
            (said.col, said.on_screen) = (col, true);
        }
        Ok(Some((said, rest)))
    }
    /// Read a line of the output, after the ones that `state` knows.
    pub(crate) fn read_output(
        &mut self,
        formats: &[Format],
        state: &mut State,
        line: &[u8],
    ) -> Result<Made> {
        let line = &line[..line.len().min(LONGEST)];
        let whole = |text: &[u8]| Said {
            text: text.to_vec(),
            ..Said::default()
        };
        // What is left of the line after the names of files in it, and the sign of the last.
        let mut left: Option<(Vec<u8>, u8, Said)> = None;
        loop {
            let text = left.as_ref().map_or(line, |(rest, ..)| rest);
            let from = std::mem::take(&mut state.first);
            let mut fits = None;
            for (at, format) in formats.iter().enumerate().skip(from) {
                let of_file = b"OPQ".contains(&format.prefix);
                if left.is_some() && !of_file {
                    continue;
                }
                let Some((said, rest)) = self.fits_format(format, text)? else {
                    continue;
                };
                // Measured: a file that is not there is no name of one.
                let missing = |name: &[u8]| !name.is_empty() && !path_of(name).exists();
                let goes_on = !b"CZ".contains(&format.prefix) || state.goes_on;
                if of_file && missing(&said.file) || !goes_on {
                    continue;
                }
                fits = Some((at, said, rest));
                break;
            }
            let Some((at, mut said, rest)) = fits else {
                (state.goes_on, state.ignored) = match left {
                    Some(_) => (state.goes_on, false),
                    None => (false, false),
                };
                let text = text.to_vec();
                return Ok(Made::Entry(Said {
                    text,
                    ..left.map(|(.., said)| said).unwrap_or_default()
                }));
            };
            let format = &formats[at];
            if format.again {
                state.first = at;
            }
            match format.prefix {
                b'O' | b'P' | b'Q' => {
                    match format.prefix {
                        b'P' if !said.file.is_empty() => {
                            state.files.push(std::mem::take(&mut said.file))
                        }
                        b'Q' => drop(state.files.pop()),
                        _ => {}
                    }
                    let shorter = rest.len() < text.len();
                    if shorter && !rest.is_empty() {
                        left = Some((rest, format.sign, said));
                        continue;
                    }
                    state.ignored = format.sign == b'-';
                    return Ok(match format.sign {
                        b'-' => Made::Nothing,
                        b'+' => Made::Entry(whole(line)),
                        _ => Made::Entry(Said {
                            text: rest,
                            file: Vec::new(),
                            ..said
                        }),
                    });
                }
                b'D' | b'X' => {
                    if format.prefix == b'X' {
                        state.folders.pop();
                    } else if said.file.is_empty() {
                        return Err(NO_FOLDER);
                    } else {
                        state.enter(std::mem::take(&mut said.file));
                    }
                    (said.text, said.file) = (line.to_vec(), Vec::new());
                    return Ok(Made::Entry(said));
                }
                b'C' | b'Z' => {
                    let ignored = state.ignored;
                    if format.prefix == b'Z' {
                        (state.goes_on, state.ignored) = (false, false);
                    }
                    if ignored {
                        return Ok(Made::Nothing);
                    }
                    if format.sign == b'+' {
                        said.text = line.to_vec();
                    }
                    if !said.file.is_empty() {
                        said.file = state.found(&said.file).unwrap_or(said.file);
                    }
                    return Ok(Made::More(said));
                }
                prefix => {
                    state.goes_on |= !matches!(prefix, 0 | b'G');
                    state.ignored = format.sign == b'-';
                    if state.ignored {
                        return Ok(Made::Nothing);
                    }
                    if said.kind == 0 && b"EWIN".contains(&prefix) {
                        said.kind = prefix;
                    }
                    if format.sign == b'+' {
                        said.text = line.to_vec();
                    }
                    if !said.file.is_empty() {
                        said.file = state.found(&said.file).unwrap_or(said.file);
                    } else if let (Some(file), None) = (state.files.last().cloned(), said.buffer) {
                        said.file = state.found(&file).unwrap_or_default();
                    }
                    said.valid = true;
                    return Ok(Made::Entry(said));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;

    fn next(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 16) as usize
    }

    /// Formats and lines come from scripts, compilers, and files of others.
    #[test]
    fn no_format_and_no_line_is_too_much() {
        let pieces: Vec<&[u8]> = [
            "%", "%f", "%l", "%m", "%r", "%O", "%P", "%Q", "%-", "%+", "%A", "%C", "%Z", "%>",
            "%D", "%X", "%*[", "^", "]", "\\", "%*\\d", "%.%#", ",", "(", ")", ":", " ", "%p",
            "\u{e9}", "%G", "%t", "%b", "%s", "%o", "a",
        ]
        .iter()
        .map(|piece| piece.as_bytes())
        .collect();
        let mut editor = Editor::new(Options::default());
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let mut read = 0;
        for _ in 0..4000 {
            let mut make = |most: usize| -> Vec<u8> {
                let count = next(&mut seed) % most;
                (0..count)
                    .flat_map(|_| pieces[next(&mut seed) % pieces.len()].to_vec())
                    .collect()
            };
            let text = make(14);
            let lines: Vec<_> = (0..6).map(|_| make(9)).collect();
            let Ok(formats) = editor.formats_of(&text) else {
                continue;
            };
            let mut state = State::default();
            for line in lines {
                read += usize::from(editor.read_output(&formats, &mut state, &line).is_ok());
            }
        }
        assert!(read > 1000, "{read}");
    }
    #[test]
    fn a_rest_that_does_not_get_shorter_ends_the_line() {
        let mut editor = Editor::new(Options::default());
        let formats = editor.formats_of(b"%O%r").unwrap_or_default();
        let made = editor.read_output(&formats, &mut State::default(), b"abc");
        assert!(matches!(made, Ok(Made::Entry(said)) if said.text == b"abc"));
    }
}
