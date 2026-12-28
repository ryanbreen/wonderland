//! Languages that are words, texts in quotation marks, and comments with two ends.
use super::{is_blank, is_word, markup, words, Scan};

/// A comment with two ends, and what a text or a macro that goes on in the next line is in.
pub(super) const COMMENT: u8 = 1;
const TEXT: u8 = 2;
const MACRO: u8 = 3;
const RAW: u8 = 4;
const CHAR: u8 = 5;
const OFF: u8 = 6;

impl Scan<'_> {
    /// A word, by the table of a language. Returns its bytes and what the table says.
    fn word(&mut self, language: usize) -> (usize, usize, u8) {
        let (from, to) = (self.at, self.word_end(self.at));
        let kind = self.kind_of(language, &self.s[from..to]);
        (from, to, kind)
    }
    /// The next byte that is no blank, after a place.
    pub(super) fn next_after(&self, at: usize) -> u8 {
        let at = self.find(at, |b| !is_blank(b));
        self.s.get(at).copied().unwrap_or(0)
    }
    /// How long a part such as %-10s is that printf puts something in for, or 0.
    fn format_length(&self) -> usize {
        let rest = self.rest();
        if rest.get(1) == Some(&b'%') {
            return 2;
        }
        let flags = |b: &&u8| b"-+ #'0123456789.*".contains(b);
        let mut at = 1 + rest[1..].iter().take_while(flags).count();
        at += rest[at..]
            .iter()
            .take_while(|b| b"hlLjzt".contains(b))
            .count();
        match rest.get(at) {
            Some(b) if b"diouxXeEfFgGaAcspnm".contains(b) => at + 1,
            _ => 0,
        }
    }
    /// The rest of a text of C, whose formats and escapes stand out. A backslash at the end
    /// takes it on to the next line.
    fn text_of_c(&mut self) {
        loop {
            let next = self.find(self.at, |b| matches!(b, b'"' | b'\\' | b'%'));
            self.to(next, b'S');
            match self.peek(0) {
                b'"' => {
                    self.put(1, b'S');
                    return self.pop();
                }
                b'\\' if self.at + 1 == self.s.len() => return self.put(1, b'S'),
                b'\\' => self.put(self.escape(), b'h'),
                b'%' => match self.format_length() {
                    0 => self.put(1, b'S'),
                    length => self.put(length, b'h'),
                },
                _ => return self.pop(),
            }
        }
    }
    /// Where a line of a macro has a comment, or its end.
    fn end_of_code(&self, from: usize) -> usize {
        self.spend(self.s.len() - from.min(self.s.len()));
        let mut quote = 0;
        let mut at = from;
        while at < self.s.len() {
            match self.s[at] {
                b'\\' => at += 1,
                b @ (b'"' | b'\'') if quote == 0 => quote = b,
                b if b == quote => quote = 0,
                b'/' if quote == 0 && matches!(self.s.get(at + 1), Some(b'/' | b'*')) => {
                    return at;
                }
                _ => {}
            }
            at += 1;
        }
        self.s.len()
    }
    /// A line of the preprocessor. Returns whether it is one.
    fn directive(&mut self) -> bool {
        let start = self.find(self.at, |b| !is_blank(b));
        if self.s.get(start) != Some(&b'#') {
            return false;
        }
        let from = self.find(start + 1, |b| !is_blank(b));
        let to = self.word_end(from);
        self.at = start;
        match &self.s[from..to] {
            b"include" | b"import" | b"include_next" => {
                self.to(to, b'i');
                self.blanks();
                let end = match self.peek(0) {
                    b'<' => self
                        .find_text(self.at, b">")
                        .map_or(self.s.len(), |at| at + 1),
                    b'"' => self
                        .find_text(self.at + 1, b"\"")
                        .map_or(self.s.len(), |at| at + 1),
                    _ => return true,
                };
                self.to(end, b'S');
            }
            b"define" | b"undef" => {
                self.push(MACRO);
                self.body_of_macro();
            }
            b"if" if self.s[to..].trim_ascii() == b"0" => {
                self.to(to, b'p');
                self.to(self.s.len(), b'p');
                self.push(OFF);
            }
            b"if" | b"ifdef" | b"ifndef" | b"elif" | b"elifdef" | b"elifndef" => {
                self.to(self.end_of_code(to), b'p');
            }
            b"else" | b"endif" => self.to(to, b'p'),
            b"pragma" | b"error" | b"warning" | b"line" => self.to(self.s.len(), b'P'),
            _ => self.to(to, b'E'),
        }
        true
    }
    fn body_of_macro(&mut self) {
        let end = self.end_of_code(self.at);
        while self.at < end {
            let c = self.peek(0);
            match c {
                b'"' => {
                    self.put(1, b'S');
                    self.push(TEXT);
                    self.text_of_c();
                }
                b'0'..=b'9' => {
                    let (to, float) = self.number();
                    self.to(to, if float { b'F' } else { b'N' });
                }
                _ if is_word(c) => {
                    let (_, to, kind) = self.word(words::C);
                    self.to(to, if kind > 0 { kind } else { b'M' });
                }
                b'\'' => self.character(),
                _ => self.put(1, b'M'),
            }
        }
        if !self.s.ends_with(b"\\") {
            self.pop();
        }
    }
    fn character(&mut self) {
        let escaped = self.peek(1) == b'\\';
        let end = match escaped {
            true => {
                self.at += 1;
                let end = self.at + self.escape();
                self.at -= 1;
                end
            }
            false => {
                self.at
                    + 1
                    + self.rest()[1..]
                        .iter()
                        .take_while(|b| **b >= 128)
                        .count()
                        .max(1)
            }
        };
        match self.s.get(end) {
            Some(b'\'') => self.to(end + 1, if escaped { b'h' } else { b'H' }),
            _ => self.at += 1,
        }
    }
}

