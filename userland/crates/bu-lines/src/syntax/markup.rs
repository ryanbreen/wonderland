//! Pages, style sheets, and texts whose lines each say what they are.
use super::{code, is_blank, is_word, words, Scan};

const COMMENT: u8 = 1;
/// A tag of a page, what its value is in, and what its name was.
const TAG: u8 = 60;
const VALUE_1: u8 = 61;
const VALUE_2: u8 = 62;
const HANDLER_1: u8 = 63;
const HANDLER_2: u8 = 64;
const SCRIPT: u8 = 65;
const STYLE: u8 = 66;
const TAG_SCRIPT: u8 = 67;
const TAG_STYLE: u8 = 68;
/// What stands between two tags: a title, a link, and letters that are bold, italic, both of
/// them, or underlined.
const TITLE: u8 = 70;
const LINK: u8 = 71;
const BOLD: u8 = 72;
const ITALIC: u8 = 73;
const UNDERLINE: u8 = 74;
const STRIKE: u8 = 75;

/// What the text in a page has around it.
fn text_kind(state: u128) -> u8 {
    let mut kind = 0;
    for mode in state.to_le_bytes().into_iter().take(6) {
        kind = match (mode, kind) {
            (TITLE, _) => return b'W',
            (LINK, _) => return b'_',
            (BOLD, 141) | (ITALIC, 140) => 142,
            (BOLD, 143) | (UNDERLINE, 140) => 144,
            (ITALIC, 143) | (UNDERLINE, 141) => 145,
            (BOLD, 0) => 140,
            (ITALIC, 0) => 141,
            (UNDERLINE, 0) => 143,
            (STRIKE, 0) => 146,
            _ => kind,
        };
    }
    kind
}

pub(super) fn html(scan: &mut Scan) {
    page(scan, false);
}
/// The text of a page. With `php` it stops where the code of PHP starts.
pub(super) fn page(scan: &mut Scan, php: bool) {
    while !scan.done() {
        match scan.mode() {
            code::PHP.. if scan.mode() < TAG => return,
            COMMENT if matches!(scan.outer(), SCRIPT | STYLE) => scan.block(b"*/", b'C'),
            COMMENT => match scan.find_text(scan.at, b"-->") {
                // Measured: TODO does not stand out in it.
                Some(end) => {
                    scan.to(end + 3, b'C');
                    scan.pop();
                }
                None => scan.to(scan.s.len(), b'C'),
            },
            SCRIPT | STYLE => {
                let script = scan.mode() == SCRIPT;
                match script {
                    true => code::javascript_code(scan, b'X'),
                    false => css_code(scan, true),
                }
                let end: &[u8] = if script { b"</script" } else { b"</style" };
                if scan.rest().len() >= end.len()
                    && scan.rest()[..end.len()].eq_ignore_ascii_case(end)
                {
                    scan.pop();
                    scan.put(2, b'I');
                    scan.put(end.len() - 2, b'x');
                    scan.to(scan.find(scan.at, |b| b == b'>') + 1, b'I');
                }
            }
            CSS_BLOCK | CSS_MEDIA => css_code(scan, true),
            VALUE_1 | VALUE_2 | HANDLER_1 | HANDLER_2 => {
                let mode = scan.mode();
                let quote = if mode % 2 == 1 { b'"' } else { b'\'' };
                let kind = if mode < HANDLER_1 { b'S' } else { b'X' };
                let end = scan.find(scan.at, |b| b == quote);
                if mode >= HANDLER_1 {
                    // A script that ends at the quotation mark, whatever it leaves open.
                    let (whole, state) = (scan.s, scan.state);
                    scan.s = &whole[..end];
                    code::javascript_code(scan, kind);
                    (scan.s, scan.state) = (whole, state);
                }
                while scan.at < end {
                    scan.to(scan.find_before(scan.at, end, |b| b == b'&'), kind);
                    if scan.at < end {
                        entity(scan, kind);
                    }
                }
                if !scan.done() {
                    scan.put(1, kind);
                    scan.pop();
                }
            }
            TAG | TAG_SCRIPT | TAG_STYLE => tag(scan),
            // What a scanner of code left open, as a text between backquotes.
            2..=39 => {
                if !code::javascript_text(scan) {
                    scan.pop();
                }
            }
            _ => {
                let kind = text_kind(scan.state);
                let next = scan.find(scan.at, |b| matches!(b, b'<' | b'&'));
                scan.to(next, kind);
                if scan.done() {
                    return;
                }
                if scan.peek(0) == b'&' {
                    entity(scan, kind);
                } else if php && (scan.starts(b"<?php") || scan.starts(b"<?=")) {
                    let count = if scan.starts(b"<?=") { 2 } else { 5 };
                    scan.put(count, b'e');
                    scan.push(code::PHP);
                } else if scan.starts(b"<!--") {
                    scan.put(4, b'C');
                    scan.push(COMMENT);
                } else if scan.starts(b"<!") || scan.starts(b"<?") {
                    let end = scan.find(scan.at, |b| b == b'>');
                    scan.to(end + 1, b'C');
                } else if scan.peek(1) == b'/' {
                    closing(scan);
                } else if scan.peek(1).is_ascii_alphabetic() {
                    opening(scan);
                } else {
                    scan.put(1, kind);
                }
            }
        }
    }
}
/// An & and what it names, or only itself.
fn entity(scan: &mut Scan, kind: u8) {
    let end = scan.find(scan.at + 1, |b| !(b.is_ascii_alphanumeric() || b == b'#'));
    match scan.s.get(end) {
        Some(b';') if end > scan.at + 1 => scan.to(end + 1, b'X'),
        _ => scan.put(1, kind),
    }
}
fn name_end(scan: &Scan, from: usize) -> usize {
    scan.find(from, |b| {
        !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_'))
    })
}
/// The mode for the text after a tag, by the tag's name.
fn mode_after(name: &[u8]) -> u8 {
    match name {
        b"h1" | b"h2" | b"h3" | b"h4" | b"h5" | b"h6" | b"title" => TITLE,
        b"a" => LINK,
        b"b" | b"strong" => BOLD,
        b"i" | b"em" => ITALIC,
        b"u" => UNDERLINE,
        b"s" | b"del" | b"strike" => STRIKE,
        _ => 0,
    }
}
fn closing(scan: &mut Scan) {
    let to = name_end(scan, scan.at + 2);
    let name = scan.s[scan.at + 2..to].to_ascii_lowercase();
    scan.put(2, b'I');
    let known = match &name[..] {
        b"script" | b"style" => b'x',
        name => scan.kind_of(words::HTML, name),
    };
    scan.to(to, known);
    if scan.peek(0) == b'>' {
        scan.put(1, b'I');
    }
    let mode = mode_after(&name);
    if mode > 0 && scan.mode() == mode {
        scan.pop();
    }
}
fn opening(scan: &mut Scan) {
    let to = name_end(scan, scan.at + 1);
    let name = scan.s[scan.at + 1..to].to_ascii_lowercase();
    scan.put(1, b'U');
    let known = match &name[..] {
        b"script" | b"style" => b'x',
        name => scan.kind_of(words::HTML, name),
    };
    scan.to(to, known);
    let mode = mode_after(&name);
    if mode > 0 {
        // A link without an address is only text.
        let end = scan.find(scan.at, |b| b == b'>');
        let href = scan.s[scan.at..end]
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"href"));
        if mode != LINK || href {
            scan.push(mode);
        }
    }
    scan.push(match &name[..] {
        b"script" => TAG_SCRIPT,
        b"style" => TAG_STYLE,
        _ => TAG,
    });
}
fn tag(scan: &mut Scan) {
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'>' => {
                scan.put(1, b'U');
                let mode = scan.mode();
                scan.pop();
                match mode {
                    TAG_SCRIPT => scan.push(SCRIPT),
                    TAG_STYLE => scan.push(STYLE),
                    _ => {}
                }
                return;
            }
            b'"' | b'\'' => {
                scan.put(1, b'S');
                scan.push(if b == b'"' { VALUE_1 } else { VALUE_2 });
                return;
            }
            b'=' => {
                scan.put(1, b'U');
                let start = scan.s[..scan.at - 1]
                    .iter()
                    .rposition(|&b| is_blank(b))
                    .map_or(0, |at| at + 1);
                let name = start..scan.at - 1;
                let handler =
                    name.len() > 3 && scan.s[start..start + 2].eq_ignore_ascii_case(b"on");
                let b = scan.peek(0);
                if matches!(b, b'"' | b'\'') && handler {
                    scan.at += 1;
                    scan.again(start, b'X');
                    scan.push(if b == b'"' { HANDLER_1 } else { HANDLER_2 });
                    return;
                }
                if !matches!(b, b'"' | b'\'' | b' ' | b'>' | 0) {
                    let end = scan.find(scan.at, |b| is_blank(b) || b == b'>');
                    scan.to(end, b'S');
                }
            }
            _ if is_word(b) => {
                let to = name_end(scan, scan.at).max(scan.at + 1);
                let word = &scan.s[scan.at..to];
                let data = word.len() > 5 && word[..5].eq_ignore_ascii_case(b"data-");
                let kind = match scan.kind_of(words::HTML_ATTRIBUTES, word) {
                    0 if data => b'Y',
                    0 => b'U',
                    kind => kind,
                };
                scan.to(to, kind);
            }
            _ => scan.put(1, b'U'),
        }
    }
}

