//! Perl and Ruby, whose texts have code in them and signs of your own around them.
use super::{is_blank, is_word, words, Scan};

/// Texts of Perl and Ruby between signs of their own, and a text after <<.
const PERL_TEXT: u8 = 40;
const PERL_PLAIN: u8 = 41;
const PERL_HERE: u8 = 42;
const PERL_HERE_PLAIN: u8 = 43;
const POD: u8 = 44;
const PERL_LIST: u8 = 45;
const END: u8 = 46;

fn close_of(open: u8) -> u8 {
    match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    }
}
/// Where the end is of a text that starts after a sign, with others of its kind in it.
fn text_end(scan: &Scan, from: usize, open: u8) -> usize {
    let close = close_of(open);
    let (mut at, mut depth) = (from, 1);
    while let Some(&b) = scan.s.get(at) {
        match b {
            b'\\' => at += 1,
            _ if b == close => {
                depth -= 1;
                if depth == 0 {
                    scan.spend(at - from);
                    return at;
                }
            }
            _ if b == open => depth += 1,
            _ => {}
        }
        at += 1;
    }
    scan.spend(at - from);
    scan.s.len()
}
impl Scan<'_> {
    /// A name of Perl with its sign, and what is taken out of it.
    fn perl_name(&mut self, within: u8) {
        let mut to = self
            .find(self.at, |b| !matches!(b, b'$' | b'@' | b'%' | b'#'))
            .max(self.at + 1);
        if self.s.get(to) == Some(&b'{') {
            let end = text_end(self, to + 1, b'{');
            self.to(end + 1, b'I');
        } else {
            let start = to;
            loop {
                to = self.word_end(to);
                if !self.s[to..].starts_with(b"::") {
                    break;
                }
                to += 2;
            }
            if to == start {
                // One such as $! and $_.
                to += 1;
            }
            self.to(to, b'I');
        }
        self.perl_index(within);
    }
    /// ->, [0], and {name} after a name.
    fn perl_index(&mut self, within: u8) {
        loop {
            if self.starts(b"->") && matches!(self.peek(2), b'[' | b'{') {
                self.put(2, b'I');
            }
            match self.peek(0) {
                b'[' if within == 0 || self.peek(1).is_ascii_digit() || self.peek(1) == b'$' => {
                    let end = text_end(self, self.at + 1, b'[');
                    self.put(1, b'I');
                    while self.at < end {
                        match self.peek(0) {
                            b'0'..=b'9' => self.to(self.number().0.min(end), b'N'),
                            b'$' => self.deeper(|scan| scan.perl_name(1)),
                            _ => self.put(1, b'I'),
                        }
                    }
                    self.put(1, b'I');
                }
                b'{' => {
                    let end = text_end(self, self.at + 1, b'{');
                    self.put(1, b'I');
                    let word = self.word_end(self.at) == end;
                    self.to(if word { end } else { self.at }, b'S');
                    while self.at < end {
                        match self.peek(0) {
                            b @ (b'\'' | b'"') => {
                                let close = self.find_before(self.at + 1, end, |own| own == b);
                                self.to((close + 1).min(end), b'S');
                            }
                            _ => {
                                let quote = |b| b == b'\'' || b == b'"';
                                self.to(self.find_before(self.at + 1, end, quote), b'I');
                            }
                        }
                    }
                    self.put(1, b'I');
                }
                _ => return,
            }
        }
    }
    fn perl_text(&mut self, end: usize, kind: u8, plain: bool) {
        while self.at < end {
            let next = self.find_before(self.at, end, |b| matches!(b, b'\\' | b'$' | b'@'));
            self.to(next, kind);
            if self.at >= end {
                return;
            }
            let named = |b: u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'{');
            match self.peek(0) {
                b'\\' => self.put(self.escape(), if plain { b'S' } else { b'X' }),
                b'$' if !plain && (is_word(self.peek(1)) || b"{!$&@".contains(&self.peek(1))) => {
                    self.perl_name(1)
                }
                b'@' if !plain && named(self.peek(1)) => self.perl_name(1),
                _ => self.put(1, kind),
            }
        }
    }
}