pub(super) fn c(scan: &mut Scan) {
    c_like(scan, words::C);
}
pub(super) fn cpp(scan: &mut Scan) {
    c_like(scan, words::CPP);
}
fn c_like(scan: &mut Scan, language: usize) {
    match scan.mode() {
        OFF => {
            let line = scan.s.trim_ascii_start();
            let word = line.strip_prefix(b"#").map(<[u8]>::trim_ascii_start);
            let word = word.unwrap_or_default();
            if word.starts_with(b"if") {
                scan.push(OFF);
            } else if word.starts_with(b"endif") || word.starts_with(b"el") {
                let inner = scan.outer() == OFF;
                if !(inner && word.starts_with(b"el")) {
                    scan.pop();
                }
                if !inner {
                    scan.directive();
                    return;
                }
            }
            return scan.to(scan.s.len(), b'C');
        }
        MACRO => scan.body_of_macro(),
        COMMENT => scan.block(b"*/", b'C'),
        TEXT => scan.text_of_c(),
        RAW => raw_text(scan),
        _ => {
            if scan.directive() && scan.mode() == OFF {
                return;
            }
        }
    }
    // Measured: C++ has one kind for all numbers.
    let part = if language == words::C { b'F' } else { b'N' };
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'*' if scan.peek(1) == b'/' => scan.put(2, b'E'),
            b'"' => {
                scan.put(1, b'S');
                scan.push(TEXT);
                scan.text_of_c();
            }
            b'\'' => scan.character(),
            b'0'..=b'9' => {
                let (mut to, mut float) = scan.number();
                if scan.s.get(to) == Some(&b'.') {
                    float = true;
                    to += 1;
                    to += usize::from(matches!(scan.s.get(to), Some(b'f' | b'F' | b'l' | b'L')));
                }
                scan.to(to, if float { part } else { b'N' });
            }
            b'.' if scan.peek(1).is_ascii_digit() => {
                scan.at += 1;
                let (to, _) = scan.number();
                scan.at -= 1;
                scan.to(to, part);
            }
            _ if is_word(b) => {
                let (from, to, mut kind) = scan.word(language);
                let word = &scan.s[from..to];
                if scan.s.get(to) == Some(&b'"') && matches!(word, b"R" | b"u8R" | b"LR") {
                    if let Some(open) = scan.find_text(to, b"(") {
                        let end = [b")", &scan.s[to + 1..open], b"\""].concat();
                        scan.to(open + 1, b'e');
                        scan.remember(&end);
                        scan.push(RAW);
                        raw_text(scan);
                        continue;
                    }
                }
                let first = scan.is_first(from);
                let label = scan.s.get(to) == Some(&b':') && scan.s.get(to + 1) != Some(&b':');
                if kind == 0 && first && label && language == words::C {
                    kind = b'l';
                    scan.to(to, kind);
                    scan.at += 1;
                    continue;
                }
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}
fn raw_text(scan: &mut Scan) {
    let end = scan.remembered();
    match scan.find_text(scan.at, &end) {
        Some(at) => {
            scan.to(at, b'S');
            scan.put(end.len(), b'e');
            scan.pop();
        }
        None => scan.to(scan.s.len(), b'S'),
    }
}

/// The two quotation marks of Python, in texts of one line and of more.
const PLAIN: [u8; 2] = [10, 11];
const LONG: [u8; 2] = [12, 13];
const RAW_PLAIN: [u8; 2] = [14, 15];
const RAW_LONG: [u8; 2] = [16, 17];

fn python_text(scan: &mut Scan) {
    let mode = scan.mode();
    let quote = if mode % 2 == 0 { b'"' } else { b'\'' };
    let long = matches!(mode, 12 | 13 | 16 | 17);
    let raw = mode >= 14;
    while !scan.done() {
        let next = scan.find(scan.at, |b| b == quote || b == b'\\');
        scan.to(next, b'S');
        if scan.done() {
            break;
        }
        if scan.peek(0) == b'\\' {
            let known = b"\\'\"abfnrtvxuUN01234567".contains(&scan.peek(1));
            match scan.at + 1 == scan.s.len() {
                // The text goes on in the next line.
                true => return scan.put(1, if raw { b'S' } else { b'X' }),
                false if raw => scan.put(2, b'S'),
                false if known => scan.put(scan.escape(), b'X'),
                false => scan.put(1, b'S'),
            }
        } else if !long {
            scan.put(1, b'S');
            return scan.pop();
        } else if scan.starts(&[quote; 3]) {
            scan.put(3, b'S');
            return scan.pop();
        } else {
            scan.put(1, b'S');
        }
    }
    if !long {
        scan.pop();
    }
}
pub(super) fn python(scan: &mut Scan) {
    if scan.mode() > 0 {
        python_text(scan);
    }
    // The name after def and class.
    let mut names = false;
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'#' => scan.comment(scan.s.len(), b'C'),
            b'"' | b'\'' => {
                let long = scan.starts(&[b; 3]);
                scan.put(if long { 3 } else { 1 }, b'S');
                scan.push(if long { LONG } else { PLAIN }[usize::from(b == b'\'')]);
                python_text(scan);
            }
            b'0'..=b'9' => {
                let (to, _) = scan.number();
                scan.to(to, b'N');
            }
            b'.' if scan.peek(1).is_ascii_digit() && !is_word(scan.before()) => {
                scan.at += 1;
                let (to, _) = scan.number();
                scan.at -= 1;
                scan.to(to, b'N');
            }
            b'@' if scan.is_first(scan.at) => {
                scan.put(1, b'D');
                scan.blanks();
                let to = scan.find(scan.at, |b| !(is_word(b) || b == b'.'));
                scan.to(to, b'U');
            }
            _ if is_word(b) => {
                let (from, to, mut kind) = scan.word(words::PYTHON);
                let word = &scan.s[from..to];
                if let Some(&quote @ (b'"' | b'\'')) = scan.s.get(to) {
                    let lower = word.to_ascii_lowercase();
                    if matches!(
                        &lower[..],
                        b"r" | b"b" | b"f" | b"u" | b"rb" | b"br" | b"fr" | b"rf"
                    ) {
                        // Measured: of these letters only an r alone looks like the text.
                        scan.to(to, if lower == b"r" { b'S' } else { 0 });
                        let long = scan.starts(&[quote; 3]);
                        scan.to(to + if long { 3 } else { 1 }, b'S');
                        let modes = match (lower.contains(&b'r'), long) {
                            (true, true) => RAW_LONG,
                            (true, false) => RAW_PLAIN,
                            (false, true) => LONG,
                            (false, false) => PLAIN,
                        };
                        scan.push(modes[usize::from(quote == b'\'')]);
                        python_text(scan);
                        continue;
                    }
                }
                if names {
                    kind = b'U';
                } else if from > 0 && scan.s[from - 1] == b'.' && kind != 0 {
                    // The names of a thing are not those of the language.
                    kind = 0;
                }
                if matches!(word, b"match" | b"case" | b"type") && scan.is_first(from) {
                    // They are words of the language only at the start of a line.
                    let open = word != b"type" && scan.s.trim_ascii_end().ends_with(b":");
                    let next = scan.next_after(to);
                    if open && next != b'=' && next != b':' {
                        kind = b'c';
                    }
                }
                names = matches!(word, b"def" | b"class");
                scan.to(to, kind);
            }
            _ => {
                names = names && is_blank(b);
                scan.at += 1;
            }
        }
    }
}