/// The declarations of a style sheet between braces, and the rules of an @media.
const CSS_BLOCK: u8 = 80;
const CSS_MEDIA: u8 = 81;
/// How many modes of a page can be below those of its style sheet.
const NAMES: [&[u8]; 3] = [b"@font-face", b"@page", b"@counter-style"];

pub(super) fn css(scan: &mut Scan) {
    css_code(scan, false);
}
fn css_name(scan: &Scan, from: usize) -> usize {
    scan.find(from, |b| !(is_word(b) || b == b'-'))
}
fn css_code(scan: &mut Scan, page: bool) {
    // The start of what is selected, or of the value of a property.
    let mut value = false;
    if scan.mode() == CSS_BLOCK && scan.at == 0 {
        // A value goes on from the line before if this line has no name with a colon.
        let end = scan.find(0, |b| matches!(b, b':' | b';' | b'}'));
        value = scan.s.get(end) == Some(&b';');
    }
    while !scan.done() {
        let b = scan.peek(0);
        let block = scan.mode() == CSS_BLOCK;
        match b {
            _ if scan.mode() == COMMENT => {
                scan.block(b"*/", b'C');
                continue;
            }
            b'<' if page && scan.peek(1) == b'/' => return,
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'/' if scan.peek(1) == b'/' && !scan.s[..scan.at].ends_with(b":") => {
                scan.comment(scan.s.len(), b'C');
            }
            b'{' => {
                let line = scan.s[..scan.at]
                    .rsplit(|&b| matches!(b, b'{' | b'}'))
                    .next();
                let line = line.unwrap_or_default().trim_ascii_start();
                let list =
                    line.starts_with(b"@") && !NAMES.iter().any(|name| line.starts_with(name));
                scan.put(1, b'U');
                scan.push(if list { CSS_MEDIA } else { CSS_BLOCK });
                value = false;
            }
            b'}' => {
                scan.put(1, b'U');
                if matches!(scan.mode(), CSS_BLOCK | CSS_MEDIA) {
                    scan.pop();
                }
                value = false;
            }
            b'"' | b'\'' => {
                scan.put(1, b'S');
                scan.quoted(b, b'S', b'X');
            }
            b'@' => {
                let to = css_name(scan, scan.at + 1);
                let word = scan.s[scan.at + 1..to].to_ascii_lowercase();
                let known = matches!(
                    &word[..],
                    b"import" | b"charset" | b"font-face" | b"page" | b"supports" | b"namespace"
                );
                scan.to(to, if known { b'P' } else { b'i' });
                at_rule(scan, &word);
            }
            b'!' if block => {
                let to = css_name(scan, scan.find(scan.at + 1, |b| !is_blank(b)));
                scan.to(to, b'X');
            }
            _ if block => declaration(scan, &mut value),
            _ => selector(scan),
        }
    }
}
fn at_rule(scan: &mut Scan, word: &[u8]) {
    if word == b"media" {
        while !scan.done() && scan.peek(0) != b'{' {
            let b = scan.peek(0);
            let to = css_name(scan, scan.at);
            if b.is_ascii_digit() {
                scan.to(
                    scan.find(scan.at, |b| !(b.is_ascii_alphanumeric() || b == b'.')),
                    b'N',
                );
            } else if to > scan.at {
                let kind = match &scan.s[scan.at..to] {
                    b"and" | b"not" | b"only" | b"or" => b'T',
                    b"screen" | b"print" | b"all" | b"speech" => b'X',
                    word if word.contains(&b'-')
                        || matches!(word, b"orientation" | b"width" | b"height") =>
                    {
                        b's'
                    }
                    _ => b'K',
                };
                scan.to(to, kind);
            } else {
                scan.put(1, b'i');
            }
        }
    } else if word == b"keyframes" || word.ends_with(b"-keyframes") {
        scan.to(scan.find(scan.at, |b| b == b'{'), b'i');
    } else if word == b"import" {
        scan.blanks();
        if scan.starts(b"url(") {
            scan.put(4, b'U');
            let end = scan.find(scan.at, |b| b == b')');
            scan.to(end, b'S');
            scan.put(1, b'U');
        }
    }
}
fn selector(scan: &mut Scan) {
    let b = scan.peek(0);
    match b {
        b'.' | b'#' if is_word(scan.peek(1)) || scan.peek(1) == b'-' => {
            scan.to(css_name(scan, scan.at + 1), b'U');
        }
        b':' => {
            let colons = 1 + usize::from(scan.peek(1) == b':');
            let to = css_name(scan, scan.at + colons);
            if scan.s.get(to) == Some(&b'(') {
                scan.at += colons;
                let not = &scan.s[scan.at..to] == b"not";
                scan.to(to + 1, b'U');
                let end = scan.find(scan.at, |b| b == b')');
                let plain = not || scan.s[scan.at..end].iter().all(|b| b.is_ascii_digit());
                if !plain {
                    scan.at = scan.at.max(end);
                    scan.put(1, b'U');
                } else {
                    scan.to(end + 1, b'U');
                }
                return;
            }
            let word = &scan.s[scan.at + colons..to];
            let known = scan.kind_of(words::CSS_STATES, word) > 0;
            scan.at += colons;
            scan.to(to, if known { b'P' } else { 0 });
        }
        // Measured: in @media these and the digits of a heading are something else.
        b'>' | b'+' | b'~' | b',' if scan.mode() == CSS_MEDIA => scan.at += 1,
        b'h' if scan.mode() == CSS_MEDIA && scan.peek(1).is_ascii_digit() => scan.put(1, b'T'),
        b'>' | b'+' | b'~' | b',' => scan.put(1, b'X'),
        b'*' => scan.put(1, b'T'),
        b'[' => {
            scan.put(1, b'X');
            while !scan.done() && scan.peek(0) != b']' {
                match scan.peek(0) {
                    b @ (b'"' | b'\'') => {
                        scan.put(1, b'S');
                        scan.quoted(b, b'S', b'X');
                    }
                    b if is_word(b) => scan.to(css_name(scan, scan.at), b'S'),
                    _ => scan.put(1, b'X'),
                }
            }
            scan.put(1, b'X');
        }
        b'0'..=b'9' => {
            let end = scan.find(scan.at, |b| {
                !(b.is_ascii_digit() || matches!(b, b'.' | b'%'))
            });
            scan.to(end, b'N');
        }
        _ if is_word(b) => {
            let to = css_name(scan, scan.at);
            let word = &scan.s[scan.at..to];
            let kind = match word {
                b"from" | b"to" if scan.mode() == CSS_MEDIA => b'K',
                _ => scan.kind_of(words::CSS_TAGS, word),
            };
            scan.to(to, kind);
        }
        _ => scan.at += 1,
    }
}
fn declaration(scan: &mut Scan, value: &mut bool) {
    let b = scan.peek(0);
    if b == b':' {
        *value = true;
        return scan.at += 1;
    }
    if b == b';' {
        *value = false;
        return scan.at += 1;
    }
    if !*value {
        let to = css_name(scan, scan.at);
        if to == scan.at {
            return match b {
                b'&' | b'>' | b'.' | b'#' => scan.put(1, 0),
                _ => scan.at += 1,
            };
        }
        let word = &scan.s[scan.at..to];
        let prefix = match word {
            [b'-', b'-', ..] => return scan.to(to, b'X'),
            [b'-', rest @ ..] => rest.iter().position(|&b| b == b'-').map_or(0, |at| at + 2),
            _ => 0,
        };
        if prefix > 0 {
            scan.put(prefix, b'C');
        }
        let kind = scan.kind_of(words::CSS, &scan.s[scan.at..to]);
        return scan.to(to, if prefix > 0 { 0 } else { kind });
    }
    let number = b.is_ascii_digit()
        || matches!(b, b'-' | b'+') && scan.peek(1).is_ascii_digit()
        || matches!(b, b'.' | b'-') && (scan.peek(1).is_ascii_digit() || scan.peek(1) == b'.');
    match b {
        b'#' => {
            let to = scan.find(scan.at + 1, |b| !b.is_ascii_hexdigit());
            let long = matches!(to - scan.at, 4 | 5 | 7 | 9);
            scan.put(1, b'N');
            scan.to(to, if long { b'K' } else { 0 });
        }
        b',' => {
            // Between what a color gets, or in a list of values.
            let open = scan.s[..scan.at]
                .iter()
                .rposition(|b| matches!(b, b'(' | b':' | b';'));
            let open = open.filter(|&at| scan.s[at] == b'(');
            let name = open.map(|at| {
                let from = scan.s[..at]
                    .iter()
                    .rposition(|b| !is_word(*b) && *b != b'-');
                &scan.s[from.map_or(0, |at| at + 1)..at]
            });
            let kind = match name {
                Some(name) if scan.kind_of(words::CSS_FUNCTIONS, name) > 0 => b'U',
                Some(_) => 0,
                None => b'X',
            };
            scan.put(1, kind);
        }
        b'(' => scan.put(1, b'U'),
        b')' => scan.put(1, b'U'),
        b'*' | b'/' | b'+' | b'-' if !number && scan.peek(1) == b' ' => scan.put(1, b'K'),
        _ if number => {
            let digits = scan.find(scan.at + 1, |b| !(b.is_ascii_digit() || b == b'.'));
            let to = scan.find(digits, |b| !(b.is_ascii_alphabetic() || b == b'%'));
            scan.to(to, b'N');
        }
        _ if is_word(b) || b == b'-' => {
            let to = css_name(scan, scan.at).max(scan.at + 1);
            let word = &scan.s[scan.at..to];
            if scan.s.get(to) == Some(&b'(') && scan.kind_of(words::CSS_FUNCTIONS, word) > 0 {
                let url = word.eq_ignore_ascii_case(b"url");
                scan.to(to + 1, b'U');
                if url {
                    let end = scan.find(scan.at, |b| b == b')');
                    scan.to(end, b'S');
                }
                return;
            }
            if word.starts_with(b"--") {
                return scan.to(to, b'X');
            }
            let kind = match scan.kind_of(words::CSS_VALUES, word) {
                0 if matches!(word, b"absolute" | b"fixed" | b"relative" | b"sticky") => b'K',
                0 if scan.s.trim_ascii_start().starts_with(b"transition") => {
                    scan.kind_of(words::CSS, word)
                }
                kind => kind,
            };
            scan.to(to, kind);
        }
        _ => scan.at += 1,
    }
}

