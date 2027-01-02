//! The configuration of nginx, CMake, and Terraform. What they have is from their own published
//! manuals, and which colors it gets from the screens of texts that were written for that.
use super::{is_blank, is_word, words, Scan};

// What is open in a file of nginx: what comes after the name of a directive, for the two whose
// values have names, and a block whose lines start with values.
const VALUES: u8 = 160;
const NAMED_VALUES: u8 = 161;
const TABLE: u8 = 162;
const NGINX_TEXT_1: u8 = 163;
const NGINX_TEXT_2: u8 = 164;

pub(super) fn nginx(scan: &mut Scan) {
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            _ if scan.mode() == NGINX_TEXT_1 => nginx_text(scan, b'"'),
            _ if scan.mode() == NGINX_TEXT_2 => nginx_text(scan, b'\''),
            b' ' | b'\t' => scan.blanks(),
            b'#' => scan.comment(scan.s.len(), b'C'),
            b';' => {
                if matches!(scan.mode(), VALUES | NAMED_VALUES) {
                    scan.pop();
                }
                scan.at += 1;
            }
            b'{' => {
                if matches!(scan.mode(), VALUES | NAMED_VALUES) {
                    scan.pop();
                }
                scan.at += 1;
            }
            b'}' => {
                scan.at += 1;
                if scan.mode() == TABLE {
                    scan.pop();
                }
            }
            b'"' | b'\'' => {
                if matches!(scan.mode(), 0 | TABLE) {
                    scan.push(VALUES);
                }
                scan.put(1, b'S');
                scan.push(if b == b'"' {
                    NGINX_TEXT_1
                } else {
                    NGINX_TEXT_2
                });
            }
            _ => nginx_word(scan),
        }
    }
}

fn nginx_text(scan: &mut Scan, quote: u8) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| b == quote || matches!(b, b'\\' | b'$'));
        scan.to(next, b'S');
        match scan.peek(0) {
            b'\\' => scan.put(2, b'S'),
            b'$' => match variable_end(scan) {
                Some(end) => scan.to(end, b'P'),
                None => scan.put(1, b'S'),
            },
            b if b == quote => {
                scan.put(1, b'S');
                scan.pop();
                return;
            }
            _ => {}
        }
    }
}

/// Where a variable such as $host or ${host} ends.
fn variable_end(scan: &Scan) -> Option<usize> {
    let braces = scan.peek(1) == b'{';
    let from = scan.at + 1 + usize::from(braces);
    let end = scan.word_end(from);
    match braces {
        _ if end == from => None,
        true => (scan.s.get(end) == Some(&b'}')).then_some(end + 1),
        false => Some(end),
    }
}

fn nginx_word(scan: &mut Scan) {
    let end = scan.find(scan.at, |b| is_blank(b) || matches!(b, b';' | b'"' | b'\''));
    // A brace is the start of a block only as a word of its own, or at the end of the line.
    let end = match scan.s[scan.at..end].iter().position(|&b| b == b'{') {
        Some(0) => end,
        Some(at) if scan.s[scan.at + at - 1] != b'$' && scan.at + at + 1 == end => scan.at + at,
        _ => end,
    };
    let word = &scan.s[scan.at..end];
    if scan.mode() == 0 {
        let known = scan.kind_of(words::NGINX, word);
        let (mode, kind) = match word {
            b"if" => (VALUES, b'T'),
            b"listen" | b"server" if !opens_block(scan, end) => (NAMED_VALUES, known),
            _ if opens_block(scan, end) => (VALUES, b'T'),
            _ => (VALUES, known),
        };
        if matches!(
            word,
            b"map" | b"types" | b"geo" | b"split_clients" | b"charset_map"
        ) {
            scan.push(TABLE);
        }
        scan.push(mode);
        return scan.to(end, kind);
    }
    if scan.mode() == TABLE {
        scan.push(VALUES);
        return nginx_value(scan, end, false);
    }
    nginx_value(scan, end, scan.mode() == NAMED_VALUES);
}