/// The texts of JavaScript between backquotes, and code in them.
pub(super) const TEMPLATE: u8 = 20;
pub(super) const HOLE: u8 = 21;
pub(super) const BRACE: u8 = 22;
/// A comment that describes the code after it.
const DOC: u8 = 23;

pub(super) fn template(scan: &mut Scan, typed: bool) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'`' | b'\\' | b'$'));
        scan.to(next, b'S');
        match scan.peek(0) {
            b'\\' => scan.put(scan.escape().min(2), b'X'),
            b'`' => {
                scan.put(1, b'S');
                return scan.pop();
            }
            b'$' if scan.peek(1) == b'{' => {
                scan.put(2, if typed { b'l' } else { b'X' });
                scan.push(HOLE);
                match typed {
                    true => return,
                    false => hole(scan),
                }
            }
            0 => return,
            _ => scan.put(1, b'S'),
        }
    }
}
/// What is in the ${} of a text of JavaScript, which is all of one kind.
fn hole(scan: &mut Scan) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'}' | b'{' | b'`' | b't'));
        scan.to(next, b'X');
        match scan.peek(0) {
            b't' => {
                let to = scan.word_end(scan.at);
                let this = !is_word(scan.before()) && scan.s[scan.at..to] == *b"this";
                scan.to(to, if this { b'I' } else { b'X' });
            }
            b'{' => {
                scan.put(1, b'X');
                scan.push(BRACE);
            }
            b'}' => {
                scan.put(1, b'X');
                let last = scan.mode() == HOLE;
                scan.pop();
                if last {
                    return;
                }
            }
            b'`' => {
                scan.put(1, b'S');
                scan.push(TEMPLATE);
                scan.deeper(|scan| template(scan, false));
            }
            _ => return,
        }
    }
}
/// Where a pattern that starts here ends, if it is one and not a division.
pub(super) fn regex_end(scan: &Scan) -> Option<usize> {
    let before = scan.s[..scan.at].trim_ascii_end();
    let last = before.last().copied().unwrap_or(b'(');
    if is_word(last) {
        let start = before
            .iter()
            .rposition(|&b| !is_word(b))
            .map_or(0, |at| at + 1);
        if !matches!(
            &before[start..],
            b"return" | b"typeof" | b"case" | b"in" | b"of"
        ) {
            return None;
        }
    } else if matches!(last, b')' | b']' | b'}' | b'"' | b'\'' | b'`' | b'$') {
        return None;
    }
    // Measured: one between [ and ] ends it as well.
    let mut at = scan.at + 1;
    while let Some(&b) = scan.s.get(at) {
        match b {
            b'\\' => at += 1,
            b'/' => {
                scan.spend(at - scan.at);
                let end = scan.find(at + 1, |b| !b.is_ascii_lowercase());
                return Some(end).filter(|_| at > scan.at + 1);
            }
            _ => {}
        }
        at += 1;
    }
    scan.spend(at - scan.at);
    None
}

pub(super) fn javascript(scan: &mut Scan) {
    while !scan.done() {
        if !javascript_text(scan) {
            javascript_code(scan, 0);
        }
    }
}
/// What is open in JavaScript and is not its code. Returns whether something is.
pub(super) fn javascript_text(scan: &mut Scan) -> bool {
    match scan.mode() {
        COMMENT => scan.block(b"*/", b'C'),
        TEMPLATE => template(scan, false),
        HOLE | BRACE => hole(scan),
        PLAIN_1 => js_text(scan, b'"'),
        PLAIN_2 => js_text(scan, b'\''),
        _ => return false,
    }
    true
}
/// The rest of a text of JavaScript that a backslash took on to the next line.
pub(super) const PLAIN_1: u8 = 24;
pub(super) const PLAIN_2: u8 = 25;
pub(super) fn js_text(scan: &mut Scan, quote: u8) {
    let on = scan.s.ends_with(b"\\");
    let ended = scan.quoted(quote, b'S', b'X');
    if ended || !on {
        scan.pop();
    }
}

