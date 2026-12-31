//! TypeScript, whose words count by the brackets that they are in.
use super::code::{
    js_text, regex_end, template, BRACE, COMMENT, DOC, HOLE, PLAIN_1, PLAIN_2, TEMPLATE,
};
use super::{is_blank, is_word, words, Scan, DEEPEST};

// What is open: statements, the parts of a value, what a function gets, and types.
const BLOCK: u8 = 50;
const OBJECT: u8 = 51;
const CLASS: u8 = 52;
const INTERFACE: u8 = 53;
const ARGUMENTS: u8 = 54;
const PARAMETERS: u8 = 55;
const GROUP: u8 = 56;
const LIST: u8 = 57;
const INDEX: u8 = 58;
const SPREAD: u8 = 59;
const NAMES: u8 = 60;
const PATTERN: u8 = 61;
const TAKEN: u8 = 62;
const HEAD: u8 = 63;
const TYPES: u8 = 64;
const TUPLE: u8 = 65;
const TYPE: u8 = 66;

pub(super) fn typescript(scan: &mut Scan) {
    let start = scan.find(0, |b| !is_blank(b));
    if scan.mode() == TYPE && !matches!(scan.s.get(start), Some(b'|' | b'&')) {
        scan.pop();
    }
    let mut line = Line {
        typed: scan.mode() == TYPE,
        start: true,
        ..Line::default()
    };
    while !scan.done() {
        match scan.mode() {
            COMMENT | DOC => scan.block(b"*/", b'C'),
            TEMPLATE => template(scan, true),
            PLAIN_1 => js_text(scan, b'"'),
            PLAIN_2 => js_text(scan, b'\''),
            _ => line.next(scan),
        }
    }
    let on = matches!(line.last, b'=' | b'|' | b'&');
    if scan.mode() == TYPE && !on {
        scan.pop();
        scan.push(TYPE);
    }
}

/// What is known of a line from its part before.
#[derive(Default)]
struct Line {
    /// A type is here, and how many < are open in it.
    typed: bool,
    angle: usize,
    /// The < that is open came after a value.
    called: bool,
    /// These of the brackets that are open.
    outer: Vec<(bool, usize)>,
    /// What the next { is for.
    opens: u8,
    /// Nothing of a statement or of a member was here before.
    start: bool,
    /// The last byte that is no blank, and what the last word was.
    last: u8,
    word: Vec<u8>,
    /// The last ( was that of a type.
    taken: bool,
    /// Between the ? and the : of a value.
    chosen: bool,
    /// Between case and its :.
    case: bool,
    /// After the = of a member of a class, or of what a function takes.
    valued: bool,
}

impl Line {
    fn open(&mut self, scan: &mut Scan, mode: u8, kind: u8) {
        self.outer.push((self.typed, self.angle));
        (self.typed, self.angle) = (false, 0);
        scan.put(1, kind);
        scan.push(mode);
        self.start = true;
    }
    fn close(&mut self, scan: &mut Scan) {
        let kind = match scan.mode() {
            HOLE => b'l',
            TAKEN => b'P',
            ARGUMENTS | PARAMETERS | GROUP | INDEX | SPREAD | HEAD | TYPES => 0,
            _ => b'U',
        };
        self.taken = scan.mode() == TYPES;
        scan.put(1, kind);
        if scan.mode() != 0 {
            scan.pop();
        }
        (self.typed, self.angle) = self.outer.pop().unwrap_or_default();
        self.start = false;
    }

    /// Whether the ( here starts what an arrow function takes.
    fn is_arrow(&self, scan: &Scan) -> bool {
        let mut depth = 0;
        for (at, b) in scan.s.iter().enumerate().skip(scan.at) {
            depth += usize::from(matches!(b, b'(' | b'{' | b'['));
            depth -= usize::from(matches!(b, b')' | b'}' | b']'));
            if depth == 0 {
                let rest = scan.s[at + 1..].trim_ascii_start();
                let typed = || rest.starts_with(b":") && rest.windows(2).any(|w| w == b"=>");
                return rest.starts_with(b"=>") || typed();
            }
            if depth > DEEPEST {
                return false;
            }
        }
        scan.s[scan.at + 1..].trim_ascii().is_empty() && self.last == b'='
    }
    /// Whether a < starts the types that something is given.
    fn is_angle(&self, scan: &Scan) -> bool {
        let next = scan.peek(1);
        if is_blank(next) || !(is_word(next) || matches!(next, b'{' | b'[' | b'\'' | b'"')) {
            return false;
        }
        let mut depth = 0;
        for (at, b) in scan.s.iter().enumerate().skip(scan.at) {
            match b {
                b'<' => depth += 1,
                b'>' if scan.s[at - 1] != b'=' => depth -= 1,
                b';' | b'+' | b'*' => return false,
                _ => {}
            }
            if depth == 0 || depth > DEEPEST {
                return depth == 0;
            }
        }
        false
    }

