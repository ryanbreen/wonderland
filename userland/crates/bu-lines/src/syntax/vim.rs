//! The commands of startup files and of Vim's scripts.
use super::{is_blank, is_word, words, Scan};
use std::sync::LazyLock;

/// The names of commands, each as what it needs at least, and the rest of it.
static NAMES: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    let names = include_str!("commands.txt").split_ascii_whitespace();
    names
        .map(|name| name.split_once(':').unwrap_or((name, "")))
        .collect()
});

pub(super) fn vim(scan: &mut Scan) {
    let start = scan.find(0, |b| !(is_blank(b) || b == b':'));
    scan.at = start;
    match scan.peek(0) {
        b'"' => return vim_comment(scan),
        b'\\' => {
            scan.put(1, b'X');
            return vim_rest(scan, true);
        }
        _ => {}
    }
    while !scan.done() {
        vim_command(scan);
        if scan.peek(0) == b'|' {
            scan.at += 1;
        }
    }
}
fn vim_comment(scan: &mut Scan) {
    let whole = scan.s.len();
    scan.put(1, b'C');
    // A word with a colon at the start is a title.
    let from = scan.find(scan.at, |b| !is_blank(b));
    let to = scan.word_end(from);
    if to > from && scan.s[from].is_ascii_uppercase() && scan.s.get(to) == Some(&b':') {
        scan.at = from;
        scan.comment(to, b'P');
        scan.put(1, b'P');
    }
    while let Some(start) = scan.find_text(scan.at, b"\"") {
        let Some(end) = scan.find_text(start + 1, b"\"") else {
            break;
        };
        scan.comment(start, b'C');
        scan.to(end + 1, b'S');
    }
    scan.comment(whole, b'C');
}
/// The whole name of a command of Vim, from any of its short forms.
fn vim_name(scan: &Scan, word: &[u8]) -> Option<String> {
    let word = std::str::from_utf8(word).ok()?;
    scan.spend(NAMES.len());
    NAMES.iter().find_map(|(short, rest)| {
        let more = word.strip_prefix(short)?;
        rest.starts_with(more).then(|| [*short, rest].concat())
    })
}