/// The code of JavaScript up to the end of the line, or in a page up to </script>, with
/// `rest` for what has no kind of its own.
pub(super) fn javascript_code(scan: &mut Scan, rest: u8) {
    let depth = scan.state;
    if scan.at == 0 && scan.starts(b"#!") {
        return scan.at = scan.s.len();
    }
    while !scan.done() && scan.state == depth {
        let b = scan.peek(0);
        match b {
            b'<' if rest > 0 && scan.starts(b"</script") => return,
            b'/' if scan.peek(1) == b'/' => {
                let end = match rest {
                    0 => None,
                    _ => scan.find_text(scan.at, b"</script"),
                };
                scan.comment(end.unwrap_or(scan.s.len()), b'C');
            }
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            // Measured: only after these does a pattern stand out.
            b'/' => match regex_end(scan).filter(|_| {
                let before = scan.s[..scan.at].trim_ascii_end();
                matches!(before.last(), Some(b',' | b'=' | b'+'))
            }) {
                Some(end) => scan.to(end, b'S'),
                None => scan.put(1, rest),
            },
            b'`' => {
                scan.put(1, b'S');
                scan.push(TEMPLATE);
                template(scan, false);
            }
            b'"' | b'\'' => {
                scan.put(1, b'S');
                scan.push(if b == b'"' { PLAIN_1 } else { PLAIN_2 });
                js_text(scan, b);
            }
            b'{' | b'}' | b'[' | b']' => scan.put(1, b'U'),
            b'0'..=b'9' => {
                let (to, _) = scan.number();
                scan.to(to, b'N');
            }
            _ if is_word(b) || b == b'$' => {
                let to = scan.find(scan.at, |b| !(is_word(b) || b == b'$'));
                let kind = scan.kind_of(words::JS, &scan.s[scan.at..to]);
                scan.to(to, if kind > 0 { kind } else { rest });
            }
            b'(' | b')' => scan.at += 1,
            _ => scan.put(1, rest),
        }
    }
}

