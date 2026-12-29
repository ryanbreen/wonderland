//! Languages whose words count by where they are in a command, and those with texts of many
//! kinds: shells, make, and Dockerfiles.
use super::{is_blank, is_word, words, Scan};

const PLAIN: u8 = 1;
const QUOTED: u8 = 2;
const BACK: u8 = 3;
const RUN: u8 = 4;
const SUM: u8 = 5;
const VALUE: u8 = 6;
const HERE: u8 = 7;
const HERE_PLAIN: u8 = 8;
const LIST: u8 = 9;
const ANSI: u8 = 10;
/// The commands of an if, a loop, or a case, and those of a function or a group.
const BODY: u8 = 11;
const GROUP: u8 = 12;
/// A line that names a function, whose { is in the next one, and a { that no function has.
const HEAD: u8 = 13;
const BRACES: u8 = 14;
/// The commands of <() and >().
const PROCESS: u8 = 15;

/// What a word of a command is, by what came before it.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// The name of a command.
    First,
    /// What a command gets.
    Rest,
    /// Names of variables, as after export, and options of set.
    Names,
    /// What echo prints.
    Print,
}

impl Scan<'_> {
    /// Whether a text of a shell with this mode goes on in the next line is known from the
    /// mode alone.
    fn shell_text(&mut self) {
        while !self.done() {
            match self.mode() {
                PLAIN => {
                    let next = self.find(self.at, |b| b == b'\'');
                    self.to(next, b'S');
                    if !self.done() {
                        self.put(1, b'o');
                        self.pop();
                        return;
                    }
                }
                ANSI => {
                    let next = self.find(self.at, |b| matches!(b, b'\'' | b'\\'));
                    self.to(next, b'S');
                    match self.peek(0) {
                        b'\\' => self.put(self.escape(), b'X'),
                        b'\'' => {
                            self.put(1, b'o');
                            self.pop();
                            return;
                        }
                        _ => {}
                    }
                }
                QUOTED => {
                    let next = self.find(self.at, |b| matches!(b, b'"' | b'\\' | b'$' | b'`'));
                    self.to(next, b'S');
                    match self.peek(0) {
                        b'"' => {
                            self.put(1, b'o');
                            self.pop();
                            return;
                        }
                        b'\\' if self.peek(1) == 0 => self.put(1, b'S'),
                        b'\\' => self.put(self.escape(), b'X'),
                        b'`' => {
                            self.put(1, b'X');
                            self.push(BACK);
                        }
                        b'$' => self.expansion(b'S'),
                        _ => {}
                    }
                }
                BACK => {
                    let next = self.find(self.at, |b| b == b'`');
                    self.to(next, b'X');
                    if !self.done() {
                        self.put(1, b'X');
                        self.pop();
                        return;
                    }
                }
                VALUE => {
                    let next = self.find(self.at, |b| matches!(b, b'}' | b'$' | b'"' | b'\''));
                    // After another $ or a quotation mark there is no name.
                    let start = self.s[..self.at].iter().rposition(|&b| b == b'{');
                    let inner = &self.s[start.unwrap_or(0)..self.at];
                    match self.before() {
                        b'{' | b'#' | b'[' => self.value_part(next),
                        _ if inner.contains(&b'[') && !inner.contains(&b']') => {
                            self.value_part(next)
                        }
                        _ if self.peek(0) == b':' && self.peek(1).is_ascii_digit() => {
                            self.to(next, b'o')
                        }
                        _ => self.at = next,
                    }
                    match self.peek(0) {
                        b'}' => {
                            self.put(1, b'P');
                            self.pop();
                            return;
                        }
                        b'$' => self.expansion(b'P'),
                        b'"' => {
                            self.put(1, b'o');
                            self.push(QUOTED);
                        }
                        b'\'' => {
                            self.put(1, b'o');
                            self.to(self.find(self.at, |b| b == b'\''), b'S');
                            self.put(1, b'o');
                        }
                        _ => {}
                    }
                }
                SUM => {
                    let b = self.peek(0);
                    if self.starts(b"))") {
                        self.put(2, b'P');
                        self.pop();
                        return;
                    }
                    match b {
                        b'$' => self.expansion(b'X'),
                        b'0'..=b'9' => {
                            let (to, _) = self.number();
                            self.to(to, b'N');
                        }
                        _ if is_word(b) => self.to(self.word_end(self.at), b'X'),
                        _ => self.put(1, b'X'),
                    }
                }
                HERE => {
                    let next = self.find(self.at, |b| matches!(b, b'\\' | b'$' | b'`'));
                    self.to(next, b'S');
                    match self.peek(0) {
                        b'$' => self.expansion(b'S'),
                        b'`' => {
                            self.put(1, b'X');
                            self.push(BACK);
                        }
                        b'\\' => self.put(2, b'X'),
                        _ => {}
                    }
                }
                HERE_PLAIN => self.to(self.s.len(), b'S'),
                _ => return,
            }
        }
    }
    /// A part of ${}: the name, and what is done with its value.
    fn value_part(&mut self, end: usize) {
        while self.at < end {
            let b = self.peek(0);
            match b {
                b'^' | b',' if self.before() != b'{' => return self.to(end, b'o'),
                b':' if self.peek(1).is_ascii_digit() => self.to(end, b'o'),
                b':' | b'#' | b'%' | b'/' if self.before() != b'{' => {
                    let more = match b {
                        b':' => b":-+=?".contains(&self.peek(1)),
                        b'/' => b"/#%".contains(&self.peek(1)),
                        _ => self.peek(1) == b,
                    };
                    self.put(1 + usize::from(more), b'o');
                    let second = self.s[self.at..end].iter().position(|&c| c == b'/');
                    if let Some(on) = second.filter(|_| b == b'/') {
                        self.at += on;
                        self.put(1, b'o');
                    }
                    // What comes after it is not a name.
                    return self.at = end;
                }
                b'@' if self.before() == b'[' => self.at += 1,
                _ => {
                    let to = self.word_end(self.at).max(self.at + 1);
                    self.to(to.min(end), b'P');
                }
            }
        }
    }
    /// What starts with a $, or that sign alone, which is of the kind of what is around it.
    fn expansion(&mut self, around: u8) {
        match self.peek(1) {
            b'(' if self.peek(2) == b'(' => {
                self.put(3, b'P');
                self.push(SUM);
            }
            b'(' => {
                self.put(2, b'P');
                self.push(RUN);
            }
            b'{' => {
                self.put(2, b'P');
                self.push(VALUE);
                if self.peek(0) == b'#' && self.peek(1) != b'}' {
                    self.put(1, b'P');
                }
            }
            b if is_word(b) => {
                let to = match b.is_ascii_digit() {
                    true => self.at + 2,
                    false => self.word_end(self.at + 1),
                };
                self.to(to, b'P');
            }
            b if b"@*#?$!-".contains(&b) => self.put(2, b'P'),
            _ => self.put(1, around),
        }
    }

    /// The code of a shell up to the end of the line, or of the $() that it is in.
    fn shell_code(&mut self) {
        self.deeper(Self::shell_words);
    }
    fn shell_words(&mut self) {
        let mut depth = self.state & super::MODES;
        let inner = matches!(self.mode(), RUN | PROCESS);
        let plain = if inner { b'X' } else { 0 };
        let mut place = Place::First;
        // The } of a function that starts in this line is of its kind.
        let mut function = false;
        // The kind of what has none of its own in a condition: after if, and after while.
        let mut within = 0;
        // The kind of the options of a command.
        while !self.done() {
            if self.state & super::MODES != depth {
                if matches!(self.mode(), RUN | PROCESS) {
                    // The rest of the $() is in the next turn.
                    self.shell_code();
                } else if matches!(self.mode(), HERE | HERE_PLAIN) {
                    self.at = self.s.len();
                } else {
                    self.shell_text();
                }
                continue;
            }
            let b = self.peek(0);
            let body = self.mode() == BODY;
            let nested = within > 0 || body || matches!(self.mode(), GROUP | BRACES | RUNS);
            let options = if within > 0 || body { b'c' } else { b'X' };
            match b {
                b' ' | b'\t' => {
                    let kind = match place {
                        Place::Print => b'S',
                        _ if within == b'r' => b'r',
                        _ => 0,
                    };
                    self.put(1, kind);
                }
                b'#' if self.at == 0
                    || matches!(self.before(), b' ' | b'\t' | b';' | b'(' | b')') =>
                {
                    self.comment(self.s.len(), b'C');
                }
                b'\\' => {
                    let kind = match self.peek(1) {
                        0 if self.mode() == RUNS => b'o',
                        0 => 0,
                        _ => b'X',
                    };
                    self.put(2, kind);
                    place = if place == Place::First {
                        Place::Rest
                    } else {
                        place
                    };
                }
                b'\'' => {
                    self.put(1, b'o');
                    self.push(PLAIN);
                    place = if place == Place::First {
                        Place::Rest
                    } else {
                        place
                    };
                }
                b'"' => {
                    if place == Place::First && !inner && self.pattern() {
                        continue;
                    }
                    self.put(1, b'o');
                    self.push(QUOTED);
                    place = if place == Place::First {
                        Place::Rest
                    } else {
                        place
                    };
                }
                b'$' if self.peek(1) == b'\'' => {
                    self.put(2, b'o');
                    self.push(ANSI);
                }
                b'$' => {
                    if place == Place::First && !inner && self.pattern() {
                        continue;
                    }
                    self.expansion(plain);
                    place = if place == Place::First {
                        Place::Rest
                    } else {
                        place
                    };
                }
                b'`' => {
                    self.put(1, b'X');
                    self.push(BACK);
                }
                b')' if inner => {
                    self.put(1, b'P');
                    return self.pop();
                }
                b')' if self.mode() == LIST => {
                    self.put(1, b'P');
                    self.pop();
                    return;
                }
                b';' if self.peek(1) == b';' => {
                    self.put(2 + usize::from(self.peek(2) == b'&'), b'T');
                    place = Place::First;
                }
                b';' => {
                    let kind = match () {
                        () if inner => b'X',
                        () if nested => b'o',
                        () => 0,
                    };
                    self.put(1, kind);
                    place = Place::First;
                }
                b'&' | b'|' if self.peek(1) == b || b == b'|' => {
                    let count = 1 + usize::from(self.peek(1) == b);
                    let printed = count == 1 && place == Place::Print;
                    let plain = printed || !nested && !inner;
                    self.put(count, if plain { 0 } else { b'o' });
                    place = Place::First;
                }
                b'&' if self.peek(1) != b'>' => {
                    self.put(1, if nested { b'o' } else { 0 });
                    place = Place::First;
                }
                b'(' if self.peek(1) == b'(' && place == Place::First => {
                    self.put(2, b'e');
                    let end = self.find_text(self.at, b"))");
                    while self.at < end.unwrap_or(self.s.len()) {
                        match self.peek(0) {
                            b'0'..=b'9' => self.to(self.number().0, b'N'),
                            b'$' => self.expansion(0),
                            b if is_word(b) || is_blank(b) => self.at += 1,
                            b'<' | b'>' if within == b'c' => self.put(1, b'c'),
                            _ => self.put(1, b'o'),
                        }
                        if self.state & super::MODES != depth {
                            break;
                        }
                    }
                    if self.starts(b"))") {
                        self.put(2, b'e');
                    }
                }
                b'<' | b'>' | b'&' => {
                    if self.starts(b"<<") && self.peek(2) != b'<' {
                        let from = self.at;
                        let dash = usize::from(self.peek(2) == b'-');
                        let start = self.find(from + 2 + dash, |b| !is_blank(b));
                        let to = self.find(start, |b| is_blank(b) || b"|&;<>()".contains(&b));
                        let raw = &self.s[start..to];
                        let word: Vec<u8> = raw
                            .iter()
                            .copied()
                            .filter(|b| !b"'\"\\".contains(b))
                            .collect();
                        if word.is_empty() || !self.remember(&word) {
                            self.put(2, b'o');
                            continue;
                        }
                        let plain = word.len() < raw.len();
                        self.to(to, b'o');
                        // Measured: the rest of the line is a part of the text.
                        self.push(if plain { HERE_PLAIN } else { HERE });
                        self.shell_text();
                        return;
                    }
                    let kind = match within {
                        b'c' | b'r' => within,
                        _ if body => b'c',
                        _ => b'o',
                    };
                    if self.starts(b"<(") || self.starts(b">(") {
                        self.put(1, kind);
                        self.put(1, b'P');
                        self.push(PROCESS);
                        continue;
                    }
                    while b"<>&|".contains(&self.peek(0)) && !self.starts(b"<(") {
                        let b = self.peek(0);
                        self.put(1, if b == b'&' { b'o' } else { kind });
                    }
                    if self.before() == b'&' {
                        let to = self.find(self.at, |b| !(b.is_ascii_digit() || b == b'-'));
                        self.to(to, if kind == b'o' { b'o' } else { b'N' });
                    }
                    if place != Place::Print {
                        place = if place == Place::First {
                            Place::First
                        } else {
                            Place::Rest
                        };
                    }
                }
                b'[' if self.peek(1) == b'[' && place == Place::First => {
                    self.put(2, b'e');
                    self.condition(b"]]");
                    place = Place::Rest;
                }
                b'[' if matches!(self.peek(1), b' ' | b'\t') && place == Place::First => {
                    self.put(1, b'o');
                    self.condition(b"]");
                    place = Place::Rest;
                }
                b'!' if within > 0 && is_blank(self.peek(1)) => self.put(1, b'c'),
                b'!' if place == Place::First => self.put(1, if within > 0 { b'c' } else { b'o' }),
                b'{' if place == Place::First => {
                    // Alone in a line it can be that of a function.
                    self.put(1, b'e');
                    if self.at == 1 && self.done() {
                        self.push(BRACES);
                    }
                }
                b'}' if place == Place::First => {
                    let closes = self.at == 0 || std::mem::take(&mut function);
                    let named = closes && self.mode() != BRACES;
                    self.put(1, if named { b'U' } else { b'e' });
                    if matches!(self.mode(), GROUP | BRACES) && closes {
                        self.pop();
                        depth = self.state & super::MODES;
                    }
                }
                b'(' if place == Place::First && !inner => {
                    self.put(1, b'P');
                    self.push(RUN);
                }
                b'(' | b')' => {
                    self.put(1, plain);
                    place = Place::First;
                }
                b'-' | b'+' if place != Place::First && (is_blank(self.before())) => {
                    let to = self.find(self.at + 1, |b| !(is_word(b) || b == b'-'));
                    let before = self.s[..self.at].trim_ascii_end();
                    let status = before.ends_with(b"exit") || before.ends_with(b"return");
                    let kind = match place {
                        _ if status => b'N',
                        _ if inner => b'X',
                        _ if to == self.at + 1 => 0,
                        Place::Print => b'S',
                        _ if b == b'+' => 0,
                        _ => options,
                    };
                    self.to(to, kind);
                }
                _ => {
                    self.shell_word(&mut place, &mut within, plain);
                    function |= self.before() == b'{';
                    if matches!(self.mode(), BODY | GROUP | BRACES | HEAD | 0) {
                        depth = self.state & super::MODES;
                    }
                }
            }
        }
    }

    /// The pattern of a case, up to its ), if one is here.
    fn pattern(&mut self) -> bool {
        if self.at < self.no_pattern {
            return false;
        }
        let mut at = self.at;
        let (mut quote, mut quoted) = (0, false);
        let end = loop {
            let fails = match self.s.get(at) {
                None => true,
                Some(&b) if quote > 0 => {
                    if b == quote {
                        quote = 0;
                    }
                    false
                }
                Some(&b @ (b'"' | b'\'')) => {
                    (quote, quoted) = (b, true);
                    false
                }
                Some(b')') => break at,
                Some(b'(' | b';' | b'&' | b'=' | b'<' | b'>' | b'`') => true,
                Some(b' ') => {
                    // Blanks are only around a bar.
                    let next = self.find(at, |b| !is_blank(b));
                    let before = self.s[..at].trim_ascii_end().last();
                    let bar = matches!(self.s.get(next), Some(b'|' | b')'));
                    at = next - 1;
                    !bar && before != Some(&b'|')
                }
                _ => false,
            };
            if fails {
                if !quoted {
                    // What starts later comes to the same place.
                    self.no_pattern = at + 1;
                }
                return false;
            }
            at += 1;
        };
        while self.at < end {
            match self.peek(0) {
                b'|' if is_blank(self.before()) => self.put(1, b'c'),
                b @ (b'"' | b'\'') => {
                    self.put(1, b'o');
                    let to = self.find_before(self.at, end, |own| own == b);
                    self.to(to, b'S');
                    self.put(1, b'o');
                }
                _ => self.at += 1,
            }
        }
        self.put(1, b'T');
        true
    }

    /// What [ and [[ compare, up to the end of that.
    fn condition(&mut self, end: &[u8]) {
        let depth = self.state;
        // Whether the text in quotation marks is what = compares, and they are a part of it.
        let mut compared = false;
        while !self.done() {
            if self.state != depth {
                match self.mode() {
                    RUN | PROCESS => self.shell_code(),
                    _ => self.shell_text(),
                }
                if compared && self.state == depth {
                    self.again(self.at - 1, b'S');
                    compared = false;
                }
                continue;
            }
            let b = self.peek(0);
            if self.starts(end) && is_blank(self.before()) {
                return self.put(end.len(), if end.len() == 2 { b'e' } else { b'o' });
            }
            match b {
                b'"' => {
                    self.put(1, b'o');
                    self.push(QUOTED);
                }
                b'\'' => {
                    self.put(1, b'o');
                    self.push(PLAIN);
                }
                b'$' => self.expansion(b'S'),
                b'`' => {
                    self.put(1, b'X');
                    self.push(BACK);
                }
                b'-' if is_blank(self.before()) => {
                    let to = self.word_end(self.at + 1);
                    self.to(to, b'c');
                }
                b'=' | b'!' | b'<' | b'>' => {
                    let to = self.find(self.at, |b| !b"=!<>~".contains(&b));
                    let alone = end.len() == 1 && self.s[self.at..to] == *b"=";
                    self.to(to, b'c');
                    self.blanks();
                    match self.peek(0) {
                        b if alone && is_word(b) => self.to(self.word_end(self.at), b'S'),
                        b @ (b'"' | b'\'') if alone => {
                            self.put(1, b'S');
                            self.push(if b == b'"' { QUOTED } else { PLAIN });
                            compared = true;
                        }
                        _ => {}
                    }
                }
                b'&' | b'|' => self.put(2, b'S'),
                b'0'..=b'9' if is_blank(self.before()) => {
                    let to = self.word_end(self.at);
                    self.to(to, b'N');
                }
                b'[' | b']' => self.put(1, b'e'),
                b';' => return,
                _ if is_blank(b) => self.at += 1,
                _ if end.len() == 2 => self.put(1, b'S'),
                _ => self.at += 1,
            }
        }
    }

    /// The name of what gets a value, which stands out if the shell knows it, but only in the
    /// body of a command.
    fn variable(&mut self, to: usize, within: bool) -> bool {
        let inside = within || matches!(self.mode(), BODY | GROUP | BRACES);
        let known = inside && self.kind_of(words::SH, &self.s[self.at..to]) == b'P';
        self.to(to, if known { b'P' } else { b'I' });
        known
    }

    fn shell_word(&mut self, place: &mut Place, within: &mut u8, plain: u8) {
        if *place == Place::First && !matches!(self.mode(), RUN | PROCESS) && self.pattern() {
            return;
        }
        let from = self.at;
        let to = self.find(from, |b| is_blank(b) || b"\"'$`;&|<>(){}\\".contains(&b));
        let to = to.max(from + 1);
        let word = &self.s[from..to];
        let name = self.word_end(from);
        let next = self.s.get(to).copied().unwrap_or(0);
        if *place == Place::First {
            // A function, or something that a variable gets.
            let open = self.find(to, |b| !is_blank(b));
            if self.s[open..].starts_with(b"()") {
                self.to(open + 2, b'U');
                self.blanks();
                return self.opening();
            }
            let index = match self.s.get(name) {
                Some(b'[') => self.find(name, |b| b == b']') + 1,
                _ => name,
            };
            let sign = match self.s.get(index) {
                Some(b'=') => 1,
                Some(b'+') if self.s.get(index + 1) == Some(&b'=') => 2,
                _ => 0,
            };
            if sign > 0 && name > from && !word[0].is_ascii_digit() {
                let known = self.variable(name, *within > 0);
                if known && index == name && sign == 1 {
                    self.put(1, b'o');
                    return self.value();
                }
                if index > name {
                    self.put(1, b'P');
                    let quoted = matches!(self.peek(0), b'"' | b'\'');
                    if quoted {
                        self.put(1, b'o');
                        self.to(index - 2, b'S');
                        self.put(1, b'o');
                    }
                    self.at = index - 1;
                    self.put(1, b'P');
                }
                self.at = index + sign;
                return self.value();
            }
            let control = match word {
                b"if" | b"elif" => {
                    *within = b'c';
                    if word == b"elif" && self.mode() == BODY {
                        self.pop();
                    }
                    b'c'
                }
                b"while" | b"until" => {
                    *within = b'r';
                    b'T'
                }
                b"then" | b"else" | b"fi" | b"do" | b"done" | b"esac" => {
                    *within = 0;
                    if word != b"else" {
                        match word {
                            b"then" | b"do" => self.nest(BODY),
                            _ if self.mode() == BODY => self.pop(),
                            _ => {}
                        }
                    }
                    b'c'
                }
                b"case" => {
                    self.to(to, b'c');
                    self.blanks();
                    let end = self.find_text(self.at, b" in");
                    let state = self.state;
                    while self.at < end.unwrap_or(self.s.len()) {
                        match self.peek(0) {
                            b'"' => {
                                self.put(1, b'o');
                                self.push(QUOTED);
                            }
                            b'$' => self.expansion(plain),
                            _ => self.at += 1,
                        }
                        while self.state != state && !self.done() {
                            match self.mode() {
                                RUN | PROCESS => self.shell_code(),
                                _ => self.shell_text(),
                            }
                        }
                    }
                    if self.starts(b" in") {
                        self.put(3, b'c');
                    }
                    return self.nest(BODY);
                }
                b"for" | b"select" => {
                    let kind = if word == b"for" { b'T' } else { b'c' };
                    self.to(to, kind);
                    if self.s[to..].starts_with(b" ((") {
                        self.put(1, kind);
                    }
                    self.blanks();
                    if self.starts(b"((") {
                        self.put(2, kind);
                        let end = self.find_text(self.at, b"))").unwrap_or(self.s.len());
                        while self.at < end {
                            match self.peek(0) {
                                b'0'..=b'9' => {
                                    let to = self.number().0;
                                    let last = matches!(self.s.get(to), Some(b';' | b','));
                                    let first = self.s[..self.at].trim_ascii_end();
                                    let given = last && first.ends_with(b"=");
                                    self.to(to, if given { b'S' } else { b'N' });
                                }
                                b'<' | b'>' | b'=' | b'!' => self.put(1, b'c'),
                                _ => self.put(1, kind),
                            }
                        }
                        self.put(2, b'T');
                        return;
                    }
                    self.at = self.word_end(self.at);
                    self.blanks();
                    if self.starts(b"in") && !is_word(self.peek(2)) {
                        self.put(2, kind);
                    }
                    *place = Place::Rest;
                    return;
                }
                b"function" => {
                    self.to(to, b'U');
                    self.blanks();
                    self.to(self.find(self.at, |b| b == b'{'), b'U');
                    return self.opening();
                }
                b"time" => return self.at = to,
                _ => 0,
            };
            if control > 0 {
                let test = matches!(word, b"if" | b"elif" | b"while" | b"until");
                return self.to(to + usize::from(test), control);
            }
            let known = match self.s[..from].ends_with(b"$(") && word == b"cat" {
                true => 0,
                false => self.kind_of(words::SH, word),
            };
            let known = if known == b'P' { 0 } else { known };
            *place = match word {
                b"export" | b"readonly" | b"local" | b"declare" | b"typeset" | b"set"
                | b"unset" | b"alias" | b"let" => Place::Names,
                b"echo" | b"print" if known > 0 => Place::Print,
                _ => Place::Rest,
            };
            return self.to(to, if known > 0 { known } else { plain });
        }
        let digits = word.iter().all(u8::is_ascii_digit);
        match *place {
            Place::Names if name > from && !digits => {
                let given = matches!(self.s.get(name), Some(b'=' | b'[' | b'+'));
                let before = self.s[..from].trim_ascii_end();
                let before = before.rsplit(|b| b";&|".contains(b)).next();
                let before = before.unwrap_or_default().trim_ascii_start();
                let named = given || before.starts_with(b"set") || before.starts_with(b"unset");
                let known = named && self.variable(name, false);
                self.at = name;
                match self.peek(0) {
                    b'=' => {
                        self.put(1, if known { b'o' } else { 0 });
                        self.value();
                    }
                    b'[' | b'+' => {
                        self.at = self.find(self.at, |b| matches!(b, b'=' | b' '));
                        if self.peek(0) == b'=' {
                            self.at += 1;
                            self.value();
                        }
                    }
                    _ => self.at = to.max(self.at),
                }
            }
            Place::Print => self.to(
                to,
                if digits && matches!(next, b'<' | b'>') {
                    b'N'
                } else {
                    b'S'
                },
            ),
            _ if digits => self.to(to, b'N'),
            _ if *within == b'r' => self.to(to, b'r'),
            _ => self.to(to, plain),
        }
    }
    /// The { of a function, which can be in the next line.
    fn opening(&mut self) {
        if self.peek(0) == b'{' {
            self.put(1, b'U');
            self.nest(GROUP);
        } else if self.done() {
            self.nest(HEAD);
        }
    }
    /// Opens what holds commands. In $() that makes no difference.
    fn nest(&mut self, mode: u8) {
        if matches!(self.mode(), 0 | BODY | GROUP | BRACES | RUNS) {
            self.push(mode);
        }
    }
    /// What a variable gets.
    fn value(&mut self) {
        match self.peek(0) {
            b'(' => {
                self.put(1, b'P');
                self.push(LIST);
                self.list();
            }
            b'0'..=b'9' => {
                let to = self.word_end(self.at);
                let end = self.s.get(to).is_none_or(|b| b" \t;&|)".contains(b));
                let whole = end && self.s[self.at..to].iter().all(u8::is_ascii_digit);
                self.to(to, if whole { b'N' } else { 0 });
                self.plain_rest();
            }
            _ => self.plain_rest(),
        }
    }
    /// The rest of a word that has no kind of its own.
    fn plain_rest(&mut self) {
        let to = self.find(self.at, |b| is_blank(b) || b"\"'$`;&|<>()".contains(&b));
        self.at = to;
    }
    /// The values between the ( and the ) of a list.
    fn list(&mut self) {
        let depth = self.state;
        while !self.done() {
            if self.state != depth {
                match self.mode() {
                    RUN | PROCESS => self.shell_code(),
                    _ => self.shell_text(),
                }
                continue;
            }
            match self.peek(0) {
                b')' => {
                    self.put(1, b'P');
                    return self.pop();
                }
                b'"' => {
                    self.put(1, b'o');
                    self.push(QUOTED);
                }
                b'\'' => {
                    self.put(1, b'o');
                    self.push(PLAIN);
                }
                b'$' if self.peek(1) == b'\'' => {
                    self.put(2, b'o');
                    self.push(ANSI);
                }
                b'$' => self.expansion(0),
                b'#' if self.at == 0 || is_blank(self.before()) => self.comment(self.s.len(), b'C'),
                b'[' => {
                    let end = self.find(self.at, |b| b == b']') + 1;
                    self.to(end, b'P');
                }
                b'0'..=b'9' if !is_word(self.before()) => {
                    let to = self.word_end(self.at);
                    self.to(to, b'N');
                }
                _ => self.at += 1,
            }
        }
    }
}

