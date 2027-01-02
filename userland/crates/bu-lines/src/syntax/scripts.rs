//! Lua and awk. What they have is from the reference manual of Lua 5.4 and POSIX.1-2024 awk, and
//! which colors it gets from the screens of texts that were written for that.
use super::{is_blank, is_word, words, Scan};

// What is open in Lua: what an end belongs to, a comment or a text in long brackets, and a text
// in quotation marks that goes on.
const FUNCTION: u8 = 150;
const IF: u8 = 151;
const BLOCK: u8 = 152;
const LONG_COMMENT: u8 = 153;
const LONG_TEXT: u8 = 154;
const TEXT_1: u8 = 155;
const TEXT_2: u8 = 156;

/// What ends the long bracket that starts here.
fn long_end(rest: &[u8]) -> Option<Vec<u8>> {
    let after = rest.strip_prefix(b"[")?;
    let level = after.iter().take_while(|b| **b == b'=').count();
    (after.get(level) == Some(&b'[')).then(|| [b"]", &after[..level], b"]"].concat())
}

pub(super) fn lua(scan: &mut Scan) {
    while !scan.done() {
        match scan.mode() {
            LONG_COMMENT => {
                let end = scan.remembered();
                scan.block(&end, b'C');
            }
            LONG_TEXT => {
                let end = scan.remembered();
                match scan.find_text(scan.at, &end) {
                    Some(at) => {
                        scan.to(at + end.len(), b'S');
                        scan.pop();
                    }
                    None => scan.to(scan.s.len(), b'S'),
                }
            }
            TEXT_1 => lua_text(scan, b'"'),
            TEXT_2 => lua_text(scan, b'\''),
            _ => lua_code(scan),
        }
    }
}

/// A text up to its mark. One that does not end in its line goes on after a \ at the end of it.
fn lua_text(scan: &mut Scan, quote: u8) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| b == quote || b == b'\\');
        scan.to(next, b'S');
        match scan.peek(0) {
            b'\\' => {
                let digits = |from: usize, most: usize| {
                    let rest = scan.rest().get(from..).unwrap_or_default();
                    from + rest
                        .iter()
                        .take(most)
                        .take_while(|b| b.is_ascii_digit())
                        .count()
                };
                let long = match scan.peek(1) {
                    b'0'..=b'9' => digits(1, 3),
                    b'x' | b'u' => scan.escape(),
                    _ => 2,
                };
                if scan.at + 1 == scan.s.len() {
                    return scan.put(1, b'h');
                }
                scan.put(long, b'h');
            }
            _ if scan.at == scan.s.len() => break,
            _ => {
                scan.put(1, b'S');
                break;
            }
        }
    }
    scan.pop();
}

fn lua_code(scan: &mut Scan) {
    let b = scan.peek(0);
    match b {
        b'-' if scan.peek(1) == b'-' => match long_end(&scan.rest()[2..]) {
            Some(end) if scan.remember(&end) => scan.push(LONG_COMMENT),
            _ => scan.comment(scan.s.len(), b'C'),
        },
        b'#' if scan.at == 0 && scan.peek(1) == b'!' => scan.comment(scan.s.len(), b'C'),
        b'[' => match long_end(scan.rest()) {
            Some(end) if scan.remember(&end) => {
                scan.push(LONG_TEXT);
                scan.put(end.len(), b'S');
            }
            _ => scan.at += 1,
        },
        b'"' | b'\'' => {
            scan.put(1, b'S');
            scan.push(if b == b'"' { TEXT_1 } else { TEXT_2 });
        }
        b'{' | b'}' => scan.put(1, b't'),
        b':' if scan.peek(1) == b':' => {
            let end = scan.word_end(scan.find(scan.at + 2, |b| !is_blank(b)));
            let close = scan.find(end, |b| !is_blank(b));
            match scan.s[close..].starts_with(b"::") {
                true => scan.to(close + 2, b'l'),
                false => scan.at += 2,
            }
        }
        b'.' if !scan.peek(1).is_ascii_digit() => {
            let dots = scan.find(scan.at, |b| b != b'.') - scan.at;
            match dots {
                1 => scan.at += 1,
                _ => scan.put(dots, b'o'),
            }
        }
        b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'#' | b'&' | b'|' | b'~' | b'<' | b'>'
        | b'=' => scan.put(1, b'o'),
        b'.' | b'0'..=b'9' => {
            let end = lua_number(scan);
            scan.to(end, b'N');
        }
        _ if is_word(b) => lua_word(scan),
        _ => scan.at += 1,
    }
}