pub(super) fn rust(scan: &mut Scan) {
    match scan.mode() {
        COMMENT | DOC => rust_comment(scan),
        TEXT => rust_text(scan),
        RAW => {
            let end = scan.remembered();
            let at = scan.find_text(scan.at, &end);
            scan.to(at.map_or(scan.s.len(), |at| at + end.len()), b'S');
            if at.is_some() {
                scan.pop();
            }
        }
        _ => {}
    }
    // What the name that comes now is of.
    let mut named = 0;
    let mut used = false;
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'/' if scan.peek(1) == b'/' => {
                let doc = matches!(scan.peek(2), b'/' | b'!') && !scan.starts(b"////");
                scan.comment(scan.s.len(), if doc { b'm' } else { b'C' });
            }
            b'/' if scan.peek(1) == b'*' => {
                let doc = matches!(scan.peek(2), b'*' | b'!') && !scan.starts(b"/**/");
                scan.push(if doc { DOC } else { COMMENT });
                let kind = if doc { b'm' } else { b'C' };
                scan.put(2, kind);
                rust_comment(scan);
            }
            b'"' => {
                scan.put(1, b'S');
                scan.push(TEXT);
                rust_text(scan);
            }
            b'#' if matches!(scan.peek(1), b'[' | b'!') => attribute(scan),
            b'\'' => {
                let quote = if scan.peek(1) == b'\\' {
                    let from = scan.at;
                    scan.at += 1;
                    let end = scan.at + scan.escape();
                    scan.at = from;
                    end
                } else {
                    scan.at
                        + 2
                        + scan.rest()[1..]
                            .iter()
                            .skip(1)
                            .take_while(|b| **b >= 128)
                            .count()
                };
                if scan.s.get(quote) == Some(&b'\'') && scan.peek(1) != b'\'' {
                    let escaped = scan.peek(1) == b'\\';
                    scan.put(1, b'H');
                    scan.to(quote, if escaped { b'X' } else { b'H' });
                    scan.put(1, b'H');
                } else {
                    let to = scan.word_end(scan.at + 1);
                    let looped = scan.next_after(to) == b':'
                        && scan.next_after(to + 1) != b' '
                        && scan.at == scan.indent
                        || scan.s[..scan.at].trim_ascii_end().ends_with(b"break")
                        || scan.s[..scan.at].trim_ascii_end().ends_with(b"continue");
                    let to = to + usize::from(looped && scan.s.get(to) == Some(&b':'));
                    scan.to(to, if looped { b'l' } else { b'X' });
                }
            }
            b'0'..=b'9' => {
                let (to, float) = scan.number();
                let float = float
                    || scan.s[scan.at..to]
                        .windows(2)
                        .any(|w| w == b"f3" || w == b"f6");
                let hex = scan.starts(b"0x");
                scan.to(to, if float && !hex { b'F' } else { b'N' });
            }
            b'r' | b'b' | b'c' if raw_start(scan) => {}
            _ if is_word(b) => {
                let (from, to, mut kind) = scan.word(words::RUST);
                let word = &scan.s[from..to];
                let path = scan.s[to..].starts_with(b"::");
                let called = scan.s.get(to) == Some(&b'(') || scan.s[to..].starts_with(b"::<");
                if scan.s.get(to) == Some(&b'!') && scan.s.get(to + 1) != Some(&b'=') {
                    kind = if matches!(
                        word,
                        b"assert"
                            | b"assert_eq"
                            | b"assert_ne"
                            | b"panic"
                            | b"debug_assert"
                            | b"debug_assert_eq"
                            | b"debug_assert_ne"
                            | b"unreachable"
                    ) {
                        b'p'
                    } else {
                        b'M'
                    };
                    scan.to(to + 1, kind);
                    if word == b"macro_rules" {
                        named = b'M';
                    }
                    continue;
                }
                if kind == 0 || named > 0 && kind != b's' {
                    kind = match () {
                        () if named > 0 => std::mem::take(&mut named),
                        () if path && !called && !matches!(kind, b'Y' | b'K') => b'i',
                        () if called => b'U',
                        () => 0,
                    };
                } else if path && matches!(word, b"self" | b"super" | b"crate") {
                    kind = b'i';
                } else if word == b"for" {
                    // Of an impl, and not of a loop.
                    scan.spend(scan.indent);
                    let start = scan.s.trim_ascii_start();
                    kind = if start.starts_with(b"impl") || start.starts_with(b"unsafe impl") {
                        b'k'
                    } else {
                        b'c'
                    };
                } else if word == b"unsafe" {
                    kind = b'x';
                }
                match word {
                    b"fn" => named = b'U',
                    b"struct" | b"enum" | b"trait" | b"type" | b"mod" | b"union"
                        if kind == b'k' =>
                    {
                        named = b'I'
                    }
                    b"use" => used = true,
                    _ => {}
                }
                scan.to(to, kind);
                if path {
                    let given = scan.s[to..].starts_with(b"::<");
                    scan.put(
                        2,
                        if used || given || kind == b'i' || kind == b'Y' {
                            b'e'
                        } else {
                            b'o'
                        },
                    );
                    if scan.peek(0) == b'*' {
                        scan.put(1, b's');
                    }
                }
            }
            b'-' if scan.peek(1) == b'>' => scan.put(2, b'o'),
            b'=' if scan.peek(1) == b'>' => scan.put(2, b'o'),
            b'&' if scan.peek(1) == b'&' => scan.put(2, b'o'),
            b'|' if scan.peek(1) == b'|' => scan.put(2, b'o'),
            b'&' if is_word(scan.peek(1)) || scan.peek(1) == b'\'' => scan.put(1, b's'),
            b'.' if scan.peek(1) == b'.' => scan.at += 2,
            b'?' => scan.put(1, b'X'),
            b':' if scan.peek(1) == b':' => scan.put(2, b'e'),
            b'*' if used => scan.put(1, b's'),
            b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'|' | b'&'
            | b'@' => {
                named = 0;
                let count = 1 + usize::from(scan.peek(1) == b'=');
                scan.put(count, b'o');
            }
            _ => {
                if !is_blank(b) {
                    named = 0;
                }
                scan.at += 1;
            }
        }
    }
}
/// The start of a text such as r#"...", b"...", and c"...". Returns whether one is here.
fn raw_start(scan: &mut Scan) -> bool {
    let from = scan.at;
    let word = scan.word_end(from);
    if from > 0 && is_word(scan.s[from - 1]) || word - from > 2 {
        return false;
    }
    let raw = scan.s[word - 1] == b'r';
    let open = scan.find(word, |b| b != b'#');
    if scan.s.get(open) != Some(&b'"') || open > word && !raw {
        return false;
    }
    scan.to(open + 1, b'S');
    if raw {
        let end = [b"\"", &scan.s[word..open]].concat();
        scan.remember(&end);
        scan.push(RAW);
        let at = scan.find_text(scan.at, &end);
        scan.to(at.map_or(scan.s.len(), |at| at + end.len()), b'S');
        if at.is_some() {
            scan.pop();
        }
    } else {
        scan.push(TEXT);
        rust_text(scan);
    }
    true
}
/// Comments of Rust are in each other.
fn rust_comment(scan: &mut Scan) {
    let kind = if scan.mode() == DOC { b'm' } else { b'C' };
    let mut at = scan.at;
    while scan.mode() == COMMENT || scan.mode() == DOC {
        let next = scan.find(at, |b| matches!(b, b'*' | b'/'));
        match scan.s.get(next..next + 2) {
            Some(b"*/") => {
                at = next + 2;
                scan.pop();
            }
            Some(b"/*") => {
                at = next + 2;
                let mode = scan.mode();
                scan.push(mode);
            }
            Some(_) => at = next + 1,
            None => {
                at = scan.s.len();
                break;
            }
        }
    }
    scan.comment(at, kind);
}
fn rust_text(scan: &mut Scan) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\'));
        scan.to(next, b'S');
        match scan.peek(0) {
            b'\\' => scan.put(scan.escape(), b'X'),
            b'"' => {
                scan.put(1, b'S');
                return scan.pop();
            }
            _ => return,
        }
    }
}
fn attribute(scan: &mut Scan) {
    let mut depth = 0;
    let mut derives = false;
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth -= 1,
            b'"' => {
                scan.put(1, b'S');
                scan.push(TEXT);
                rust_text(scan);
                continue;
            }
            _ if is_word(b) => {
                let to = scan.word_end(scan.at);
                let word = &scan.s[scan.at..to];
                derives |= word == b"derive";
                let kind = match derives && word != b"derive" {
                    true => scan.kind_of(words::RUST, word),
                    false => b'P',
                };
                let known = matches!(word, b"Debug" | b"Hash" | b"Serialize" | b"Deserialize");
                let kind = if kind == 0 && known { b'Y' } else { kind };
                scan.to(to, if kind == 0 { b'P' } else { kind });
                continue;
            }
            _ => {}
        }
        scan.put(1, b'P');
        if depth == 0 && matches!(b, b']' | b')') {
            return;
        }
    }
}