pub(super) fn perl(scan: &mut Scan) {
    match scan.mode() {
        END => {
            if !scan.starts(b"=") {
                return scan.to(scan.s.len(), b'C');
            }
        }
        POD => {
            let whole = scan.s.len();
            if scan.starts(b"=cut") {
                scan.pop();
            }
            return scan.to(whole, b'C');
        }
        PERL_HERE | PERL_HERE_PLAIN => {
            let end = scan.remembered();
            let whole = scan.s.len();
            if scan.s.trim_ascii_start() == end {
                scan.pop();
                return scan.to(whole, b'S');
            }
            let plain = scan.mode() == PERL_HERE_PLAIN;
            return scan.perl_text(whole, b'S', plain);
        }
        mode @ (PERL_TEXT | PERL_PLAIN | PERL_LIST) => {
            let open = scan.remembered().first().copied().unwrap_or(b'"');
            let end = text_end(scan, 0, open);
            scan.perl_text(end, b'S', mode != PERL_TEXT);
            if scan.done() {
                return;
            }
            scan.put(1, b'S');
            scan.pop();
        }
        _ => {}
    }
    if scan.at == 0 && scan.starts(b"=") && scan.peek(1).is_ascii_alphabetic() {
        scan.push(POD);
        return scan.to(scan.s.len(), b'C');
    }
    if scan.at == 0 && scan.starts(b"#!") {
        return scan.to(scan.s.len(), b'P');
    }
    let mut here = 0;
    // The word before, which says whether a / is a division.
    let mut value = false;
    // The brackets of the block that sort and the like take, if it ends in this line.
    let mut block = [usize::MAX; 2];
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'{' | b'}' if block.contains(&scan.at) => {
                scan.put(1, b'T');
                value = false;
            }
            b'#' => scan.comment(scan.s.len(), b'C'),
            b' ' | b'\t' => {
                scan.at += 1;
                continue;
            }
            b'"' | b'\'' | b'`' => {
                perl_quote(scan, b, 1);
                value = true;
            }
            b'$' | b'@' => {
                scan.perl_name(0);
                value = true;
            }
            b'%' if !value && (is_word(scan.peek(1)) || matches!(scan.peek(1), b'$' | b'{')) => {
                scan.perl_name(0);
                value = true;
            }
            b'<' if scan.starts(b"<<")
                && matches!(scan.peek(2), b'"' | b'\'' | b'~' | b'A'..=b'Z') =>
            {
                let from = scan.find(scan.at + 2, |b| b != b'~');
                let quote = scan
                    .s
                    .get(from)
                    .copied()
                    .filter(|b| matches!(b, b'"' | b'\''));
                let start = from + usize::from(quote.is_some());
                let to = scan.word_end(start);
                let word = scan.s[start..to].to_vec();
                scan.remember(&word);
                scan.to(to + usize::from(quote.is_some()), b'S');
                here = if quote == Some(b'\'') {
                    PERL_HERE_PLAIN
                } else {
                    PERL_HERE
                };
                value = true;
            }
            b'<' if !value => {
                let to = scan.find(scan.at + 1, |b| !(is_word(b) || b == b'$'));
                if scan.s.get(to) == Some(&b'>') {
                    scan.to(to + 1, b'I');
                    value = true;
                } else {
                    scan.at += 1;
                }
            }
            b'/' if !value => {
                scan.put(1, b'T');
                perl_pattern(scan, b'/');
                value = true;
            }
            b'-' if !value && scan.peek(1).is_ascii_alphabetic() && !is_word(scan.peek(2)) => {
                scan.put(2, b'T');
            }
            b'0'..=b'9' => {
                let (to, float) = scan.number();
                scan.to(to, if float { b'F' } else { b'N' });
                value = true;
            }
            _ if is_word(b) => {
                let from = scan.at;
                let to = scan.find(from, |b| !is_word(b));
                let word = &scan.s[from..to];
                let after = scan.find(to, |b| !is_blank(b));
                let sign = scan.s.get(after).copied().unwrap_or(0);
                if matches!(word, b"sort" | b"map" | b"grep") && sign == b'{' {
                    block = [after, text_end(scan, after + 1, b'{')];
                }
                let arrow = scan.s[after..].starts_with(b"=>");
                let member = scan.s[..from].ends_with(b"->") || scan.s[..from].ends_with(b"::");
                if arrow {
                    scan.to(to, b'S');
                    continue;
                }
                if !member
                    && matches!(
                        word,
                        b"q" | b"qq" | b"qw" | b"qr" | b"m" | b"s" | b"tr" | b"y"
                    )
                    && !matches!(sign, 0 | b',' | b';' | b'=' | b')')
                    && (after == to || sign.is_ascii_punctuation() && sign != b'#')
                    && !is_word(sign)
                {
                    let word = word.to_vec();
                    perl_like(scan, &word, after);
                    value = true;
                    continue;
                }
                if matches!(word, b"__END__" | b"__DATA__") {
                    scan.to(to, b'C');
                    scan.push(END);
                    return;
                }
                let kind = if member {
                    0
                } else {
                    scan.kind_of(words::PERL, word)
                };
                value = kind == 0;
                match word {
                    b"sub" => {
                        scan.to(to, b'k');
                        let name = scan.find(to, |b| !is_blank(b));
                        let end = scan.find(name, |b| !(is_word(b) || b == b':'));
                        scan.to(end, b'U');
                    }
                    b"package" => {
                        scan.to(to, b'T');
                        let end = scan.find(to + 1, |b| !(is_word(b) || b == b':'));
                        scan.to(end, b'Y');
                    }
                    b"use" | b"no" => {
                        let from = scan.find(to, |b| !is_blank(b));
                        let end = scan.find(from, |b| !(is_word(b) || b == b':'));
                        let own = matches!(
                            &scan.s[from..end],
                            b"strict"
                                | b"warnings"
                                | b"utf8"
                                | b"vars"
                                | b"lib"
                                | b"constant"
                                | b"base"
                                | b"parent"
                                | b"feature"
                                | b"integer"
                        );
                        scan.to(if own { end } else { to }, b'T');
                        scan.at = end;
                    }
                    _ => scan.to(to, kind),
                }
                continue;
            }
            b')' | b']' | b'}' => {
                scan.at += 1;
                value = true;
            }
            _ => {
                scan.at += 1 + usize::from(scan.starts(b"//"));
                value = false;
            }
        }
    }
    if here > 0 {
        scan.push(here);
    }
}
/// A text in quotation marks, from its start on, which can go on in the next line.
fn perl_quote(scan: &mut Scan, open: u8, skip: usize) {
    let end = text_end(scan, scan.at + skip, open);
    scan.put(skip, b'S');
    let plain = open == b'\'';
    scan.perl_text(end, b'S', plain);
    if scan.done() {
        scan.remember(&[open]);
        scan.push(if plain { PERL_PLAIN } else { PERL_TEXT });
    } else {
        scan.put(1, b'S');
    }
}
/// The text of a pattern, up to and with its end.
fn perl_pattern(scan: &mut Scan, open: u8) {
    let end = text_end(scan, scan.at, open);
    while scan.at < end {
        match scan.peek(0) {
            b'\\' => scan.put(2, b'X'),
            b'$' if is_word(scan.peek(1)) => scan.to(scan.word_end(scan.at + 1).min(end), b'I'),
            b'(' | b')' | b'|' | b'*' | b'+' | b'?' | b'{' | b'}' | b'.' => scan.put(1, b'X'),
            b'[' => {
                let to = scan.find_before(scan.at + 1, end, |b| b == b']');
                scan.to(to + 1, b'X');
            }
            _ => scan.put(1, b'S'),
        }
    }
    scan.put(1, b'T');
}
/// q(), qq(), qw(), m(), s()(), tr()(), and the like.
fn perl_like(scan: &mut Scan, word: &[u8], sign: usize) {
    let open = scan.s[sign];
    let from = scan.at;
    match word {
        b"q" | b"qw" | b"qq" => {
            scan.at = from;
            let end = text_end(scan, sign + 1, open);
            scan.to(sign + 1, b'S');
            let plain = word != b"qq";
            scan.perl_text(end, b'S', plain);
            if scan.done() {
                scan.remember(&[open]);
                scan.push(if plain { PERL_PLAIN } else { PERL_TEXT });
            } else {
                scan.put(1, b'S');
            }
        }
        b"m" | b"qr" => {
            scan.to(sign + 1, b'T');
            perl_pattern(scan, open);
        }
        _ => {
            scan.to(sign + 1, b'T');
            let same = close_of(open) == open;
            if matches!(word, b"tr" | b"y") {
                let end = text_end(scan, scan.at, open);
                scan.to(end, b'S');
                scan.put(1, b'T');
            } else {
                perl_pattern(scan, open);
            }
            let open = match same {
                true => open,
                false => {
                    scan.blanks();
                    let open = scan.peek(0);
                    scan.put(1, b'T');
                    open
                }
            };
            let end = text_end(scan, scan.at, open);
            scan.perl_text(end, b'S', word != b"s");
            scan.put(1, b'T');
        }
    }
    let flags = scan.find(scan.at, |b| !b.is_ascii_lowercase());
    if !matches!(word, b"q" | b"qq" | b"qw") {
        scan.to(flags, b'T');
    }
}