/// Where a number ends. It can end with a point, and one in base 16 can have parts and a power
/// of two.
fn lua_number(scan: &Scan) -> usize {
    let hex = scan.peek(0) == b'0' && scan.peek(1) | 0x20 == b'x';
    let digit = |b: u8| b.is_ascii_digit() || hex && b.is_ascii_hexdigit();
    let mut end = scan.find(scan.at + if hex { 2 } else { 0 }, |b| !digit(b));
    if scan.s.get(end) == Some(&b'.') && scan.s.get(end + 1) != Some(&b'.') {
        end = scan.find(end + 1, |b| !digit(b));
    }
    let power = if hex { b'p' } else { b'e' };
    if scan.s.get(end).is_some_and(|b| b | 0x20 == power) {
        let sign = usize::from(matches!(scan.s.get(end + 1), Some(b'+' | b'-')));
        if scan.s.get(end + 1 + sign).is_some_and(u8::is_ascii_digit) {
            end = scan.find(end + 1 + sign, |b| !b.is_ascii_digit());
        }
    }
    end.max(scan.at + 1)
}

/// The libraries whose members have names of their own.
const LIBRARIES: [&[u8]; 9] = [
    b"coroutine",
    b"debug",
    b"io",
    b"math",
    b"os",
    b"package",
    b"string",
    b"table",
    b"utf8",
];

fn lua_word(scan: &mut Scan) {
    let end = scan.word_end(scan.at);
    let word = &scan.s[scan.at..end];
    if LIBRARIES.contains(&word) && scan.s.get(end) == Some(&b'.') {
        let to = scan.word_end(end + 1);
        let whole = scan.kind_of(words::LUA, &scan.s[scan.at..to]);
        if whole > 0 {
            return scan.to(to, whole);
        }
    }
    let called = scan.s[..scan.at].ends_with(b":");
    let kind = match scan.kind_of(words::LUA, word) {
        0 if word.starts_with(b"__") && word.len() > 2 => b'U',
        0 if called && matches!(scan.next_after(end), b'(' | b'"' | b'\'' | b'{') => b'I',
        kind => kind,
    };
    match word {
        b"function" => scan.push(FUNCTION),
        b"if" => scan.push(IF),
        b"do" => scan.push(BLOCK),
        b"end" => {
            let kind = match scan.mode() {
                IF => b'c',
                BLOCK => b'T',
                _ => b'U',
            };
            if matches!(scan.mode(), FUNCTION | IF | BLOCK) {
                scan.pop();
            }
            return scan.to(end, kind);
        }
        _ => {}
    }
    scan.to(end, kind);
}

/// What is open in awk: a text that goes on in the next line.
const AWK_TEXT: u8 = 157;

pub(super) fn awk(scan: &mut Scan) {
    // Whether a value is in front, so that a / divides it.
    let mut value = false;
    while !scan.done() {
        let (b, from) = (scan.peek(0), scan.at);
        let next = scan.peek(1);
        let after = std::mem::take(&mut value);
        match b {
            _ if scan.mode() == AWK_TEXT => {
                awk_text(scan);
                value = true;
            }
            b' ' | b'\t' => {
                scan.blanks();
                value = after;
            }
            b'#' => scan.comment(scan.s.len(), b'C'),
            b'"' => {
                scan.put(1, b'S');
                scan.push(AWK_TEXT);
            }
            b'/' if !after => match awk_pattern_end(scan) {
                Some(end) => {
                    awk_pattern(scan, end);
                    value = true;
                }
                None => scan.put(1, b'X'),
            },
            b'$' => {
                let to = scan.word_end(scan.at + 1);
                let field = &scan.s[scan.at + 1..to];
                match field.first().is_some_and(u8::is_ascii_digit) {
                    true => scan.to(to, b'X'),
                    false => scan.at += 1,
                }
                value = scan.at == to;
            }
            // Measured: the sign in front of a digit is a part of the number.
            _ if b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-') && next.is_ascii_digit() => {
                scan.at += usize::from(!b.is_ascii_digit() && b != b'.');
                awk_number(scan, from);
                value = true;
            }
            b'+' | b'-' | b'&' | b'|' if next == b => {
                scan.put(2, b'X');
                value = after && matches!(b, b'+' | b'-');
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'=' | b'!' | b'<' | b'>' if next == b'=' => {
                scan.put(2, b'X');
            }
            b'!' if next == b'~' => scan.put(2, b'X'),
            b'*' if next == b'*' => scan.put(2, b'X'),
            b'+' | b'-' | b'^' | b'=' | b'!' | b',' | b';' | b'?' | b':' | b'/' | b'%' | b'~' => {
                scan.put(1, b'X');
            }
            b'[' => {
                // What picks an element stands out as a whole.
                let end = scan.find(from, |b| b == b']');
                scan.at += 1;
                while end < scan.s.len() && scan.at < end {
                    let comma = scan.find_before(scan.at, end, |b| b == b',');
                    scan.to(comma, b'X');
                    scan.at += usize::from(comma < end);
                }
            }
            b'@' => {
                let to = scan.word_end(scan.at + 1);
                let word = &scan.s[scan.at + 1..to];
                let known = matches!(word, b"include" | b"load" | b"namespace");
                scan.to(to, if known { b'T' } else { 0 });
            }
            _ if is_word(b) => {
                let to = scan.word_end(scan.at);
                let word = &scan.s[scan.at..to];
                let kind = scan.kind_of(words::AWK, word);
                value = !matches!(kind, b'T' | b'c' | b'r') && word != b"in";
                scan.to(to, kind);
            }
            _ => {
                scan.at += 1;
                value = matches!(b, b')' | b']');
            }
        }
    }
}