pub(super) fn go(scan: &mut Scan) {
    match scan.mode() {
        COMMENT => scan.block(b"*/", b'C'),
        RAW => go_raw(scan),
        _ => {}
    }
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'"' => {
                scan.put(1, b'S');
                loop {
                    let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\' | b'%'));
                    scan.to(next, b'S');
                    match scan.peek(0) {
                        b'\\' => scan.put(scan.escape(), b'X'),
                        b'%' if scan.peek(1) == b'%' => scan.put(2, b'S'),
                        b'%' => match scan.go_format() {
                            0 => scan.put(1, b'S'),
                            length => scan.put(length, b'X'),
                        },
                        _ => break scan.put(1, b'S'),
                    }
                }
            }
            b'`' => {
                scan.put(1, b'S');
                scan.push(RAW);
                go_raw(scan);
            }
            b'\'' => {
                let end = scan.find(scan.at + 2, |b| b == b'\'');
                if scan.peek(1) == b'\\' {
                    scan.put(1, b'H');
                    scan.to(end, b'X');
                    scan.put(1, b'H');
                } else {
                    scan.to(end + 1, b'H');
                }
            }
            b'0'..=b'9' => {
                let (to, float) = scan.number();
                scan.to(to, if float { b'F' } else { b'N' });
            }
            _ if is_word(b) => {
                let (from, to, mut kind) = scan.word(words::GO);
                let word = &scan.s[from..to];
                if kind == b'I' && scan.s.get(to) != Some(&b'(') {
                    kind = 0;
                }
                if kind == 0
                    && scan.s.get(to) == Some(&b':')
                    && scan.s.get(to + 1) != Some(&b'=')
                    && scan.is_first(from)
                    && to + 1 == scan.s.len()
                {
                    kind = b'l';
                    let _ = kind;
                    kind = 0;
                }
                if matches!(word, b"var" | b"const") {
                    kind = b'k';
                } else if word == b"import" {
                    kind = b'T';
                }
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}
impl Scan<'_> {
    fn go_format(&self) -> usize {
        let rest = self.rest();
        let flags = |b: &&u8| b"-+ #0123456789.*[]".contains(b);
        let at = 1 + rest[1..].iter().take_while(flags).count();
        match rest.get(at) {
            Some(b) if b"%vTtbcdoOqxXUeEfFgGspw".contains(b) => at + 1,
            _ => 0,
        }
    }
}
fn go_raw(scan: &mut Scan) {
    match scan.find_text(scan.at, b"`") {
        Some(at) => {
            scan.to(at + 1, b'S');
            scan.pop();
        }
        None => scan.to(scan.s.len(), b'S'),
    }
}

pub(super) fn java(scan: &mut Scan) {
    match scan.mode() {
        COMMENT => scan.block(b"*/", b'C'),
        DOC => java_doc(scan),
        TEXT => java_block(scan),
        _ => {}
    }
    // Where what an annotation gets ends.
    let mut annotated = usize::MAX;
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.starts(b"/**") && !scan.starts(b"/**/") => {
                scan.put(3, b'C');
                scan.push(DOC);
                java_doc(scan);
            }
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'"' if scan.starts(b"\"\"\"") => {
                scan.put(3, b'S');
                scan.push(TEXT);
                java_block(scan);
            }
            b'"' => {
                scan.put(1, b'S');
                scan.quoted(b'"', b'S', b'h');
            }
            b'\'' => {
                let end = scan.find(scan.at + 2, |b| b == b'\'');
                if scan.peek(1) == b'\\' {
                    scan.put(1, b'H');
                    scan.to(end, b'h');
                    scan.put(1, b'H');
                } else {
                    scan.to(end + 1, b'H');
                }
            }
            b'@' if is_word(scan.peek(1)) => {
                let to = scan.find(scan.at + 1, |b| !(is_word(b) || b == b'.'));
                let is_type = scan.starts(b"@interface");
                scan.to(to, if is_type { b's' } else { b'P' });
                let end = scan.find(to, |b| b == b')');
                if scan.peek(0) == b'(' && end < scan.s.len() {
                    scan.put(1, b'P');
                    annotated = end;
                }
            }
            b')' if scan.at == annotated => scan.put(1, b'P'),
            b'0'..=b'9' => {
                let (to, _) = scan.number();
                scan.to(to, b'N');
            }
            _ if is_word(b) || b == b'$' => {
                let to = scan.find(scan.at, |b| !(is_word(b) || b == b'$'));
                let word = &scan.s[scan.at..to];
                let mut kind = scan.kind_of(words::JAVA, word);
                let first = scan.is_first(scan.at);
                scan.spend(if word == b"static" { scan.indent } else { 0 });
                match word {
                    b"static" if scan.s[..scan.at].trim_ascii() == b"import" => kind = b'i',
                    // A method of an interface, and no case of a switch.
                    b"default" if is_word(scan.next_after(to)) => kind = b's',
                    // They are words of the language in some places only.
                    b"record" | b"yield" | b"sealed" | b"permits" | b"when" | b"module"
                        if !is_blank(scan.s.get(to).copied().unwrap_or(0))
                            || !is_word(scan.next_after(to)) =>
                    {
                        kind = 0;
                    }
                    _ if kind == 0
                        && first
                        && scan.s.get(to) == Some(&b':')
                        && scan.s.get(to + 1) != Some(&b':') =>
                    {
                        kind = b'l';
                    }
                    _ => {}
                }
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}
fn java_block(scan: &mut Scan) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\'));
        scan.to(next, b'S');
        if scan.peek(0) == b'\\' {
            scan.put(scan.escape(), b'h');
        } else if scan.starts(b"\"\"\"") {
            scan.put(3, b'S');
            return scan.pop();
        } else {
            scan.put(1, b'S');
        }
    }
}
/// A comment that describes something: its first sentence stands out, and so do its tags.
fn java_doc(scan: &mut Scan) {
    let end = scan.find_text(scan.at, b"*/");
    let last = end.unwrap_or(scan.s.len());
    // The first sentence is on the line after the start here, which is where most have it.
    let start = scan.find(scan.at, |b| !(is_blank(b) || b == b'*'));
    scan.to(start.min(last), b'C');
    if scan.peek(0) == b'@' && scan.at < last {
        let to = scan.word_end(scan.at + 1);
        let word = &scan.s[scan.at..to];
        let named = matches!(word, b"@param" | b"@throws" | b"@exception");
        let seen = word == b"@see";
        scan.to(to, b'X');
        if named || seen {
            let from = scan.find(scan.at, |b| !is_blank(b));
            scan.to(from, if named { b'X' } else { b'U' });
            scan.to(scan.find(from, is_blank).min(last), b'U');
        }
        scan.push(COMMENT);
        scan.pop();
    } else if scan.at < last && scan.outer() == 0 {
        let sentence = (scan.at..last)
            .find(|&at| scan.s[at] == b'.' && scan.s.get(at + 1).is_none_or(|&b| is_blank(b)));
        match sentence {
            Some(at) => {
                scan.to(at + 1, b'm');
                scan.pop();
                scan.push(COMMENT);
                scan.push(DOC);
            }
            None => scan.to(last, b'm'),
        }
    }
    scan.comment(last, b'C');
    if end.is_some() {
        scan.put(2, b'C');
        scan.pop();
        if scan.mode() == COMMENT {
            scan.pop();
        }
    }
}