/// Texts of Ruby: in quotation marks, after <<, and between the signs of %w and the like. What
/// is in #{} is code again.
const RUBY_TEXT: u8 = 50;
const RUBY_PLAIN: u8 = 51;
const RUBY_HERE: u8 = 52;
const RUBY_HERE_PLAIN: u8 = 53;
const RUBY_HOLE: u8 = 54;
const RUBY_COMMENT: u8 = 55;
const RUBY_BRACE: u8 = 56;
const RUBY_DEFINE: u8 = 57;
const RUBY_IF: u8 = 58;
const RUBY_LOOP: u8 = 59;
const RUBY_DO: u8 = 60;

impl Scan<'_> {
    /// A method on one line, as def a = 1, which has no end.
    fn is_short_def(&self) -> bool {
        let rest = self.rest();
        let end = rest.iter().position(|&b| b == b')');
        self.spend(end.unwrap_or(rest.len()));
        let rest = rest[end.map_or(0, |at| at + 1)..].trim_ascii_start();
        rest.starts_with(b"= ")
    }
}

fn ruby_text(scan: &mut Scan) {
    let mode = scan.mode();
    let here = matches!(mode, RUBY_HERE | RUBY_HERE_PLAIN);
    let sign = scan.remembered();
    let open = match mode {
        RUBY_TEXT | RUBY_PLAIN => sign.first().copied().unwrap_or(b'"'),
        _ => 0,
    };
    let plain = matches!(mode, RUBY_PLAIN | RUBY_HERE_PLAIN);
    if here && scan.at == 0 && scan.s.trim_ascii_start() == &sign[..] {
        let from = scan.s.len() - sign.len();
        scan.to(from, b'S');
        scan.to(scan.s.len(), b'e');
        return scan.pop();
    }
    let close = close_of(open);
    while !scan.done() {
        let next = scan.find(scan.at, |b| b == b'\\' || b == b'#' || !here && b == close);
        scan.to(next, b'S');
        match scan.peek(0) {
            0 if scan.done() => return,
            b'\\' if plain => scan.put(2, b'S'),
            b'\\' => scan.put(scan.escape(), b'X'),
            b if !here && b == close => {
                scan.put(1, b'e');
                return scan.pop();
            }
            b'#' if !plain && scan.peek(1) == b'{' => {
                scan.put(2, b'e');
                scan.push(RUBY_HOLE);
                return;
            }
            _ => scan.put(1, b'S'),
        }
    }
}
fn ruby_pattern(scan: &mut Scan) {
    scan.put(1, b'e');
    let end = text_end(scan, scan.at, b'/');
    while scan.at < end {
        match scan.peek(0) {
            b'\\' => scan.put(2, b'X'),
            b'(' | b')' | b'|' | b'*' | b'+' | b'?' | b'^' | b'$' | b'.' => scan.put(1, b'X'),
            b'[' => {
                let to = scan.find_before(scan.at + 1, end, |b| b == b']');
                scan.to(to + 1, b'X');
            }
            _ => scan.put(1, b'S'),
        }
    }
    let flags = scan.find(end + 1, |b| !matches!(b, b'i' | b'm' | b'x' | b'o' | b'u'));
    scan.to(flags, b'e');
}

