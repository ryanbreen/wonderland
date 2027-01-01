//! The indent of Lisp: the options lisp, lispwords, and lispoptions of Vim's reference manual,
//! options.txt. That says "Lisp standards (well, sort of)"; what it comes to is measured.
use crate::{columns::Columns, settings, Editor};

/// What lispwords is at first.
pub(crate) const WORDS: &[u8] = b"defun,define,defmacro,set!,lambda,if,case,let,flet,let*,\
    letrec,do,do*,define-syntax,let-syntax,letrec-syntax,destructuring-bind,defpackage,\
    defparameter,defstruct,deftype,defvar,do-all-symbols,do-external-symbols,do-symbols,dolist,\
    dotimes,ecase,etypecase,eval-when,labels,macrolet,multiple-value-bind,multiple-value-call,\
    multiple-value-prog1,multiple-value-setq,prog1,progv,typecase,unless,unwind-protect,when,\
    with-input-from-string,with-open-file,with-open-stream,with-output-to-string,\
    with-package-iterator,define-condition,handler-bind,handler-case,restart-bind,restart-case,\
    with-simple-restart,store-value,use-value,muffle-warning,abort,continue,with-slots,\
    with-slots*,with-accessors,with-accessors*,defclass,defmethod,print-unreadable-object";

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// Step over one byte of a line, or over the one after a backslash or a text in quotation marks
/// with it. A mark without another one on the line is none.
fn step(line: &[u8], at: usize, quotes: bool) -> usize {
    match line[at] {
        b'\\' => at + 2,
        b'"' if quotes => {
            let mut at = at + 1;
            while line.get(at).is_some_and(|b| *b != b'"') {
                at += 1 + usize::from(line[at] == b'\\');
            }
            at + 1
        }
        _ => at + 1,
    }
    .min(line.len())
}
/// Whether the quotation marks of a line come in pairs.
fn is_paired(line: &[u8]) -> bool {
    let (mut at, mut count) = (0, 0);
    while let Some(&b) = line.get(at) {
        count += usize::from(b == b'"');
        at += 1 + usize::from(b == b'\\');
    }
    count % 2 == 0
}

/// The lists that a line ends of the lines before it, and where it starts some that are still
/// open at its end.
fn lists(line: &[u8]) -> (usize, Vec<usize>) {
    let quotes = is_paired(line);
    let (mut ends, mut open, mut at) = (0, Vec::new(), 0);
    while let Some(&b) = line.get(at) {
        match b {
            b';' => break,
            b'(' | b'[' => open.push(at),
            b')' | b']' if open.pop().is_none() => ends += 1,
            _ => {}
        }
        at = step(line, at, quotes);
    }
    (ends, open)
}

/// The column of what comes next in a list that starts somewhere in a line.
fn column_in(line: &[u8], start: usize, columns: Columns, words: &[Vec<u8>]) -> usize {
    let width = |at: usize| columns.width(&line[..at]);
    let after = |at: usize| at + line[at..].iter().take_while(|b| blank(b)).count();
    let inside = &line[start + 1..];
    let word = &inside[..inside.iter().position(blank).unwrap_or(inside.len())];
    if words.iter().any(|known| known == word && !word.is_empty()) {
        return width(start) + 2;
    }
    let first = after(start + 1);
    let Some(&b) = line.get(first) else {
        return width(first);
    };
    // Values stand below each other.
    if b.is_ascii_digit() || b"\"'#".contains(&b) {
        return width(first);
    }
    // Arguments stand below the first one.
    let quotes = is_paired(line);
    let (mut at, mut depth) = (first, 0_usize);
    while let Some(&b) = line.get(at) {
        match b {
            b';' => break,
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            _ if blank(&b) && depth == 0 => break,
            _ => {}
        }
        at = step(line, at, quotes);
    }
    let second = after(at);
    match line.get(second) {
        Some(b) if *b != b';' => width(second),
        _ if matches!(b, b'(' | b'[') => width(start) + 1,
        _ => width(start) + 2,
    }
}

/// The indent of a line of Lisp, where `line` has the ones before it.
fn indent<'a>(
    row: usize,
    line: impl Fn(usize) -> &'a [u8],
    columns: Columns,
    words: &[Vec<u8>],
) -> usize {
    // How many of the lists above end before the line.
    let mut ended = 0;
    // The indent of the last one that starts where this one does.
    let mut beside = None;
    for above in (1..row).rev() {
        let line = line(above);
        let blanks = line.iter().take_while(|b| blank(b)).count();
        if blanks == line.len() {
            continue;
        }
        let (ends, open) = lists(line);
        if beside.is_none() && open.len() == ends + ended {
            beside = Some(columns.width(&line[..blanks]));
        }
        // Outside all lists there is no indent, so that one of 0 needs no list.
        if beside == Some(0) {
            break;
        }
        if open.len() > ended {
            let column = || column_in(line, open[open.len() - 1 - ended], columns, words);
            return beside.unwrap_or_else(column);
        }
        ended = ends + ended - open.len();
    }
    0
}

impl Editor {
    /// The indent that Lisp has for a line, where `new` has the lines from `from` on.
    pub fn lisp_indent(&self, row: usize, from: usize, new: &[crate::Text]) -> usize {
        let words = settings::items(self.value("lispwords"));
        let columns = Columns {
            tabstop: self.num("tabstop").max(1),
            list: false,
        };
        let line = |row: usize| match row.checked_sub(from).and_then(|at| new.get(at)) {
            Some(line) => &line[..],
            None => self.buffer.line(row).unwrap_or_default(),
        };
        indent(row, line, columns, &words)
    }
    /// Whether lines have the indent of Lisp, and not one that an expression says.
    pub fn is_lisp(&self) -> bool {
        let asks = self.value("lispoptions") == b"expr:1" && !self.value("indentexpr").is_empty();
        self.flag("lisp") && !asks
    }
}