pub(super) fn sql(scan: &mut Scan) {
    match scan.mode() {
        COMMENT => scan.block(b"*/", b'C'),
        TEXT => sql_text(scan, b'\''),
        CHAR => sql_text(scan, b'"'),
        _ => {}
    }
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'-' if scan.peek(1) == b'-' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'\'' | b'"' => {
                scan.push(if b == b'"' { CHAR } else { TEXT });
                scan.put(1, b'X');
                sql_text(scan, b);
            }
            b'0'..=b'9' => {
                let (to, _) = scan.number();
                let point = scan.find_before(scan.at, to, |b| b == b'.');
                scan.to(if point + 2 == to { to } else { point }, b'N');
                if scan.at < to {
                    scan.at += 1;
                    scan.to(to, b'N');
                }
            }
            _ if is_word(b) => {
                let (from, to, kind) = scan.word(words::SQL);
                let word = &scan.s[from..to];
                let marked =
                    word.eq_ignore_ascii_case(b"note") || word.eq_ignore_ascii_case(b"todo");
                scan.to(
                    to,
                    match kind {
                        _ if marked => b'!',
                        b'X' if [&b"null"[..], b"true", b"false"]
                            .iter()
                            .any(|own| word.eq_ignore_ascii_case(own)) =>
                        {
                            b'X'
                        }
                        b'X' => 130,
                        kind => kind,
                    },
                );
            }
            _ => scan.at += 1,
        }
    }
}
fn sql_text(scan: &mut Scan, quote: u8) {
    let end = scan.find(scan.at, |b| b == quote);
    scan.to(end, b'S');
    if !scan.done() {
        scan.put(1, b'X');
        scan.pop();
    }
}

/// The modes of PHP: its code in a page, texts in quotation marks, and code in them.
pub(super) const PHP: u8 = 40;
const PHP_TEXT: u8 = 41;
const PHP_PLAIN: u8 = 42;
const PHP_HERE: u8 = 43;
const PHP_RAW: u8 = 44;
const PHP_COMMENT: u8 = 45;