pub(super) fn ruby(scan: &mut Scan) {
    let mut here = 0;
    let mut value = false;
    while !scan.done() {
        match scan.mode() {
            RUBY_TEXT | RUBY_PLAIN | RUBY_HERE | RUBY_HERE_PLAIN => {
                ruby_text(scan);
                value = true;
                continue;
            }
            RUBY_COMMENT => {
                if scan.starts(b"=end") {
                    scan.pop();
                }
                return scan.to(scan.s.len(), b'C');
            }
            _ => {}
        }
        let b = scan.peek(0);
        match b {
            b' ' | b'\t' => {
                scan.at += 1;
                continue;
            }
            b'=' if scan.at == 0 && scan.starts(b"=begin") => {
                scan.push(RUBY_COMMENT);
                return scan.to(scan.s.len(), b'C');
            }
            b'#' => {
                if scan.at == 0 && scan.starts(b"# frozen_string_literal:") {
                    scan.put(2, b'C');
                    scan.to(scan.find(scan.at, |b| b == b':') + 1, b'm');
                    scan.blanks();
                    scan.to(scan.s.len(), b'B');
                } else {
                    scan.comment(scan.s.len(), b'C');
                }
            }
            b'"' | b'\'' | b'`' => {
                scan.put(1, b'e');
                scan.remember(&[b]);
                scan.push(if b == b'\'' { RUBY_PLAIN } else { RUBY_TEXT });
                // An empty line ends no text.
                if scan.done() {
                    return;
                }
            }
            b'%' if !value
                && (matches!(scan.peek(1), b'w' | b'i' | b'q' | b'Q' | b'W' | b'I')
                    && scan.peek(2).is_ascii_punctuation()
                    || matches!(scan.peek(1), b'(' | b'[' | b'{')) =>
            {
                let letter = usize::from(scan.peek(1).is_ascii_alphabetic());
                let open = scan.peek(1 + letter);
                let plain = matches!(scan.peek(1), b'w' | b'i' | b'q');
                scan.put(2 + letter, b'e');
                scan.remember(&[open]);
                scan.push(if plain { RUBY_PLAIN } else { RUBY_TEXT });
            }
            b'<' if scan.starts(b"<<") && matches!(scan.peek(2), b'~' | b'-')
                || scan.starts(b"<<") && scan.peek(2).is_ascii_uppercase() && !value =>
            {
                let from = scan.find(scan.at + 2, |b| !matches!(b, b'~' | b'-'));
                let quote = scan
                    .s
                    .get(from)
                    .copied()
                    .filter(|b| matches!(b, b'"' | b'\''));
                let start = from + usize::from(quote.is_some());
                let to = scan.word_end(start);
                if to == start {
                    scan.at += 2;
                    continue;
                }
                let word = scan.s[start..to].to_vec();
                scan.remember(&word);
                scan.at = from;
                scan.to(to + usize::from(quote.is_some()), b'e');
                here = if quote == Some(b'\'') {
                    RUBY_HERE_PLAIN
                } else {
                    RUBY_HERE
                };
                value = true;
            }
            b'/' if !value => {
                ruby_pattern(scan);
                value = true;
            }
            b':' if scan.peek(1) == b':' => {
                scan.at += 2;
                value = false;
            }
            b':' if is_word(scan.peek(1)) || scan.peek(1) == b'"' => {
                if scan.peek(1) == b'"' {
                    scan.put(1, b'K');
                } else {
                    let to = scan.word_end(scan.at + 1);
                    let sign = usize::from(
                        matches!(scan.s.get(to), Some(b'?' | b'!'))
                            && scan.s.get(to + 1) != Some(&b'='),
                    );
                    scan.to(to + sign, b'K');
                }
                value = true;
            }
            b'@' | b'$' => {
                let from = scan.find(scan.at, |b| !matches!(b, b'@' | b'$'));
                let to = scan.word_end(from).max(from + usize::from(b == b'$'));
                scan.to(to, b'I');
                value = true;
            }
            b'0'..=b'9' => {
                let (to, float) = scan.number();
                scan.to(to, if float { b'F' } else { b'N' });
                value = true;
            }
            b'{' if matches!(scan.mode(), RUBY_HOLE | RUBY_BRACE) => {
                scan.at += 1;
                scan.push(RUBY_BRACE);
                value = false;
            }
            b'}' if matches!(scan.mode(), RUBY_HOLE | RUBY_BRACE) => {
                scan.put(1, if scan.mode() == RUBY_HOLE { b'e' } else { 0 });
                scan.pop();
                value = true;
            }
            b'&' if scan.peek(1) == b':' => scan.at += 1,
            _ if is_word(b) => {
                let (from, end) = (scan.at, scan.word_end(scan.at));
                let sign = matches!(scan.s.get(end), Some(b'?' | b'!'))
                    && scan.s.get(end + 1) != Some(&b'=');
                let to = end + usize::from(sign);
                let word = &scan.s[from..to];
                let member = scan.s[..from].ends_with(b".") && !scan.s[..from].ends_with(b"..");
                let key = scan.s.get(to) == Some(&b':')
                    && scan.s.get(to + 1) != Some(&b':')
                    && !scan.s[..from].trim_ascii_end().ends_with(b"?");
                let mut kind = match () {
                    () if key => b'K',
                    () if member => 0,
                    () if b.is_ascii_uppercase() && scan.kind_of(words::RUBY, word) == 0 => {
                        if scan.s.get(to) == Some(&b'(') {
                            0
                        } else {
                            b'Y'
                        }
                    }
                    () => scan.kind_of(words::RUBY, word),
                };
                value = kind == 0 || matches!(kind, b'Y' | b'K' | b'B' | b'I');
                let ahead = scan.s[..from].trim_ascii_end();
                let first = ahead.is_empty();
                // An if after a value belongs to it, and closes nothing.
                let clause =
                    first || matches!(ahead.last(), Some(b'=' | b'(' | b';' | b'|' | b'{'));
                let word = word.to_vec();
                match &word[..] {
                    // They end what they start, and are of its kind.
                    b"rescue" | b"ensure" if kind > 0 => {
                        kind = if scan.mode() == RUBY_DO { b'c' } else { b'D' };
                    }
                    b"do" if kind > 0 => {
                        scan.spend(scan.indent);
                        let line = scan.s.trim_ascii_start();
                        if line.starts_with(b"while")
                            || line.starts_with(b"until")
                            || line.starts_with(b"for ")
                        {
                            kind = b'r';
                        }
                    }
                    b"private" | b"public" | b"protected" | b"module_function" if !first => {
                        kind = 0
                    }
                    b"end" if kind > 0 => {
                        kind = match scan.mode() {
                            RUBY_IF => b'c',
                            RUBY_LOOP => b'r',
                            RUBY_DO => b'T',
                            _ => b'D',
                        };
                        if matches!(scan.mode(), RUBY_DEFINE..=RUBY_DO) {
                            scan.pop();
                        }
                    }
                    _ => {}
                }
                if kind == b'M' {
                    kind = 132;
                } else if kind == b'D' {
                    kind = 133;
                }
                scan.to(to, kind);
                // What an end closes, and is of the kind of.
                let opens = match &word[..] {
                    _ if key || kind == 0 => 0,
                    b"def" if scan.is_short_def() => 0,
                    b"def" | b"class" | b"module" => RUBY_DEFINE,
                    b"if" | b"unless" | b"case" if clause => RUBY_IF,
                    b"while" | b"until" | b"for" if clause => RUBY_LOOP,
                    b"do" if kind != b'r' => RUBY_DO,
                    b"begin" => RUBY_DO,
                    _ => 0,
                };
                if opens > 0 {
                    scan.push(opens);
                }
                if key {
                    scan.at += 1;
                } else if word == b"def" {
                    scan.blanks();
                    if scan.starts(b"self.") {
                        scan.put(4, b'K');
                        scan.at += 1;
                    }
                    let end = scan.find(scan.at, |b| is_blank(b) || matches!(b, b'(' | b';'));
                    scan.to(end, b'U');
                }
                continue;
            }
            b')' | b']' | b'}' => {
                scan.at += 1;
                value = true;
            }
            _ => {
                scan.at += 1;
                value = false;
            }
        }
    }
    if here > 0 {
        scan.push(here);
    }
}