pub(super) fn shell(scan: &mut Scan) {
    if matches!(scan.mode(), HERE | HERE_PLAIN) && scan.s.trim_ascii_start() == scan.remembered() {
        scan.to(scan.s.len(), b'o');
        return scan.pop();
    }
    while !scan.done() {
        match scan.mode() {
            HEAD => {
                scan.pop();
                if scan.peek(0) == b'{' {
                    scan.opening();
                }
            }
            0 | RUN | PROCESS | BODY | GROUP | BRACES => scan.shell_code(),
            LIST => scan.list(),
            _ => scan.shell_text(),
        }
    }
}

/// A definition, where every line is a part of it, and a rule's command that goes on.
const DEFINE: u8 = 20;
const RECIPE: u8 = 21;
const MORE: u8 = 22;

fn make_text(scan: &mut Scan, end: usize, kind: u8) {
    while scan.at < end {
        let b = scan.peek(0);
        match b {
            b'$' if matches!(scan.peek(1), b'(' | b'{') => scan.deeper(reference),
            b'$' if scan.peek(1) == b'$' => scan.put(2, if kind == b'S' { b'I' } else { kind }),
            b'$' if scan.peek(1) != 0 => scan.put(2, b'I'),
            b'#' if scan.at == 0 || scan.before() != b'\\' => scan.comment(scan.s.len(), b'C'),
            b'"' | b'\'' if kind == b'N' => {
                let close = scan.find_before(scan.at + 1, end, |own| own == b);
                scan.put(1, b'S');
                make_text(scan, close, b'S');
                scan.put(1, b'S');
            }
            _ => {
                let sign = |b| matches!(b, b'$' | b'#' | b'"' | b'\'');
                scan.to(scan.find_before(scan.at + 1, end, sign), kind);
            }
        }
    }
}
/// $(...) with what is in it.
fn reference(scan: &mut Scan) {
    let close = if scan.peek(1) == b'(' { b')' } else { b'}' };
    let open = scan.peek(1);
    scan.put(2, b'I');
    let to = scan.find(scan.at, |b| !(b.is_ascii_lowercase() || b == b'-'));
    if scan.s.get(to).is_some_and(|b| is_blank(*b)) {
        let kind = scan.kind_of(words::MAKE_FUNCTIONS, &scan.s[scan.at..to]);
        scan.to(to, if kind > 0 { kind } else { b'I' });
    }
    let mut depth = 1;
    while !scan.done() && depth > 0 {
        let b = scan.peek(0);
        if b == b'$' && matches!(scan.peek(1), b'(' | b'{') {
            scan.deeper(reference);
            continue;
        }
        depth += usize::from(b == open);
        depth -= usize::from(b == close);
        scan.put(1, b'I');
    }
}
pub(super) fn make(scan: &mut Scan) {
    let s = scan.s;
    let whole = s.len();
    let goes_on = s.ends_with(b"\\");
    match scan.mode() {
        DEFINE => {
            let word = s.trim_ascii();
            if word.starts_with(b"endef") {
                scan.pop();
                return scan.to(whole, b'D');
            }
            while !scan.done() {
                match scan.peek(0) {
                    b'$' if matches!(scan.peek(1), b'(' | b'{') => scan.deeper(reference),
                    b'$' => scan.put(2, b'I'),
                    _ => scan.to(scan.find(scan.at + 1, |b| b == b'$'), b'D'),
                }
            }
            return;
        }
        MORE => {
            if !goes_on {
                scan.pop();
            }
            let end = whole - usize::from(goes_on);
            make_text(scan, end, 0);
            return scan.to(whole, b'X');
        }
        _ => {}
    }
    if s.starts_with(b"\t") || scan.mode() == RECIPE {
        if s.starts_with(b"\t") {
            let signs = scan.find(1, |b| !b"@-+".contains(&b));
            scan.to(signs, if signs > 1 { b'X' } else { b'N' });
        }
        let end = whole - usize::from(goes_on);
        make_text(scan, end, b'N');
        scan.to(whole, b'X');
        return scan.change(if goes_on { RECIPE } else { 0 });
    }
    let start = scan.find(0, |b| !is_blank(b));
    let to = scan.find(start, |b| {
        !(b.is_ascii_alphanumeric() || b"_-.%/".contains(&b))
    });
    let word = &s[start..to];
    let kind = scan.kind_of(words::MAKE, word);
    let after = scan.find(to, |b| !is_blank(b));
    let sets = |at: usize| {
        let rest = &s[at..];
        [&b"="[..], b":=", b"::=", b"?=", b"+=", b"!="]
            .iter()
            .any(|sign| rest.starts_with(sign))
    };
    if goes_on && s.first() != Some(&b'#') {
        scan.push(MORE);
    }
    let end = whole - usize::from(goes_on);
    if start < whole && s[start] == b'#' {
        return scan.comment(whole, b'C');
    }
    if kind > 0 && !sets(after) {
        scan.at = start;
        match word {
            b"define" => {
                scan.to(whole, b'D');
                scan.push(DEFINE);
                return;
            }
            b"include" | b"-include" | b"sinclude" => {
                while !scan.done() {
                    match scan.peek(0) {
                        b'$' => make_text(scan, whole.min(scan.at + 1), b'i'),
                        _ => scan.to(scan.find(scan.at + 1, |b| b == b'$'), b'i'),
                    }
                }
                return;
            }
            b"else" => {
                let next = scan.find(to, |b| !is_blank(b));
                scan.to(scan.word_end(next), b'p');
            }
            _ => scan.to(to, kind),
        }
        if kind == b'p' {
            return make_text(scan, end, 0);
        }
        // export and override can have a variable after them.
        scan.blanks();
        let to = scan.find(scan.at, |b| !(is_word(b) || b == b'-'));
        if sets(scan.find(to, |b| !is_blank(b))) {
            scan.to(to, b'I');
        }
        make_text(scan, end, 0);
    } else if sets(after) {
        scan.at = start;
        scan.to(to, b'I');
        let sign = scan.find(after, |b| b == b'=') + 1;
        scan.at = scan.at.max(sign);
        make_text(scan, end, 0);
    } else {
        // The names of a rule, up to the colon.
        let colon = target(s);
        let pattern = colon.is_some_and(|colon| s[..colon].contains(&b'%'));
        if let Some(colon) = colon {
            let name = s[start..colon].trim_ascii();
            let special = name.starts_with(b".")
                && name[1..]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || *b == b'_')
                && name.len() > 1;
            while scan.at < colon {
                match scan.peek(0) {
                    b'$' => make_text(scan, (scan.at + 1).min(colon), b'U'),
                    _ => scan.to(
                        scan.find_before(scan.at + 1, colon, |b| b == b'$'),
                        if special { b'T' } else { b'U' },
                    ),
                }
            }
            let colons = scan.find(scan.at, |b| b != b':');
            scan.to(colons, if special { b'T' } else { b'U' });
        }
        while pattern && scan.at < end {
            let sign = scan.find_before(scan.at, end, |b| b == b'%');
            make_text(scan, sign, 0);
            if scan.at < end {
                scan.put(1, b'I');
            }
        }
        make_text(scan, end, 0);
    }
    if goes_on {
        scan.to(whole, b'X');
    }
}
/// Where the colon of a rule is, outside of $().
fn target(s: &[u8]) -> Option<usize> {
    let mut depth = 0;
    for (at, &b) in s.iter().enumerate() {
        match b {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            b':' if depth == 0 => return (s.get(at + 1) != Some(&b'=')).then_some(at),
            b'#' | b'=' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// The command of a RUN goes on in the next line.
const RUNS: u8 = 30;
const ARGUMENTS: u8 = 31;

pub(super) fn docker(scan: &mut Scan) {
    let start = scan.find(0, |b| !is_blank(b));
    if scan.s.get(start) == Some(&b'#') && matches!(scan.mode(), 0 | RUNS | ARGUMENTS) {
        return scan.comment(scan.s.len(), b'C');
    }
    let on = scan.s.ends_with(b"\\");
    if scan.mode() == 0 {
        let to = scan.word_end(start);
        let kind = scan.kind_of(words::DOCKER, &scan.s[start..to]);
        let word = scan.s[start..to].to_ascii_uppercase();
        scan.at = start;
        scan.to(to, kind);
        let mut runs = matches!(&word[..], b"RUN" | b"CMD" | b"ENTRYPOINT");
        // Options of the instruction.
        loop {
            scan.blanks();
            if !scan.starts(b"--") {
                break;
            }
            let end = scan.find(scan.at, is_blank);
            scan.to(end, b'X');
        }
        if word == b"HEALTHCHECK" && scan.starts(b"CMD") {
            scan.put(3, b'k');
            runs = true;
        }
        scan.push(if runs && scan.peek(0) != b'[' {
            RUNS
        } else {
            ARGUMENTS
        });
    }
    if scan.mode() == ARGUMENTS {
        while !scan.done() {
            match scan.peek(0) {
                b @ (b'"' | b'\'') if scan.s.starts_with(b"LABEL") => {
                    scan.put(1, b'S');
                    scan.quoted(b, b'S', b'h');
                }
                b @ (b'"' | b'\'') => {
                    scan.at += 1;
                    let from = scan.at;
                    let ended = scan.quoted(b, b'S', b'h');
                    // The marks around it have no color.
                    if let Some(out) = scan.out.as_mut().filter(|_| ended && scan.at > from) {
                        if let Some(last) = out.last_mut() {
                            last.to -= 1;
                        }
                    }
                }
                b'[' | b']' => scan.put(1, b'e'),
                b'$' => {
                    let to = match scan.peek(1) {
                        b'{' => scan.find(scan.at, |b| b == b'}') + 1,
                        _ => scan.word_end(scan.at + 1),
                    };
                    let from = scan.s.starts_with(b"FROM");
                    scan.to(to, if from { 0 } else { b'P' });
                }
                b if is_word(b) => {
                    let to = scan.word_end(scan.at);
                    let named = scan.s[scan.at..to].eq_ignore_ascii_case(b"as")
                        && scan.s.starts_with(b"FROM");
                    scan.to(to, if named { b'k' } else { 0 });
                }
                _ => scan.at += 1,
            }
        }
    } else {
        // The words after the instruction are those of a shell.
        let line = scan.state;
        while !scan.done() {
            match scan.mode() {
                RUNS | RUN | PROCESS | BODY | GROUP | BRACES => scan.shell_code(),
                LIST => scan.list(),
                _ => scan.shell_text(),
            }
        }
        if !on {
            scan.state = line;
        }
    }
    if !on {
        scan.state &= !super::MODES;
    }
}