pub(super) fn php(scan: &mut Scan) {
    loop {
        match scan.mode() {
            PHP => php_code(scan),
            PHP_COMMENT => php_comment(scan),
            PHP_TEXT => php_text(scan, Some(b'"')),
            PHP_PLAIN => {
                let ended = {
                    let mut ended = false;
                    while !scan.done() && !ended {
                        let next = scan.find(scan.at, |b| matches!(b, b'\'' | b'\\'));
                        scan.to(next, b'S');
                        match scan.peek(0) {
                            b'\\' if matches!(scan.peek(1), b'\'' | b'\\') => scan.put(2, b'h'),
                            b'\\' => scan.put(1, b'S'),
                            b'\'' => ended = true,
                            _ => {}
                        }
                    }
                    ended
                };
                if ended {
                    scan.put(1, b'S');
                    scan.pop();
                }
            }
            PHP_HERE | PHP_RAW => {
                let end = scan.remembered();
                let line = scan.s.trim_ascii_start();
                let last = scan.at == 0
                    && line.starts_with(&end)
                    && !line.get(end.len()).is_some_and(|b| is_word(*b));
                if last {
                    let to = scan.s.len() - line.len() + end.len();
                    scan.to(to, b'e');
                    scan.pop();
                } else if scan.mode() == PHP_RAW {
                    scan.to(scan.s.len(), b'S');
                } else {
                    php_text(scan, None);
                }
            }
            _ => markup::page(scan, true),
        }
        if scan.done() {
            return;
        }
    }
}
fn php_comment(scan: &mut Scan) {
    // The tags of a comment that describes something.
    let end = scan.find_text(scan.at, b"*/").map(|at| at + 2);
    let last = end.unwrap_or(scan.s.len());
    let start = scan.find(scan.at, |b| !(is_blank(b) || b == b'*'));
    if scan.s.get(start) == Some(&b'@') && start < last {
        scan.to(start, b'C');
        scan.to(scan.word_end(start + 1), b'P');
    }
    scan.comment(last, b'C');
    if end.is_some() {
        scan.pop();
    }
}
/// A name with its $, as $a and as $a->b.
fn php_name(scan: &mut Scan) {
    scan.put(1, b'o');
    let to = scan.word_end(scan.at);
    scan.to(to, b'I');
}
fn php_text(scan: &mut Scan, quote: Option<u8>) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| {
            Some(b) == quote || matches!(b, b'\\' | b'$' | b'{')
        });
        scan.to(next, b'S');
        let b = scan.peek(0);
        match b {
            0 if scan.done() => return,
            b'\\' => scan.put(scan.escape(), b'h'),
            b'$' if is_word(scan.peek(1)) && !scan.peek(1).is_ascii_digit() => {
                php_name(scan);
                if scan.starts(b"->") && is_word(scan.peek(2)) {
                    scan.put(2, b't');
                    let to = scan.word_end(scan.at);
                    scan.to(to, b'I');
                } else if scan.peek(0) == b'[' {
                    let end = scan.find(scan.at, |b| b == b']');
                    scan.put(1, b'e');
                    scan.to(end, b'I');
                    scan.put(1, b'e');
                }
            }
            b'{' if scan.peek(1) == b'$' => {
                scan.put(1, b'e');
                while !scan.done() && scan.peek(0) != b'}' {
                    match scan.peek(0) {
                        b'$' => php_name(scan),
                        b'-' if scan.peek(1) == b'>' => {
                            scan.put(2, b't');
                            let to = scan.word_end(scan.at);
                            scan.to(to, 0);
                        }
                        b'[' | b']' => scan.put(1, b'e'),
                        b @ (b'\'' | b'"') => {
                            scan.put(1, b'e');
                            let end = scan.find(scan.at, |own| own == b);
                            scan.to(end, b'S');
                            scan.put(1, b'e');
                        }
                        _ => scan.at += 1,
                    }
                }
                scan.put(1, b'e');
            }
            _ if Some(b) == quote => {
                scan.put(1, if b == b'"' { b'S' } else { b'e' });
                return scan.pop();
            }
            _ => scan.put(1, b'S'),
        }
    }
}
fn php_code(scan: &mut Scan) {
    while !scan.done() && scan.mode() == PHP {
        let b = scan.peek(0);
        match b {
            b'?' if scan.peek(1) == b'>' => {
                scan.put(2, b'e');
                scan.pop();
            }
            b'#' if scan.peek(1) == b'[' => scan.at += 2,
            b'/' | b'#' if b == b'#' || scan.peek(1) == b'/' => {
                let end = scan.find_text(scan.at, b"?>");
                scan.comment(end.unwrap_or(scan.s.len()), b'C');
            }
            b'/' if scan.peek(1) == b'*' => {
                scan.put(2, b'C');
                scan.push(PHP_COMMENT);
            }
            b'$' if is_word(scan.peek(1)) => php_name(scan),
            b'"' => {
                scan.put(1, b'S');
                scan.push(PHP_TEXT);
            }
            b'\'' => {
                scan.put(1, b'S');
                scan.push(PHP_PLAIN);
            }
            b'<' if scan.starts(b"<<<") => {
                let from = scan.find(scan.at + 3, |b| !is_blank(b));
                let quote = scan.s.get(from).copied().unwrap_or(0);
                let start = from + usize::from(matches!(quote, b'"' | b'\''));
                let to = scan.word_end(start);
                if to == start {
                    scan.put(3, b'o');
                    continue;
                }
                let word = scan.s[start..to].to_vec();
                scan.remember(&word);
                scan.to(scan.s.len(), b'e');
                scan.push(if quote == b'\'' { PHP_RAW } else { PHP_HERE });
            }
            b'\\' if scan.peek(1).is_ascii_uppercase() && !is_word(scan.before()) => {
                let to = scan.word_end(scan.at + 1);
                let known = scan.kind_of(words::PHP, &scan.s[scan.at + 1..to]) == b'U';
                scan.at += 1;
                scan.to(to, if known { b'U' } else { 0 });
            }
            b'0'..=b'9' => {
                let (to, float) = scan.number();
                scan.to(to, if float { b'F' } else { b'N' });
            }
            b'(' if scan.next_after(scan.at + 1).is_ascii_alphabetic() && php_cast(scan) => {}
            b'(' | b')' | b'[' | b']' | b'{' | b'}' => scan.put(1, b'e'),
            b'-' if scan.peek(1) == b'>' => {
                scan.put(2, b't');
                let to = scan.word_end(scan.at);
                let known = scan.kind_of(words::PHP, &scan.s[scan.at..to]) > 0;
                let named = matches!(&scan.s[scan.at..to], b"name" | b"count" | b"message");
                let called = scan.s.get(to) == Some(&b'(');
                scan.to(to, if (known || named) && !called { b'U' } else { 0 });
            }
            b'=' if scan.peek(1) == b'>' => scan.put(2, b'o'),
            b':' if scan.peek(1) == b':' => {
                scan.put(2, b'o');
                let to = scan.word_end(scan.at);
                let magic = scan.s[scan.at..to].starts_with(b"__")
                    && scan.kind_of(words::PHP, &scan.s[scan.at..to]) == b'o';
                scan.to(to, if magic { b'o' } else { 0 });
            }
            b'<' | b'>' => {
                let more = scan.rest()[1..]
                    .iter()
                    .take_while(|b| matches!(b, b'=' | b'>'))
                    .count();
                scan.put(1 + more, b'T');
            }
            b'=' | b'!' if scan.peek(1) == b'=' => {
                let count = 2 + usize::from(scan.peek(2) == b'=');
                scan.put(count, b'T');
            }
            b'=' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'.' | b'&' | b'|' | b'^' | b'~'
            | b'?' | b'@' | b':' => {
                scan.put(1, b'o');
            }
            _ if is_word(b) => {
                let (from, to, mut kind) = scan.word(words::PHP);
                let called = scan.next_after(to) == b'(';
                let word = scan.s[from..to].to_ascii_lowercase();
                if kind == b'U'
                    && !called
                    && word.first() != Some(&b'e')
                    && !scan.s[from].is_ascii_uppercase()
                {
                    kind = 0;
                }
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}
/// (int) and the like.
fn php_cast(scan: &mut Scan) -> bool {
    let from = scan.find(scan.at + 1, |b| !is_blank(b));
    let to = scan.word_end(from);
    let known = [
        &b"int"[..],
        b"integer",
        b"float",
        b"double",
        b"string",
        b"bool",
        b"boolean",
        b"array",
        b"object",
    ];
    if scan.next_after(to) != b')' || !known.contains(&&scan.s[from..to]) {
        return false;
    }
    scan.put(1, b'e');
    scan.to(to, b'Y');
    scan.to(scan.find(to, |b| b == b')'), 0);
    scan.put(1, b'e');
    true
}