fn awk_number(scan: &mut Scan, from: usize) {
    let (end, mut float) = scan.number();
    let hex = scan.peek(0) == b'0' && scan.peek(1) | 0x20 == b'x';
    float |= scan.peek(0) == b'.';
    scan.at = from;
    scan.to(
        end,
        if hex {
            0
        } else if float {
            b'F'
        } else {
            b'N'
        },
    );
}

/// The rest of a text, in which a format such as %-5s stands out.
fn awk_text(scan: &mut Scan) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\' | b'%'));
        scan.to(next, b'S');
        match scan.peek(0) {
            b'"' => {
                scan.put(1, b'S');
                scan.pop();
                return;
            }
            b'\\' if scan.at + 1 == scan.s.len() => return scan.put(1, b'S'),
            b'\\' => scan.put(2, b'X'),
            b'%' => {
                let flags = scan.find(scan.at + 1, |b| !b"-+ #0123456789.*".contains(&b));
                match scan.s.get(flags) {
                    Some(b) if b"%acdeEfFgGiosuxX".contains(b) => scan.to(flags + 1, b'X'),
                    _ => scan.put(1, b'S'),
                }
            }
            _ => {}
        }
    }
    // Only a \ at the end has it go on.
    scan.pop();
}

/// Where a pattern between slashes ends, if that is in this line.
fn awk_pattern_end(scan: &Scan) -> Option<usize> {
    let (mut at, mut list) = (scan.at + 1, false);
    while let Some(b) = scan.s.get(at) {
        match b {
            b'\\' => at += 1,
            b'[' if !list => {
                list = true;
                // A ] that is the first in a list is one of its characters.
                at += usize::from(scan.s.get(at + 1) == Some(&b'^'));
                at += usize::from(scan.s.get(at + 1) == Some(&b']'));
            }
            b']' => list = false,
            b'/' if !list => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

fn awk_pattern(scan: &mut Scan, end: usize) {
    scan.put(1, b'S');
    while scan.at + 1 < end {
        match scan.peek(0) {
            b'\\' => scan.put(2, b'X'),
            b'^' | b'$' | b'.' | b'+' | b'*' | b'?' | b'|' | b'{' | b'}' => scan.put(1, b'X'),
            b'[' => {
                let not = usize::from(scan.peek(1) == b'^');
                let first = scan.at + 1 + not;
                let skip = first + usize::from(scan.s.get(first) == Some(&b']'));
                scan.put(1 + not, b'S');
                while scan.at < end && (scan.at < skip || scan.peek(0) != b']') {
                    // A class such as [:alpha:] and a range such as a-z.
                    let class = scan
                        .starts(b"[:")
                        .then(|| scan.find_text(scan.at + 2, b":]"));
                    let (long, kind) = match class.flatten() {
                        Some(to) => (to + 2 - scan.at, b'k'),
                        None if scan.peek(0) == b'\\' => (2, b'X'),
                        None if scan.peek(1) == b'-' && !matches!(scan.peek(2), 0 | b']') => {
                            (3, b'k')
                        }
                        None => (1, b'X'),
                    };
                    scan.put(long, kind);
                }
                if scan.at < end {
                    scan.put(1, b'S');
                }
            }
            _ => scan.put(1, b'S'),
        }
    }
    scan.to(end, b'S');
}