/// Whether the words after a place go up to a brace.
fn opens_block(scan: &Scan, from: usize) -> bool {
    let end = scan.find(from, |b| matches!(b, b';' | b'#'));
    end == scan.s.len() && scan.s[from..].trim_ascii_end().ends_with(b"{")
        || scan.s[from..end]
            .windows(2)
            .any(|pair| is_blank(pair[0]) && pair[1] == b'{')
}

/// A word after the name of a directive.
fn nginx_value(scan: &mut Scan, end: usize, named: bool) {
    let word = &scan.s[scan.at..end];
    let digits = word.iter().take_while(|b| b.is_ascii_digit()).count();
    let unit = word[digits..].iter().all(|b| b"kKmMgGshdwyr%".contains(b));
    if digits > 0 && unit && word.len() - digits < 3 {
        return scan.to(end, b'N');
    }
    match word {
        b"on" | b"off" => return scan.to(end, b'B'),
        _ if word.starts_with(b"TLSv") || word.starts_with(b"SSLv") => return scan.to(end, b'P'),
        b"*" => return scan.to(end, b'e'),
        _ => {}
    }
    if let Some(status) = word.strip_prefix(b"=") {
        if !status.is_empty() && status.iter().all(u8::is_ascii_digit) {
            scan.at += 1;
            return scan.to(end, b'N');
        }
    }
    if let Some(at) = word.windows(3).position(|part| part == b"://") {
        let rest = &word[at + 3..];
        if rest
            .first()
            .is_some_and(|b| b.is_ascii_digit() || *b == b'[')
        {
            scan.put(at + 3, 0);
            return nginx_value(scan, end, false);
        }
    }
    // An address, and its port or how many bits of it count.
    let address = match word.strip_prefix(b"[") {
        Some(rest) => rest.iter().position(|&b| b == b']').map(|at| at + 2),
        None => {
            let part = |b: &&u8| b.is_ascii_digit() || **b == b'.';
            let length = word.iter().take_while(part).count();
            let points = word[..length].iter().filter(|b| **b == b'.').count();
            (points == 3).then_some(length)
        }
    };
    if let Some(length) = address {
        scan.put(length, b'e');
        if matches!(scan.peek(0), b':' | b'/') && scan.at + 1 < end {
            scan.at += 1;
            return scan.to(end, b'N');
        }
        return scan.to(end, 0);
    }
    let is_name = |word: &[u8]| {
        !word.is_empty()
            && word
                .iter()
                .all(|b| b.is_ascii_lowercase() || matches!(b, b'_' | b'0'..=b'9'))
    };
    if named {
        if let Some(sign) = word
            .iter()
            .position(|&b| b == b'=')
            .filter(|at| is_name(&word[..*at]))
        {
            scan.put(sign, b'P');
            scan.at += 1;
            return nginx_value(scan, end, false);
        }
        if is_name(word) && word[0].is_ascii_lowercase() {
            return scan.to(end, b'P');
        }
    }
    while scan.at < end {
        let next = scan.find_before(scan.at, end, |b| b == b'$');
        scan.to(next, 0);
        if next < end {
            match variable_end(scan) {
                Some(to) => scan.to(to, b'I'),
                None => scan.at += 1,
            }
        }
    }
}

// What is open in a file of CMake: a command's arguments, a text, and a comment or a text in
// brackets.
const ARGUMENTS: u8 = 170;
const CMAKE_TEXT: u8 = 171;
const LONG_COMMENT: u8 = 172;
const LONG_TEXT: u8 = 173;

/// What ends the bracket that starts here.
fn long_end(rest: &[u8]) -> Option<Vec<u8>> {
    let after = rest.strip_prefix(b"[")?;
    let level = after.iter().take_while(|b| **b == b'=').count();
    (after.get(level) == Some(&b'[')).then(|| [b"]", &after[..level], b"]"].concat())
}

/// Whether a word is a variable that CMake itself has.
fn is_cmake_variable(scan: &Scan, word: &[u8]) -> bool {
    let of_part = |part: &[u8]| word.len() > part.len() && word.starts_with(part);
    of_part(b"CMAKE_")
        || of_part(b"CPACK_")
        || of_part(b"CTEST_")
        || scan.kind_of(words::CMAKE_NAMES, word) == b'I'
}