pub(super) fn json(scan: &mut Scan) {
    if scan.mode() == COMMENT {
        scan.block(b"*/", b'C');
    }
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'{' | b'}' | b'[' | b']' => scan.put(1, b'e'),
            b'"' => {
                let from = scan.at;
                let mut end = from + 1;
                while let Some(&b) = scan.s.get(end) {
                    match b {
                        b'"' => break,
                        b'\\' => end += 2,
                        _ => end += 1,
                    }
                }
                let after = scan.find(end + 1, |b| !is_blank(b));
                let key = scan.s.get(after) == Some(&b':');
                scan.at += 1;
                scan.quoted(b'"', if key { b'l' } else { b'S' }, b'X');
                // The marks around it have no color.
                if let Some(out) = scan.out.as_mut() {
                    if let Some(last) = out.last_mut().filter(|last| last.to as usize == end + 1) {
                        last.to -= 1;
                        if last.from == last.to {
                            out.pop();
                        }
                    }
                }
            }
            b'/' if scan.peek(1) == b'/' => scan.comment(scan.s.len(), b'C'),
            b'/' if scan.peek(1) == b'*' => scan.open_block(2, COMMENT, b"*/", b'C'),
            b'-' | b'0'..=b'9' if b != b'-' || scan.peek(1).is_ascii_digit() => {
                let from = scan.at;
                scan.at += usize::from(b == b'-');
                let (to, _) = scan.number();
                scan.at = from;
                scan.to(to, b'N');
            }
            _ if is_word(b) => {
                let to = scan.word_end(scan.at);
                let kind = scan.kind_of(words::JSON, &scan.s[scan.at..to]);
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}

/// A text of YAML after | or >, whose lines start further to the right than its key: the mode
/// has the column of that on top.
const BLOCK: u8 = 128;
const FLOW: u8 = 90;
const YAML_1: u8 = 91;
const YAML_2: u8 = 92;

pub(super) fn yaml(scan: &mut Scan) {
    let indent = scan.find(0, |b| b != b' ');
    if scan.mode() >= BLOCK {
        if scan.s.trim_ascii().is_empty() || indent > usize::from(scan.mode() - BLOCK) {
            scan.at = scan.s.len();
            return;
        }
        scan.pop();
    }
    match scan.mode() {
        YAML_1 | YAML_2 => {
            let quote = if scan.mode() == YAML_1 { b'"' } else { b'\'' };
            if scan.quoted(quote, b'S', if quote == b'"' { b'h' } else { 0 }) {
                scan.pop();
            }
        }
        0 => {
            if scan.starts(b"---") || scan.starts(b"...") && scan.s.len() < 5 {
                scan.put(3, b'P');
            } else if scan.starts(b"%") {
                scan.to(scan.s.len(), b'P');
            }
        }
        _ => {}
    }
    let mut column = indent;
    // Whether a key or a value can start here.
    let mut starts = true;
    while !scan.done() {
        let b = scan.peek(0);
        let flow = scan.mode() == FLOW;
        let ends = |b: u8| b == 0 || is_blank(b);
        match b {
            b' ' | b'\t' => {
                scan.at += 1;
                continue;
            }
            b'#' if scan.at == 0 || is_blank(scan.before()) => scan.comment(scan.s.len(), b'C'),
            b'-' if starts && !flow && ends(scan.peek(1)) => {
                scan.put(1, b'l');
                column = scan.find(scan.at, |b| b != b' ');
                continue;
            }
            b'?' if starts && ends(scan.peek(1)) => scan.put(1, b'X'),
            b'{' | b'[' if starts => {
                scan.put(1, b'X');
                scan.push(FLOW);
                continue;
            }
            b'}' | b']' if flow => {
                scan.put(1, b'X');
                scan.pop();
            }
            b',' if flow => {
                scan.at += 1;
                starts = true;
                continue;
            }
            b':' if ends(scan.peek(1)) || flow => {
                scan.put(1, b'X');
                starts = true;
                continue;
            }
            b'&' | b'*' if starts => {
                let to = scan.find(scan.at, |b| is_blank(b) || matches!(b, b',' | b']' | b'}'));
                scan.to(to, b'Y');
                continue;
            }
            b'!' if starts => {
                let to = scan.find(scan.at, is_blank);
                scan.to(to, b'Y');
                continue;
            }
            b'|' | b'>' if starts && !flow => {
                let to = scan.find(scan.at + 1, |b| !matches!(b, b'+' | b'-' | b'0'..=b'9'));
                scan.to(to, b'X');
                scan.push(BLOCK + column.min(100) as u8);
                scan.blanks();
                if scan.peek(0) == b'#' {
                    scan.comment(scan.s.len(), b'C');
                }
                return;
            }
            b'"' | b'\'' if starts => {
                scan.put(1, b'S');
                scan.push(if b == b'"' { YAML_1 } else { YAML_2 });
                if scan.quoted(b, b'S', if b == b'"' { b'h' } else { 0 }) {
                    scan.pop();
                }
            }
            _ => {
                let from = scan.at;
                let mut to = from;
                let mut key = false;
                while let Some(&b) = scan.s.get(to) {
                    let next = scan.s.get(to + 1).copied().unwrap_or(0);
                    if b == b':' && (ends(next) || flow && matches!(next, b',' | b']' | b'}')) {
                        key = true;
                        break;
                    }
                    if b == b'#' && is_blank(scan.s[to - 1])
                        || flow && matches!(b, b',' | b']' | b'}')
                    {
                        break;
                    }
                    to += 1;
                }
                let text = scan.s[from..to].trim_ascii_end();
                let end = from + text.len();
                if key && starts {
                    let kind = if text == b"<<" { b'X' } else { 131 };
                    scan.to(end, kind);
                    if column == indent || !flow {
                        column = column.min(from);
                    }
                } else {
                    let kind = match starts {
                        true => plain_value(scan, text),
                        false => 0,
                    };
                    scan.to(end, kind);
                }
                scan.at = scan.at.max(end);
                if end == from {
                    scan.at += 1;
                }
            }
        }
        starts = false;
    }
}
fn plain_value(scan: &Scan, text: &[u8]) -> u8 {
    let known = scan.kind_of(words::YAML, text);
    if known > 0 {
        return known;
    }
    let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+"));
    let digits = digits.unwrap_or(text);
    if !matches!(digits, [b'.', b'0'..=b'9', ..] | [b'0'..=b'9', ..]) {
        return if text == b"~" { b'K' } else { 0 };
    }
    if digits.iter().all(u8::is_ascii_digit)
        || digits.starts_with(b"0x") && digits[2..].iter().all(u8::is_ascii_hexdigit)
    {
        return b'N';
    }
    let float = std::str::from_utf8(digits).is_ok_and(|text| text.parse::<f64>().is_ok());
    if float && digits.contains(&b'.') {
        b'F'
    } else {
        0
    }
}

pub(super) fn ini(scan: &mut Scan) {
    let start = scan.find(0, |b| !is_blank(b));
    match scan.s.get(start) {
        Some(b'#' | b';') => scan.to(scan.s.len(), b'C'),
        Some(b'[') => {
            let end = scan
                .s
                .iter()
                .rposition(|&b| b == b']')
                .map_or(scan.s.len(), |at| at + 1);
            scan.to(end, b'X');
        }
        _ => {
            let Some(sign) = scan.find_text(0, b"=") else {
                return;
            };
            let end = scan.s[..sign].trim_ascii_end().len();
            scan.to(end, b'Y');
            let value = scan.find(sign + 1, |b| !is_blank(b));
            scan.at = value;
            let text = scan.s[value..].trim_ascii_end();
            let digits = text.strip_prefix(b"-").unwrap_or(text);
            let mut points = 0;
            let number = !digits.is_empty()
                && digits.iter().all(|&b| {
                    points += usize::from(b == b'.');
                    b.is_ascii_digit() || b == b'.' && points < 2
                });
            scan.to(value + text.len(), if number { b'N' } else { b'S' });
        }
    }
}

pub(super) fn conf(scan: &mut Scan) {
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'#' if scan.at == 0 || is_blank(scan.before()) => scan.comment(scan.s.len(), b'C'),
            b'"' | b'\'' => {
                let end = scan.find(scan.at + 1, |own| own == b);
                match scan.s.get(end) {
                    Some(_) => scan.to(end + 1, b'S'),
                    None => scan.at += 1,
                }
            }
            _ => scan.at += 1,
        }
    }
}