fn vim_command(scan: &mut Scan) {
    let start = scan.find(scan.at, |b| !(is_blank(b) || b == b':'));
    scan.at = start;
    // A range in front of the command.
    while !scan.done() && !matches!(scan.rest(), [b'2' | b'3', b'm', b'a', ..]) {
        match scan.peek(0) {
            b'0'..=b'9' | b'$' | b'%' => scan.put(1, b'N'),
            b'\'' => scan.put(2, b'N'),
            b'.' | b'+' | b'-' => scan.put(1, 135),
            b',' | b';' => scan.at += 1,
            _ => break,
        }
    }
    let from = scan.at;
    let to = scan.find(from, |b| !(b.is_ascii_alphanumeric()));
    if to == from {
        if scan.peek(0) == b'"' {
            return vim_comment(scan);
        }
        return vim_rest(scan, false);
    }
    if scan.before().is_ascii_digit() {
        scan.at = to;
        return vim_rest(scan, false);
    }
    let word = scan.s[from..to].to_vec();
    if matches!(&word[..], b"s" | b"g" | b"v" | b"substitute" | b"global")
        && scan.s.get(to).is_some_and(u8::is_ascii_punctuation)
    {
        scan.put(1, b'T');
        let sign = scan.s[to];
        scan.at = to;
        for turn in 0..3 {
            scan.put(1, b'e');
            if turn == 2 || scan.done() {
                break;
            }
            while !scan.done() && scan.peek(0) != sign {
                match scan.peek(0) {
                    b'\\' => scan.put(2, 0),
                    _ => scan.at += 1,
                }
            }
        }
        let end = scan.find(scan.at, |b| !b.is_ascii_alphabetic());
        return scan.to(end, b'X');
    }
    let name = vim_name(scan, &word);
    let kind = if name.is_some() { b'T' } else { 0 };
    let name = name.unwrap_or_default();
    let mut end = to;
    if kind > 0 && scan.s.get(to) == Some(&b'!') {
        end += 1;
        scan.to(to, kind);
        scan.to(end, b'o');
    }
    scan.to(end, kind);
    if name.ends_with("map") || name.ends_with("abbrev") || name.ends_with("abbreviate") {
        return vim_keys(scan);
    }
    match &name[..] {
        "set" | "setlocal" | "setglobal" => vim_options(scan),
        "highlight" => vim_highlight(scan),
        "syntax" => {
            scan.blanks();
            let to = scan.word_end(scan.at);
            scan.to(to, b'Y');
            scan.at = scan.s.len();
        }
        "catch" | "match" | "2match" | "3match" => {
            scan.blanks();
            if name != "catch" {
                scan.to(scan.word_end(scan.at), b'Y');
                scan.blanks();
            }
            let sign = scan.peek(0);
            scan.put(1, b'e');
            scan.at = scan.find(scan.at, |b| b == sign);
            scan.put(1, b'e');
        }
        "filetype" => {
            while !scan.done() && !matches!(scan.peek(0), b'"' | b'|') {
                scan.blanks();
                let to = scan.word_end(scan.at).max(scan.at + 1);
                scan.to(to, b'Y');
            }
        }
        "augroup" => scan.at = scan.s.len(),
        "autocmd" => {
            scan.blanks();
            let to = scan.find(scan.at, is_blank);
            let mut parts = 0;
            // A group can come before the events.
            while scan.at < to {
                let end = scan.find_before(scan.at, to, |b| b == b',');
                let event = scan.s[scan.at..end].iter().any(u8::is_ascii_uppercase);
                scan.to(end, if event { b'Y' } else { 0 });
                scan.at = (end + 1).min(scan.s.len());
                parts += 1;
            }
            if parts > 0 {
                scan.blanks();
                scan.at = scan.find(scan.at, is_blank);
                scan.deeper(vim_command);
            }
        }
        "command" => {
            scan.blanks();
            while scan.peek(0) == b'-' {
                let to = scan.find(scan.at, is_blank);
                let sign = scan.find(scan.at, |b| b == b'=') + 1;
                scan.to(sign.min(to), b'X');
                scan.to(to, b'Y');
                scan.blanks();
            }
            scan.at = scan.word_end(scan.at);
            scan.blanks();
            scan.deeper(vim_command);
        }
        "function" => {
            scan.blanks();
            vim_scope(scan);
            scan.at = scan.find(scan.at, |b| b == b'(');
            scan.put(1, b'e');
            while !scan.done() && scan.peek(0) != b')' {
                scan.at += 1;
            }
            scan.put(1, b'e');
            while !scan.done() {
                scan.blanks();
                let to = scan.word_end(scan.at).max(scan.at + 1);
                scan.to(to, b'X');
            }
        }
        "let" | "const" | "unlet" | "if" | "elseif" | "while" | "for" | "return" | "echo"
        | "echomsg" | "echoerr" | "echon" | "execute" | "call" | "throw" | "eval" | "normal"
        | "lockvar" | "unlockvar" => vim_rest(scan, true),
        "silent" | "verbose" | "vertical" | "keepjumps" | "noautocmd" | "bufdo" | "windo"
        | "tabdo" | "argdo" => {}
        _ => {
            vim_rest(scan, false);
        }
    }
}
/// A letter of a scope and the name after it.
fn vim_scope(scan: &mut Scan) {
    if b"gslabvtw".contains(&scan.peek(0)) && scan.peek(1) == b':' {
        scan.put(2, b'I');
    }
}
/// A key such as <CR>, or a mark such as <buffer>, if one is here.
fn vim_key(scan: &mut Scan) -> bool {
    let end = scan.find(scan.at + 1, |b| {
        !(b.is_ascii_alphanumeric() || b"-_|\\/".contains(&b))
    });
    let is = scan.s.get(end) == Some(&b'>') && end > scan.at + 1;
    if is {
        scan.put(1, b'e');
        scan.to(end, b'X');
        scan.put(1, b'e');
    }
    is
}
fn vim_keys(scan: &mut Scan) {
    while !scan.done() {
        scan.at = scan.find(scan.at, |b| b == b'<');
        if scan.before() == b'\\' {
            scan.at -= 1;
            scan.put(1, b'e');
        }
        if !vim_key(scan) {
            scan.at += 1;
        }
    }
}
fn vim_options(scan: &mut Scan) {
    while !scan.done() {
        scan.blanks();
        match scan.peek(0) {
            b'"' => return vim_comment(scan),
            b'|' => return,
            _ => {}
        }
        let to = scan.word_end(scan.at);
        let mut name = &scan.s[scan.at..to];
        for start in [&b"no"[..], b"inv"] {
            if scan.kind_of(words::VIM_OPTIONS, name) == 0 {
                name = name.strip_prefix(start).unwrap_or(name);
            }
        }
        let known = scan.kind_of(words::VIM_OPTIONS, name);
        scan.to(to, known);
        if known > 0 && matches!(scan.peek(0), b'!' | b'&') {
            scan.put(1, known);
        }
        let sign = scan.find(scan.at, |b| !b"+-^=:!?&<".contains(&b));
        if sign > scan.at {
            scan.to(sign, b'o');
            while !scan.done() && !is_blank(scan.peek(0)) {
                match scan.peek(0) {
                    b'\\' => scan.at += 2,
                    b':' | b',' => scan.put(1, b'e'),
                    _ => scan.at += 1,
                }
            }
        } else if scan.at < scan.s.len() && !is_blank(scan.peek(0)) {
            scan.at += 1;
        }
    }
}
fn vim_highlight(scan: &mut Scan) {
    const GROUPS: &str = "Comment Constant String Character Number Boolean Float Identifier \
        Function Statement Conditional Repeat Label Operator Keyword Exception PreProc Include \
        Define Macro PreCondit Type StorageClass Structure Typedef Special SpecialChar Tag \
        Delimiter SpecialComment Debug Underlined Ignore Error Todo clear link default def";
    while !scan.done() {
        scan.blanks();
        if matches!(scan.peek(0), b'"' | b'|') {
            return vim_rest(scan, false);
        }
        let to = scan.find(scan.at, |b| is_blank(b) || b == b'=');
        let word = &scan.s[scan.at..to];
        let given = scan.s.get(to) == Some(&b'=');
        let known = given || GROUPS.split(' ').any(|name| name.as_bytes() == word);
        scan.to(to, if known { b'Y' } else { 0 });
        if !given {
            continue;
        }
        let color = matches!(scan.before(), b'g' | b'p');
        let terminal = word.starts_with(b"cterm");
        scan.at += 1;
        while !scan.done() && !is_blank(scan.peek(0)) {
            let to = scan.find(scan.at, |b| is_blank(b) || b == b',');
            let own = &scan.s[scan.at..to];
            let kind = match own.first() {
                Some(b'#') if own.len() == 7 => b'N',
                Some(b'0'..=b'9') => b'N',
                _ if own.eq_ignore_ascii_case(b"none") || !color => b'P',
                _ if terminal => b'K',
                _ => 0,
            };
            scan.to(to, kind);
            if scan.peek(0) == b',' {
                scan.at += 1;
            }
        }
    }
}
/// What a command gets, up to a bar: an expression, or words that can be anything.
fn vim_rest(scan: &mut Scan, value: bool) {
    // The brackets that are open, and whether each holds a list.
    let mut lists = Vec::new();
    while !scan.done() {
        let b = scan.peek(0);
        let first = is_blank(scan.before());
        match b {
            b'|' if scan.peek(1) != b'|' => return,
            b'"' if first && scan.find_text(scan.at + 1, b"\"").is_none() => {
                return vim_comment(scan);
            }
            b'"' => {
                scan.put(1, b'S');
                vim_text(scan);
            }
            b'\'' => {
                scan.put(1, b'S');
                // Two of them are one in the text.
                loop {
                    scan.to(scan.find(scan.at, |b| b == b'\''), b'S');
                    if scan.peek(1) != b'\'' {
                        break;
                    }
                    scan.put(2, b'X');
                }
                scan.put(1, b'S');
            }
            b'0'..=b'9' => scan.to(scan.number().0, b'N'),
            b'?' | b':' if !value || !first => scan.at += 1,
            b'?' | b':' => scan.put(1, 135),
            b'&' if is_word(scan.peek(1)) => scan.to(scan.word_end(scan.at + 1), b'I'),
            b'$' if is_word(scan.peek(1)) => scan.to(scan.word_end(scan.at + 1), b'P'),
            b'@' if first && !scan.done() => scan.put(2, b'X'),
            b'%' if first && matches!(scan.peek(1), 0 | b' ' | b':') => {
                let to = scan.find(scan.at + 1, |b| !(b == b':' || b.is_ascii_alphabetic()));
                scan.to(to, b'I');
            }
            b'[' => {
                let before = scan.s[..scan.at].trim_ascii_end();
                let list = first && !before.ends_with(b"let") && !before.ends_with(b"for");
                lists.push(list);
                scan.put(1, if list { b'e' } else { 0 });
            }
            b']' => {
                let list = lists.pop().unwrap_or(false);
                scan.put(1, if list { b'e' } else { 0 });
            }
            b'(' | b')' | b'{' | b'}' => scan.put(1, b'e'),
            b'<' if !value && vim_key(scan) => {}
            b'|' | b'&' => scan.put(2, 135),
            b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'.' => {
                scan.put(1, 135);
                if value && b == b'=' && matches!(scan.peek(0), b'~' | b'=') {
                    scan.put(1, 135);
                }
                if value
                    && matches!(scan.before(), b'~' | b'=')
                    && matches!(scan.peek(0), b'#' | b'?')
                {
                    scan.put(1, 135);
                }
            }
            _ if is_word(b) => {
                if scan.peek(1) == b':' && b"gslabvtw".contains(&b) {
                    // The names of the editor's own have one color, and of others the letter.
                    let to = scan.word_end(scan.at + 2);
                    let end = if b == b'v' { to } else { scan.at + 2 };
                    let called = scan.s.get(to) == Some(&b'(');
                    scan.to(end, if called { 0 } else { b'I' });
                    scan.at = to;
                    continue;
                }
                let to = scan.find(scan.at, |b| !(is_word(b) || b == b'#'));
                let word = &scan.s[scan.at..to];
                let kind = match scan.s.get(to) {
                    Some(b'(') => scan.kind_of(words::VIM_FUNCTIONS, word),
                    _ if word == b"in" => b'T',
                    // Measured: a word that is the name of a command has the color of one.
                    _ if !value && first && vim_name(scan, word).is_some() => b'T',
                    _ => 0,
                };
                scan.to(to, kind);
            }
            _ => scan.at += 1,
        }
    }
}
/// A text between two ", after the first one.
fn vim_text(scan: &mut Scan) {
    while !scan.done() {
        let next = scan.find(scan.at, |b| matches!(b, b'"' | b'\\'));
        scan.to(next, b'S');
        match (scan.peek(0), scan.peek(1)) {
            (b'"', _) => return scan.put(1, b'S'),
            (b'\\', b'<') => {
                let end = scan.find(scan.at, |b| b == b'>');
                scan.put(2, b'e');
                scan.to(end, b'X');
                scan.put(1, b'e');
            }
            _ => scan.put(scan.escape(), b'X'),
        }
    }
}