/// The value of a variable, as in ${NAME}, and others in its name.
fn cmake_value(scan: &mut Scan) {
    scan.put(2, b'Y');
    while !scan.done() {
        match scan.peek(0) {
            b'}' => return scan.put(1, b'Y'),
            b'$' if scan.peek(1) == b'{' => scan.deeper(cmake_value),
            b'"' | b' ' | b'\t' | b'(' | b')' => return,
            b if is_word(b) => {
                let end = scan.word_end(scan.at);
                let known = is_cmake_variable(scan, &scan.s[scan.at..end]);
                scan.to(end, if known { b'I' } else { b'Y' });
            }
            _ => scan.put(1, b'Y'),
        }
    }
}

pub(super) fn cmake(scan: &mut Scan) {
    while !scan.done() {
        let b = scan.peek(0);
        match scan.mode() {
            LONG_COMMENT => {
                let end = scan.remembered();
                scan.block(&end, b'C');
                continue;
            }
            LONG_TEXT => {
                let end = scan.remembered();
                match scan.find_text(scan.at, &end) {
                    Some(at) => {
                        scan.to(at + end.len(), b'_');
                        scan.pop();
                    }
                    None => scan.to(scan.s.len(), b'_'),
                }
                continue;
            }
            CMAKE_TEXT => {
                let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\' | b'$'));
                scan.to(next, b'S');
                match scan.peek(0) {
                    b'"' => {
                        scan.put(1, b'S');
                        scan.pop();
                    }
                    b'\\' => scan.put(2, b'X'),
                    b'$' if scan.peek(1) == b'{' => cmake_value(scan),
                    b'$' => scan.put(1, b'S'),
                    _ => {}
                }
                continue;
            }
            _ => {}
        }
        match b {
            b'#' => match long_end(&scan.rest()[1..]) {
                Some(end) if scan.remember(&end) => scan.push(LONG_COMMENT),
                _ => scan.comment(scan.s.len(), b'C'),
            },
            b'[' => match long_end(scan.rest()) {
                Some(end) if scan.mode() == ARGUMENTS && scan.remember(&end) => {
                    scan.push(LONG_TEXT);
                    scan.put(end.len(), b'_');
                }
                _ => scan.at += 1,
            },
            b'"' if scan.mode() == ARGUMENTS => {
                scan.put(1, b'S');
                scan.push(CMAKE_TEXT);
            }
            b'(' => {
                scan.push(ARGUMENTS);
                scan.at += 1;
            }
            b')' => {
                if scan.mode() == ARGUMENTS {
                    scan.pop();
                }
                scan.at += 1;
            }
            b'$' if scan.peek(1) == b'{' => cmake_value(scan),
            b'$' if scan.peek(1) == b'<' => {
                scan.at += 2;
                let end = scan.word_end(scan.at);
                let kind = scan.kind_of(words::CMAKE_NAMES, &scan.s[scan.at..end]);
                scan.to(end, if kind == b'K' { b'K' } else { 0 });
            }
            b'\\' => scan.at += 2.min(scan.s.len() - scan.at),
            _ if is_word(b) => {
                // A name of a file can have points and signs in it.
                let end = scan.word_end(scan.at);
                let word = &scan.s[scan.at..end];
                let kind = match scan.mode() {
                    ARGUMENTS if is_cmake_variable(scan, word) => b'I',
                    ARGUMENTS => 0,
                    _ if scan.next_after(end) == b'(' => scan.kind_of(words::CMAKE, word),
                    _ => 0,
                };
                scan.to(end, kind);
            }
            _ => scan.at += 1,
        }
    }
}

// What is open in a file of Terraform: a comment, a text up to a word, a text, and in it a
// value, whose braces count.
const COMMENT: u8 = 180;
const HERE: u8 = 181;
const HERE_BLANKS: u8 = 182;
const TEXT: u8 = 183;
const HOLE: u8 = 184;
const BRACE: u8 = 185;