/// Texts of TOML of more than one line, and lists that go on.
const TOML_1: u8 = 95;
const TOML_2: u8 = 96;
const LIST: u8 = 97;

fn toml_long(scan: &mut Scan) {
    let quote = if scan.mode() == TOML_1 {
        b"\"\"\""
    } else {
        b"'''"
    };
    match scan.find_text(scan.at, quote) {
        Some(at) => {
            scan.to(at + 3, b'S');
            scan.pop();
        }
        None => scan.to(scan.s.len(), b'S'),
    }
}
pub(super) fn toml(scan: &mut Scan) {
    let mut key = scan.mode() == 0;
    if matches!(scan.mode(), TOML_1 | TOML_2) {
        toml_long(scan);
    }
    let first = scan.find(0, |b| !is_blank(b));
    if key && scan.s.get(first) == Some(&b'[') {
        while !scan.done() && scan.peek(0) != b'#' {
            let to = scan.find(scan.at, |b| matches!(b, b'.' | b'#'));
            scan.to(to, b'W');
            if scan.peek(0) == b'.' {
                scan.at += 1;
            }
        }
    }
    while !scan.done() {
        let b = scan.peek(0);
        match b {
            b'#' => scan.comment(scan.s.len(), b'C'),
            b'=' => {
                key = false;
                scan.at += 1;
            }
            b'{' => {
                key = true;
                scan.at += 1;
            }
            b',' => {
                key = scan.mode() != LIST;
                scan.at += 1;
            }
            b'[' => {
                scan.push(LIST);
                key = false;
                scan.at += 1;
            }
            b']' => {
                if scan.mode() == LIST {
                    scan.pop();
                }
                scan.at += 1;
            }
            b'"' | b'\'' if scan.starts(&[b; 3]) => {
                scan.put(3, b'S');
                scan.push(if b == b'"' { TOML_1 } else { TOML_2 });
                toml_long(scan);
            }
            b'"' | b'\'' => {
                let kind = if key { b'I' } else { b'S' };
                scan.put(1, kind);
                scan.quoted(b, kind, if b == b'"' { b'h' } else { 0 });
            }
            _ if key && (is_word(b) || b == b'-') => {
                let to = scan.find(scan.at, |b| !(is_word(b) || b == b'-'));
                scan.to(to, b'I');
            }
            b'0'..=b'9' => {
                let to = scan.find(scan.at, |b| !(is_word(b) || b"+-:.".contains(&b)));
                let text = &scan.s[scan.at..to];
                let date = text.len() > 4 && matches!(text[4], b'-') || text.get(2) == Some(&b':');
                let (_, float) = scan.number();
                scan.to(
                    to,
                    if date {
                        b'K'
                    } else if float {
                        b'F'
                    } else {
                        b'N'
                    },
                );
            }
            _ if is_word(b) => {
                let to = scan.word_end(scan.at);
                let kind = scan.kind_of(words::TOML, &scan.s[scan.at..to]);
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}

/// The window of the quickfix list: a file, a place in it, and a message, with a | after each of
/// the first two.
pub(super) fn places(scan: &mut Scan) {
    for kind in *b"/#" {
        let Some(end) = scan.find_text(scan.at, b"|") else {
            return;
        };
        scan.to(end, kind);
        scan.put(1, b'e');
    }
}

pub(super) fn diff(scan: &mut Scan) {
    let s = scan.s;
    let numbers = s.first().is_some_and(u8::is_ascii_digit)
        && s.iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b',' | b'a' | b'c' | b'd'));
    let whole = scan.s.len();
    let kind = match () {
        () if s.starts_with(b"diff ") || s.starts_with(b"Index: ") => b'Y',
        () if s.starts_with(b"+++ ") || s.starts_with(b"--- ") || s.starts_with(b"==== ") => b'Y',
        () if s.starts_with(b"index ") => b'P',
        () if s.starts_with(b"@@") => {
            let end = scan.find_text(2, b"@@").map_or(whole, |at| at + 2);
            scan.to(end, b'T');
            b'P'
        }
        () if s.starts_with(b"Only in ")
            || s.starts_with(b"Binary files ")
            || s.starts_with(b"No differences") =>
        {
            b'K'
        }
        () if s == b"---" || s.starts_with(b"***************") || numbers => b'T',
        () if s.starts_with(b"+") || s.starts_with(b">") => b'+',
        () if s.starts_with(b"-") || s.starts_with(b"<") => b'-',
        () if s.starts_with(b"!") => b'~',
        () if s.starts_with(b"*** ") => b'Y',
        () => 0,
    };
    scan.to(whole, kind);
}

/// The first line of a message, the text after it, and a patch below them.
const BODY: u8 = 1;
const PATCH: u8 = 2;
const TRAILERS: u8 = 3;

pub(super) fn commit(scan: &mut Scan) {
    let whole = scan.s.len();
    if scan.mode() == PATCH || scan.starts(b"diff --") {
        scan.change(PATCH);
        return diff(scan);
    }
    if scan.starts(b"#") {
        return git_status(scan);
    }
    if scan.mode() == 0 {
        if whole > 0 {
            scan.push(BODY);
            // A longer one does not fit where git shows it.
            let mut end = 0;
            for _ in 0..50 {
                end += 1;
                end = scan.find(end, |b| b & 0xc0 != 0x80);
            }
            scan.to(end.min(whole), b'k');
        }
        return scan.at = whole;
    }
    if scan.mode() == BODY {
        // The line after the first one is empty.
        scan.change(TRAILERS);
        return scan.to(whole, b'E');
    }
    let end = scan.find(0, |b| !(is_word(b) || b == b'-'));
    if scan.s.get(end) == Some(&b':')
        && end > 0
        && scan.s.get(end + 1).is_some_and(|b| is_blank(*b))
        && scan.s[0].is_ascii_alphabetic()
    {
        scan.to(end + 1, b'l');
    }
    scan.at = whole;
}
fn git_status(scan: &mut Scan) {
    let whole = scan.s.len();
    let text = scan.find(1, |b| !is_blank(b));
    let tabbed = scan.s.get(1) == Some(&b'\t');
    let line = &scan.s[text..];
    if tabbed {
        let end = scan.find_text(text, b":");
        let kinds: [&[u8]; 7] = [
            b"modified",
            b"new file",
            b"deleted",
            b"renamed",
            b"copied",
            b"typechange",
            b"both modified",
        ];
        scan.to(text, b'C');
        if let Some(end) = end.filter(|end| kinds.contains(&&scan.s[text..*end])) {
            scan.to(end, b'Y');
            scan.to(scan.find(end + 1, |b| !is_blank(b)), b'C');
        }
        return scan.to(whole, b'K');
    }
    let headers: [&[u8]; 6] = [
        b"Changes to be committed:",
        b"Changes not staged for commit:",
        b"Untracked files:",
        b"Changed but not updated:",
        b"Unmerged paths:",
        b"Changes not staged",
    ];
    if headers.iter().any(|header| line.starts_with(header)) {
        scan.to(text, b'C');
        return scan.to(whole, b'P');
    }
    for start in [
        &b"On branch "[..],
        b"Your branch is up to date with '",
        b"Your branch is ahead of '",
        b"Your branch is behind '",
    ] {
        if line.starts_with(start) {
            scan.to(text + start.len(), b'C');
            let end = match start.ends_with(b"'") {
                true => scan.find(scan.at, |b| b == b'\''),
                false => whole,
            };
            scan.to(end, b'X');
        }
    }
    scan.to(whole, b'C');
}

/// A block of code in a text of Markdown, by the sign around it, and after an empty line, where
/// one of code can start, or in a list.
const FENCE_1: u8 = 1;
const FENCE_2: u8 = 2;
const EMPTY: u8 = 3;
const TEXT: u8 = 4;
const INDENTED: u8 = 5;

pub(super) fn markdown(scan: &mut Scan) {
    let line = scan.s;
    let text = line.trim_ascii();
    let fence = |sign: &[u8; 3]| text.starts_with(sign);
    match scan.mode() {
        mode @ (FENCE_1 | FENCE_2) => {
            if fence(if mode == FENCE_1 { b"```" } else { b"~~~" }) {
                scan.to(line.len(), b'e');
                scan.change(TEXT);
            }
            return scan.at = line.len();
        }
        _ if fence(b"```") || fence(b"~~~") => {
            let from = scan.find(0, |b| !is_blank(b));
            scan.at = from;
            scan.to(line.len(), b'e');
            return scan.change(if fence(b"```") { FENCE_1 } else { FENCE_2 });
        }
        _ => {}
    }
    let before = scan.mode();
    if text.is_empty() {
        scan.at = line.len();
        return scan.change(if before == INDENTED { INDENTED } else { EMPTY });
    }
    let indent = scan.find(0, |b| !is_blank(b));
    let deep = indent >= 4 || line.starts_with(b"\t");
    if deep && matches!(before, 0 | EMPTY | INDENTED) {
        scan.change(INDENTED);
        return scan.at = line.len();
    }
    scan.change(TEXT);
    scan.at = indent;
    // A title, with a line below it or with signs in front of it.
    if text.iter().all(|&b| b == b'=') || before == TEXT && text.iter().all(|&b| b == b'-') {
        return scan.to(line.len(), b'P');
    }
    let signs = text.iter().take_while(|&&b| b == b'#').count();
    if (1..=6).contains(&signs) && text.get(signs).is_none_or(|&b| is_blank(b)) {
        scan.put(signs + 1, b'e');
        let end = line.trim_ascii_end();
        let hashes = end.iter().rev().take_while(|&&b| b == b'#').count();
        let end = end.len() - hashes;
        inline(scan, end.max(scan.at), b'W');
        return scan.to(line.len(), b'e');
    }
    let mut rule = text.iter().filter(|&&b| !is_blank(b));
    let first = rule.next().copied().unwrap_or(0);
    if matches!(first, b'*' | b'-' | b'_') && rule.clone().count() >= 2 && rule.all(|&b| b == first)
    {
        return scan.to(line.len(), if first == b'*' { 0 } else { b'P' });
    }
    let below = scan.next.trim_ascii();
    let underlined = |sign: u8| !below.is_empty() && below.iter().all(|&b| b == sign);
    if underlined(b'=') || underlined(b'-') {
        return inline(scan, line.len(), b'W');
    }
    while scan.peek(0) == b'>' {
        scan.put(1 + usize::from(is_blank(scan.peek(1))), b'C');
        scan.blanks();
    }
    if matches!(scan.peek(0), b'*' | b'-' | b'+') && matches!(scan.peek(1), b' ' | b'\t') {
        scan.put(1, b'T');
    } else if scan.peek(0).is_ascii_digit() {
        let end = scan.find(scan.at, |b| !b.is_ascii_digit());
        if matches!(scan.s.get(end), Some(b'.' | b')'))
            && scan.s.get(end + 1).is_some_and(|b| is_blank(*b))
        {
            scan.to(end + 1, b'T');
        }
    } else if scan.peek(0) == b'[' {
        // Where a link of the text goes.
        if let Some(end) = scan.find_text(scan.at, b"]:") {
            let name = scan.at + 1;
            scan.at = name;
            scan.to(end, b'd');
            scan.at = scan.find(end + 2, |b| !is_blank(b));
            let to = scan.find(scan.at, is_blank);
            scan.to(to, 139);
            scan.blanks();
            if !scan.done() {
                scan.put(1, b'e');
                let end = line.trim_ascii_end().len();
                scan.to(end.saturating_sub(1).max(scan.at), b'S');
                scan.to(end, b'e');
            }
            return;
        }
    }
    inline(scan, line.len(), 0);
}

/// Text of Markdown with letters that stand out, code, and links, up to a place.
fn inline(scan: &mut Scan, end: usize, kind: u8) {
    while scan.at < end {
        let next = scan.find_before(scan.at, end, |b| {
            matches!(
                b,
                b'\\' | b'*' | b'_' | b'`' | b'[' | b'<' | b'&' | b'~' | b'!'
            )
        });
        scan.to(next, kind);
        if scan.at >= end {
            return;
        }
        let b = scan.peek(0);
        let within = |found: Option<usize>| found.filter(|at| *at < end);
        match b {
            b'\\' if scan.peek(1).is_ascii_punctuation() => scan.put(2, b'X'),
            b'`' => {
                let ticks = scan.rest().iter().take_while(|&&b| b == b'`').count();
                match within(scan.find_text(scan.at + ticks, &vec![b'`'; ticks])) {
                    Some(at) => {
                        scan.put(ticks, b'e');
                        scan.to(at, 0);
                        scan.put(ticks, b'e');
                    }
                    None => scan.put(ticks, kind),
                }
            }
            b'*' | b'_' | b'~' => {
                let count = scan
                    .rest()
                    .iter()
                    .take_while(|&&own| own == b)
                    .count()
                    .min(3);
                let sign = vec![b; count];
                let opens = !matches!(scan.s.get(scan.at + count), None | Some(b' ' | b'\t'))
                    && !(b == b'_' && is_word(scan.before()))
                    && (b != b'~' || count == 2);
                let mut from = scan.at + count;
                let mut found = None;
                while let Some(at) = within(scan.find_text(from, &sign)).filter(|_| opens) {
                    let inside = b == b'_' && scan.s.get(at + count).is_some_and(|b| is_word(*b));
                    if !is_blank(scan.s[at - 1]) && !inside && at > scan.at + count {
                        found = Some(at);
                        break;
                    }
                    from = at + 1;
                }
                match found {
                    Some(at) => {
                        let look = match (b, count) {
                            (b'~', _) => 146,
                            (_, 1) => 141,
                            (_, 2) => 140,
                            _ => 142,
                        };
                        scan.to(at + count, look);
                    }
                    None => scan.put(count, kind),
                }
            }
            b'[' | b'!' => {
                let open = scan.at + usize::from(b == b'!');
                let close = within(scan.find_text(open, b"]"));
                let sign = close
                    .and_then(|at| scan.s.get(at + 1).copied())
                    .unwrap_or(0);
                let (Some(close), true, true) = (
                    close,
                    matches!(sign, b'(' | b'['),
                    scan.s.get(open) == Some(&b'['),
                ) else {
                    scan.put(1, kind);
                    continue;
                };
                scan.to(open + 1, kind);
                scan.to(close, b'_');
                scan.to(close + 2, kind);
                let last = scan.find(scan.at, |b| b == if sign == b'(' { b')' } else { b']' });
                if sign == b'[' {
                    scan.to(last, b'd');
                } else {
                    let url = scan.find_before(scan.at, last, |b| is_blank(b) || b == b')');
                    scan.to(url, 139);
                    scan.blanks();
                    if scan.at < last {
                        scan.put(1, b'e');
                        scan.to(last - 1, b'S');
                        scan.to(last, b'e');
                    }
                }
                scan.put(1, kind);
            }
            b'<' => {
                let close = within(scan.find_text(scan.at, b">"));
                let link = scan.starts(b"<http") || scan.starts(b"<mailto:");
                match close {
                    Some(at) if link => {
                        scan.put(1, b'U');
                        scan.to(at, 139);
                        scan.put(1, b'U');
                    }
                    Some(at) if matches!(scan.peek(1), b'/' | b'a'..=b'z' | b'A'..=b'Z') => {
                        element(scan, at, end);
                    }
                    _ => scan.put(1, kind),
                }
            }
            b'&' => {
                let to = scan.find(scan.at + 1, |b| !(b.is_ascii_alphanumeric() || b == b'#'));
                match scan.s.get(to) {
                    Some(b';') if to > scan.at + 1 => scan.to(to + 1, b'X'),
                    _ => scan.put(1, kind),
                }
            }
            _ => scan.put(1, kind),
        }
    }
}
/// An element of HTML in a line of Markdown, up to its end if that is in the line.
fn element(scan: &mut Scan, close: usize, end: usize) {
    let depth = scan.state;
    if scan.peek(1) == b'/' {
        return closing(scan);
    }
    opening(scan);
    let look = text_kind(scan.state >> 8);
    tag_in(scan, close + 1);
    let name = (look > 0).then(|| scan.find_text(scan.at, b"</")).flatten();
    if let Some(at) = name.filter(|at| *at < end) {
        scan.to(at, look);
        closing(scan);
    }
    scan.state = depth;
}
fn tag_in(scan: &mut Scan, end: usize) {
    while scan.at < end && !scan.done() {
        match scan.mode() {
            TAG | TAG_SCRIPT | TAG_STYLE => tag(scan),
            VALUE_1 | VALUE_2 | HANDLER_1 | HANDLER_2 => {
                let quote = if scan.mode() % 2 == 1 { b'"' } else { b'\'' };
                scan.to(scan.find(scan.at, |b| b == quote) + 1, b'S');
                scan.pop();
            }
            _ => return,
        }
    }
}