    fn next(&mut self, scan: &mut Scan) {
        let b = scan.peek(0);
        if is_blank(b) {
            scan.at += 1;
            return;
        }
        let mode = scan.mode();
        let word = std::mem::take(&mut self.word);
        let last = std::mem::replace(&mut self.last, b);
        let member = matches!(mode, CLASS | INTERFACE);
        let leads = matches!(
            &word[..],
            b"await" | b"case" | b"extends" | b"in" | b"of" | b"return" | b"typeof" | b"yield"
        );
        let after_value = is_word(last) && !leads || matches!(last, b')' | b']' | b'$' | b'>');
        if matches!(b, b',' | b';' | b'(' | b')' | b'{' | b'}') {
            self.valued = false;
        }
        match b {
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.starts(b"/**") && !scan.starts(b"/**/") => {
                scan.open_block(2, DOC, b"*/", b'C');
            }
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'/' => match regex_end(scan) {
                Some(end) => scan.to(end, b'S'),
                None => scan.at += 1,
            },
            b'`' => {
                scan.put(1, b'S');
                scan.push(TEMPLATE);
            }
            b'"' | b'\'' => {
                scan.put(1, b'S');
                scan.push(if b == b'"' { PLAIN_1 } else { PLAIN_2 });
                js_text(scan, b);
                self.start = false;
            }
            b'{' => {
                let of_type = self.typed && !after_value;
                let opens = match of_type {
                    true => 0,
                    false => std::mem::take(&mut self.opens),
                };
                let next = scan.s[scan.at + 1..].trim_ascii_start();
                let value = matches!(last, b'=' | b'(' | b',' | b':' | b'[');
                let (mode, kind) = match () {
                    () if of_type => (INTERFACE, b'U'),
                    () if opens > 0 => (opens, b'U'),
                    () if mode == PARAMETERS || mode == TAKEN => (TAKEN, b'P'),
                    () if matches!(mode, HOLE | BRACE) => (BRACE, b'U'),
                    () if value && next.starts_with(b"...") => (SPREAD, 0),
                    () if value => (OBJECT, b'U'),
                    () if leads => (LIST, b'U'),
                    () => (BLOCK, b'U'),
                };
                self.open(scan, mode, kind);
            }
            b'[' => {
                let opens = std::mem::take(&mut self.opens);
                let (mode, kind) = match () {
                    () if self.typed && !after_value => (TUPLE, b'U'),
                    () if opens == PATTERN => (PATTERN, b'U'),
                    () if after_value || member => (INDEX, 0),
                    () if last == b'=' => (LIST, b'U'),
                    () if mode == PARAMETERS || mode == TAKEN => (TAKEN, b'P'),
                    () => (LIST, b'U'),
                };
                self.open(scan, mode, kind);
                self.typed = mode == TUPLE;
            }
            b'(' => {
                let mode = match () {
                    () if self.typed && self.angle == 0 && !after_value => TYPES,
                    () if self.typed && self.angle > 0 => TYPES,
                    () if word == b"for" => HEAD,
                    () if word == b"catch" => PARAMETERS,
                    () if matches!(
                        &word[..],
                        b"if" | b"while" | b"switch" | b"return" | b"await" | b"typeof"
                    ) =>
                    {
                        match self.is_arrow(scan) {
                            true => PARAMETERS,
                            false => GROUP,
                        }
                    }
                    () if self.opens == PARAMETERS || member || mode == OBJECT && self.start => {
                        PARAMETERS
                    }
                    () if self.is_arrow(scan) => PARAMETERS,
                    () if after_value => ARGUMENTS,
                    () => GROUP,
                };
                self.opens = 0;
                self.open(scan, mode, 0);
            }
            b'}' | b']' | b')' => {
                if scan.mode() == TYPE {
                    scan.pop();
                }
                self.close(scan);
                // A member starts after the end of a function's block.
                self.start = b == b'}' && matches!(scan.mode(), 0 | BLOCK | CLASS);
                if self.start {
                    self.typed = false;
                }
            }
            b'@' => {
                let to = scan.word_end(scan.at + 1);
                scan.to(to, b'X');
                let after = scan.find(scan.at, |b| b == b')');
                if member && scan.peek(0) == b'(' && after < scan.s.len() {
                    scan.at = after + 1;
                }
            }
            b':' => {
                if std::mem::take(&mut self.chosen)
                    || matches!(mode, OBJECT | PATTERN | LIST)
                    || word == b"default"
                {
                    scan.at += 1;
                } else {
                    let case = std::mem::take(&mut self.case) && matches!(mode, 0 | BLOCK);
                    scan.at += 1;
                    (self.typed, self.angle) = (!case, 0);
                }
                self.start = mode == PATTERN;
            }
            b'?' if mode == PARAMETERS => scan.put(1, b'P'),
            b'?' => {
                let single = !matches!(scan.peek(1), b'.' | b'?') && last != b'?';
                self.chosen = single && !member && !self.typed;
                scan.at += 1;
            }
            b'<' if self.typed || self.is_angle(scan) => {
                if !self.typed {
                    (self.typed, self.called, self.angle) = (true, true, 0);
                }
                self.angle += 1;
                scan.at += 1;
            }
            b'>' if self.typed && self.angle > 0 => {
                self.angle -= 1;
                scan.at += 1;
                if self.angle == 0 && std::mem::take(&mut self.called) {
                    self.typed = false;
                }
            }
            b'=' if scan.peek(1) == b'>' => {
                let of_type = self.typed && self.taken;
                scan.put(2, if of_type { b'U' } else { b'Y' });
                self.typed = of_type;
                self.last = b'>';
                if of_type {
                    self.last = b'=';
                } else {
                    // A block comes, or a value in round brackets.
                    self.last = b'\0';
                }
            }
            b'=' if mode == TYPE || word == b"=type" => {
                scan.put(1, b'o');
                self.typed = true;
            }
            b'|' | b'&' if self.typed => scan.put(1, b'o'),
            b';' => {
                let kind = if matches!(mode, INTERFACE | HEAD) {
                    b'x'
                } else {
                    0
                };
                scan.put(1, kind);
                if mode == TYPE {
                    scan.pop();
                }
                (self.typed, self.opens, self.start) = (false, 0, true);
            }
            b',' => {
                let kind = match mode {
                    ARGUMENTS if self.angle == 0 => b'P',
                    PARAMETERS | TAKEN if self.angle == 0 => b'o',
                    _ => 0,
                };
                scan.put(1, kind);
                if self.angle == 0 {
                    self.typed = mode == TUPLE;
                }
                self.start = true;
            }
            b'=' => {
                self.typed = false;
                self.valued = true;
                scan.at += 1;
                self.start = false;
            }
            b'0'..=b'9' => {
                let (to, _) = scan.number();
                scan.to(to, if self.typed { 0 } else { b'N' });
                self.start = false;
            }
            _ if is_word(b) || matches!(b, b'$' | b'#') => {
                let to = scan.find(scan.at + 1, |b| !(is_word(b) || b == b'$'));
                let kind = self.kind(scan, to, last, &word);
                self.word = scan.s[scan.at..to].to_vec();
                let named = matches!(scan.next_after(to), b'=' | b'<');
                if word == b"type" && kind == b'I' && !self.typed && named {
                    // The name of a type, and what it is comes after the sign.
                    scan.to(to, b'I');
                    scan.push(TYPE);
                    self.start = false;
                    return;
                }
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }

    /// The kind of a word that ends at a place.
    fn kind(&mut self, scan: &Scan, to: usize, last: u8, before: &[u8]) -> u8 {
        let word = &scan.s[scan.at..to];
        let known = scan.kind_of(words::TS, word);
        let mode = scan.mode();
        let rest = scan.s[to..].trim_ascii_start();
        let next = rest.first().copied().unwrap_or(0);
        let start = std::mem::take(&mut self.start);
        // Some words mean something only in front of another one.
        let leads = is_word(next) || matches!(next, b'{' | b'"' | b'\'' | b'[' | b'#' | b'*');
        if last == b'.' && !scan.s[..scan.at].ends_with(b"...") {
            self.typed &= self.angle > 0 || self.typed && known == b'Y';
            let of = scan.s[..scan.at].trim_ascii_end();
            let of = of.strip_suffix(b".").unwrap_or(of);
            let from = of.iter().rposition(|b| !is_word(*b)).map_or(0, |at| at + 1);
            let built_in = matches!(
                &of[from..],
                b"Array"
                    | b"Date"
                    | b"JSON"
                    | b"Math"
                    | b"Number"
                    | b"Object"
                    | b"Promise"
                    | b"String"
            );
            return match scan.kind_of(words::TS_MEMBERS, word) {
                0 if built_in => b'k',
                0 if mode == ARGUMENTS => b'P',
                kind => kind,
            };
        }
        if self.typed {
            return match word {
                b"extends" | b"is" | b"new" | b"keyof" | b"infer" | b"readonly" => b'k',
                b"typeof" => b'I',
                b"in" | b"as" => b'X',
                b"undefined" | b"null" | b"void" => b'Y',
                _ if known == b'Y' => b'Y',
                _ => b'I',
            };
        }
        match before {
            b"function" => {
                self.opens = PARAMETERS;
                return b'U';
            }
            b"interface" => return b'U',
            b"declare" if word == b"module" => return b'X',
            b"type" => return b'I',
            b"as" if mode == NAMES || mode == 0 && last != b')' => return b'I',
            _ => {}
        }
        if matches!(mode, CLASS | INTERFACE) && (start || is_word(last)) && !self.valued {
            let modifier = matches!(
                word,
                b"private"
                    | b"protected"
                    | b"public"
                    | b"readonly"
                    | b"static"
                    | b"abstract"
                    | b"async"
                    | b"declare"
                    | b"override"
                    | b"get"
                    | b"set"
            );
            if modifier && leads {
                self.start = true;
                return match word {
                    b"get" | b"set" => b'o',
                    b"abstract" => b'X',
                    _ => known,
                };
            }
            return b'U';
        }
        if rest.starts_with(b"=>") && last != b')' {
            return b'P';
        }
        match mode {
            OBJECT if start && !(word == b"async" && leads) => {
                self.start = next == b'(';
                return b'l';
            }
            PATTERN => return if next == b':' { b'U' } else { b'P' },
            TAKEN | PARAMETERS if self.valued && known > 0 => return known,
            TAKEN | PARAMETERS if matches!(known, 0 | b't') || next == b':' => return b'P',
            TYPES => return b'X',
            INDEX if matches!(scan.outer(), CLASS | INTERFACE) => {
                return if word == b"in" { b'X' } else { b'U' }
            }
            _ => {}
        }
        match word {
            b"class" => self.opens = CLASS,
            b"case" => self.case = true,
            b"interface" if leads => self.opens = INTERFACE,
            b"import" => self.opens = NAMES,
            b"export" if matches!(next, b'{' | b't') => self.opens = NAMES,
            b"const" | b"let" | b"var" if matches!(next, b'{' | b'[') => self.opens = PATTERN,
            b"const" | b"function" | b"enum" | b"namespace" | b"module" | b"abstract" => {
                self.opens = 0
            }
            b"as" | b"satisfies" if mode != NAMES && last != b'*' => self.typed = true,
            b"type" if self.opens == NAMES && leads => return b'X',
            _ => {}
        }
        let contextual = matches!(
            word,
            b"type"
                | b"get"
                | b"set"
                | b"from"
                | b"as"
                | b"is"
                | b"namespace"
                | b"declare"
                | b"abstract"
                | b"module"
                | b"readonly"
                | b"of"
                | b"interface"
                | b"async"
        );
        match known {
            _ if contextual && !leads && !(word == b"async" && next == b'(') => {}
            b'Y' | 0 => {}
            _ => return known,
        }
        match mode {
            ARGUMENTS if !self.chosen => b'P',
            _ => 0,
        }
    }
}