pub(super) fn terraform(scan: &mut Scan) {
    // Whether a name or a block can start here.
    let mut starts = scan.mode() == 0;
    // Whether a comma is before it, after which only a name can.
    let mut more = false;
    while !scan.done() {
        let b = scan.peek(0);
        match scan.mode() {
            COMMENT => {
                scan.block(b"*/", b'C');
                continue;
            }
            HERE | HERE_BLANKS => {
                here(scan);
                starts = false;
                continue;
            }
            TEXT => {
                terraform_text(scan);
                starts = false;
                continue;
            }
            _ => {}
        }
        let first = std::mem::replace(&mut starts, false);
        let named = std::mem::replace(&mut more, false);
        match b {
            b' ' | b'\t' => {
                scan.blanks();
                (starts, more) = (first, named);
            }
            b'#' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'"' => {
                scan.put(1, b'S');
                scan.push(TEXT);
            }
            b'<' if scan.peek(1) == b'<' => {
                let blanks = scan.peek(2) == b'-';
                let from = scan.at + 2 + usize::from(blanks);
                let end = scan.word_end(from);
                let word = scan.s[from..end].to_vec();
                if word.is_empty() || !scan.remember(&word) {
                    scan.at += 2;
                    continue;
                }
                scan.to(scan.s.len(), b'S');
                scan.push(if blanks { HERE_BLANKS } else { HERE });
            }
            b'{' => {
                if matches!(scan.mode(), HOLE | BRACE) {
                    scan.push(BRACE);
                }
                scan.put(1, b'e');
                starts = true;
            }
            b'}' => {
                let holds = matches!(scan.mode(), HOLE | BRACE);
                scan.put(1, b'e');
                if holds {
                    scan.pop();
                }
            }
            b'[' | b']' => scan.put(1, b'e'),
            b',' => {
                scan.at += 1;
                more = true;
            }
            _ if b.is_ascii_digit() => {
                let end = scan.find(scan.at, |b| !is_word(b));
                scan.to(end, b'N');
            }
            _ if is_word(b) => {
                let end = scan.find(scan.at, |b| !(is_word(b) || b == b'-'));
                let after = scan.find(end, |b| !is_blank(b));
                let sign = scan.s.get(after) == Some(&b'=')
                    && !matches!(scan.s.get(after + 1), Some(b'=' | b'>'));
                let block = matches!(scan.s.get(after), Some(b'{' | b'"'))
                    || after > end && scan.s.get(after).is_some_and(|b| is_word(*b));
                let member = scan.before() == b'.';
                let word = &scan.s[scan.at..end];
                let kind = match scan.kind_of(words::TERRAFORM, word) {
                    _ if (first || named) && sign => b'I',
                    _ if first && block && !matches!(word, b"for" | b"if") => b'Y',
                    _ if member => 0,
                    0 if scan.s.get(end) == Some(&b'(') => b'U',
                    kind => kind,
                };
                scan.to(end, kind);
            }
            _ => scan.at += 1,
        }
    }
}

/// A line of a text that ends with a word alone in its line.
fn here(scan: &mut Scan) {
    let word = scan.remembered();
    let blanks = scan.mode() == HERE_BLANKS;
    let line = if blanks {
        scan.s.trim_ascii_start()
    } else {
        scan.s
    };
    if scan.at == 0 && line.trim_ascii_end() == word {
        scan.pop();
        return scan.to(scan.s.len(), b'S');
    }
    holes(scan, None);
}
fn terraform_text(scan: &mut Scan) {
    holes(scan, Some(b'"'));
    // It can have no end in another line.
    if scan.mode() == TEXT && scan.at >= scan.s.len() {
        scan.pop();
    }
}
/// A text with values in it, up to the next one of these, its mark, or the end of the line.
fn holes(scan: &mut Scan, quote: Option<u8>) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| Some(b) == quote || matches!(b, b'\\' | b'$'));
        scan.to(next, b'S');
        match scan.peek(0) {
            b'\\' => scan.put(2, b'S'),
            b'$' if scan.starts(b"$${") => scan.put(3, b'S'),
            b'$' if scan.peek(1) == b'{' => {
                scan.put(1, b'S');
                scan.put(1, b'e');
                scan.push(HOLE);
                return;
            }
            b'$' => scan.put(1, b'S'),
            b if Some(b) == quote => {
                scan.put(1, b'S');
                scan.pop();
                return;
            }
            _ => {}
        }
    }
}
