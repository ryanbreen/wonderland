//! Regular expressions: `match` and what is made from it.
use crate::object::Object;
use crate::operate::{fail, told, Result};
use crate::utf8;
use crate::value::{Text, Value};
use bu_bytes::Charset;
use bu_pcre::{Captures, Error, Options, Regex};
use std::cell::RefCell;
use std::rc::Rc;

/// A pattern in the words of the library that matches, and the names of its groups, of which
/// two can have the same one: what they are called there, and here.
struct Translated {
    text: String,
    names: Vec<(String, String)>,
}

/// How a part of a pattern is read: whether the case of letters counts, whether spaces and
/// comments are nothing, and whether it is in a look-behind. A group ends with those it began with.
#[derive(Clone, Copy, Default)]
struct Modes {
    icase: bool,
    extended: bool,
    behind: bool,
}
/// The modes in the words of an option group, `(?i-x)` or `(?i-x:`, and how long those are.
fn options(after: &str, mut modes: Modes) -> Option<(Modes, usize)> {
    let letters = after.strip_prefix('?')?;
    let end = letters.find(|c: char| !c.is_ascii_lowercase() && c != '-')?;
    if !letters[end..].starts_with([':', ')']) {
        return None;
    }
    let mut on = true;
    for letter in letters[..end].chars() {
        match letter {
            '-' => on = false,
            'i' => modes.icase = on,
            'x' => modes.extended = on,
            _ => {}
        }
    }
    Some((modes, 1 + end))
}

/// An escape without its backslash: how long it is, and the character that it stands for, if it is
/// one with a number.
fn escape(after: &str) -> (usize, Option<char>) {
    let digits = |from: usize, most: usize, radix: u32| {
        let digits = after[from..].chars().take(most).take_while(|c| c.is_digit(radix)).count();
        let value = u32::from_str_radix(&after[from..from + digits], radix);
        (from + digits, value.ok().and_then(char::from_u32))
    };
    let braces = |radix: u32| {
        let end = after.find('}').map_or(after.len(), |end| end + 1);
        let value = after.get(2..end - 1).and_then(|text| u32::from_str_radix(text, radix).ok());
        (end, value.and_then(char::from_u32))
    };
    match after.as_bytes() {
        [b'x', b'{', ..] => braces(16),
        [b'o', b'{', ..] => braces(8),
        [b'p' | b'P', b'{', ..] => (braces(16).0, None),
        [b'x', ..] => digits(1, 2, 16),
        [b'0', ..] | [b'1'..=b'3', b'0'..=b'7', b'0'..=b'7', ..] => digits(0, 3, 8),
        [b'c', ..] => (1 + after[1..].chars().next().map_or(0, char::len_utf8), None),
        _ => (after.chars().next().map_or(0, char::len_utf8), None),
    }
}
/// A pattern after the comments at its start, and after the spaces where those are nothing.
fn after_comments(mut rest: &str, extended: bool) -> &str {
    loop {
        rest = if let Some((_, after)) = rest.strip_prefix("(?#").and_then(|r| r.split_once(')')) {
            after
        } else if extended && rest.starts_with(|c: char| c.is_ascii_whitespace()) {
            &rest[1..]
        } else if extended && rest.starts_with('#') {
            rest.split_once('\n').map_or("", |(_, after)| after)
        } else {
            return rest;
        }
    }
}
/// The names that Unicode gives to its general categories, and the short ones.
const CATEGORIES: &[(&str, &str)] = &[
    ("casedletter", "LC"),
    ("closepunctuation", "Pe"),
    ("combiningmark", "M"),
    ("connectorpunctuation", "Pc"),
    ("control", "Cc"),
    ("currencysymbol", "Sc"),
    ("dashpunctuation", "Pd"),
    ("decimalnumber", "Nd"),
    ("enclosingmark", "Me"),
    ("finalpunctuation", "Pf"),
    ("format", "Cf"),
    ("initialpunctuation", "Pi"),
    ("letter", "L"),
    ("letternumber", "Nl"),
    ("lineseparator", "Zl"),
    ("lowercaseletter", "Ll"),
    ("mark", "M"),
    ("mathsymbol", "Sm"),
    ("modifierletter", "Lm"),
    ("modifiersymbol", "Sk"),
    ("nonspacingmark", "Mn"),
    ("number", "N"),
    ("openpunctuation", "Ps"),
    ("other", "C"),
    ("otherletter", "Lo"),
    ("othernumber", "No"),
    ("otherpunctuation", "Po"),
    ("othersymbol", "So"),
    ("paragraphseparator", "Zp"),
    ("privateuse", "Co"),
    ("punct", "P"),
    ("punctuation", "P"),
    ("separator", "Z"),
    ("spaceseparator", "Zs"),
    ("spacingmark", "Mc"),
    ("surrogate", "Cs"),
    ("symbol", "S"),
    ("titlecaseletter", "Lt"),
    ("unassigned", "Cn"),
    ("uppercaseletter", "Lu"),
];
/// What follows \p or \P, `{NAME}`, in the words of the library: a class for a bracket.
fn property(letter: char, name: &str) -> String {
    let short: String = name.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).collect();
    let short = short.to_ascii_lowercase();
    let (not, short) = match short.strip_prefix('^') {
        Some(short) => (letter == 'p', short),
        None => (letter == 'P', short.as_str()),
    };
    let class = |name: &str| format!("[:{}{name}:]", if not { "^" } else { "" });
    let known = |name: &str| format!("\\{}{{{name}}}", if not { 'P' } else { 'p' });
    match short {
        "alnum" | "blank" | "cntrl" | "digit" | "graph" | "print" | "word" | "xdigit" => class(short),
        "alpha" | "lower" | "space" | "upper" => class(short),
        "posixpunct" => class("punct"),
        "assigned" => format!("\\{}{{Cn}}", if not { 'p' } else { 'P' }),
        _ => match CATEGORIES.binary_search_by_key(&short, |entry| entry.0) {
            Ok(at) => known(CATEGORIES[at].1),
            // A script has only the characters that are its own, and not those that it shares.
            Err(_) => match known(&format!("sc:{short}")) {
                script if Regex::new(&script).is_ok() => script,
                _ => known(short),
            },
        },
    }
}
/// The first character that a pattern asks for, and what comes after it.
fn letter(rest: &str, extended: bool) -> Option<(char, &str)> {
    let rest = after_comments(rest, extended);
    let first = rest.chars().next()?;
    let after = &rest[first.len_utf8()..];
    if first == '\\' {
        let (length, value) = escape(after);
        return Some((value?, &after[length..]));
    }
    Some((first, after))
}
/// A pattern with a backslash before each sign between `\Q` and `\E` instead of those.
fn unquoted(pattern: &str) -> String {
    let mut text = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some((before, after)) = rest.split_once('\\') {
        text.push_str(before);
        if let Some(quoted) = after.strip_prefix('Q') {
            let (quoted, after) = quoted.split_once("\\E").unwrap_or((quoted, ""));
            for c in quoted.chars() {
                if c.is_ascii() && !c.is_ascii_alphanumeric() {
                    text.push('\\');
                }
                text.push(c);
            }
            rest = after;
        } else {
            text.push('\\');
            let length = after.chars().next().map_or(0, char::len_utf8);
            text.push_str(&after[..length]);
            rest = &after[length..];
        }
    }
    text + rest
}

/// What the two do not agree on: some letters after a backslash that mean nothing here, the end
/// of the text, which can be before a newline, and `{,2}`, which is only text.
fn translated(pattern: &str, mut modes: Modes) -> Result<Translated> {
    let unquoted = unquoted(pattern);
    let pattern = unquoted.as_str();
    let mut all = Translated { text: String::with_capacity(pattern.len()), names: Vec::new() };
    let text = &mut all.text;
    // With the option m, the end of each line counts.
    let lines = pattern.split("(?").skip(1).any(|rest| {
        let letters = rest.bytes().take_while(u8::is_ascii_lowercase);
        letters.into_iter().any(|letter| letter == b'm')
    });
    let mut class = false;
    // The ranges of the class, its last character, and whether a dash came after that.
    let (mut ranges, mut last, mut dash) = (Vec::new(), None, false);
    // Where the last item starts in TEXT, those around it with what comes after them, and
    // whether a quantifier has it already. Another one is for both of them.
    let (mut item, mut around, mut quantified) = (0, Vec::new(), false);
    // The first name that is asked for before its group (for \k), or at all, and for \g.
    let (mut missing, mut called, mut run) = (None, None, Vec::new());
    let mut rest = pattern;
    while let Some(next) = rest.chars().next() {
        let after = &rest[next.len_utf8()..];
        if let Some(length) = quantifier(rest).filter(|_| !class) {
            if quantified {
                text.insert_str(item, "(?:");
                text.push(')');
            }
            quantified = true;
            text.push_str(&rest[..length]);
            rest = &rest[length..];
            continue;
        }
        if modes.extended && !class && (next == '#' || next.is_ascii_whitespace()) {
            text.push(' ');
            let comment = || after.split_once('\n').map_or("", |(_, rest)| rest);
            rest = if next == '#' { comment() } else { after };
            continue;
        }
        if !class && after_comments(rest, false).len() < rest.len() {
            rest = after_comments(rest, false);
            continue;
        }
        if !class {
            quantified = false;
            item = text.len();
        }
        if class {
            // What is not one character with a name or a number ends a range.
            let name = next == '[' && after.starts_with([':', '.', '=']);
            match letter(rest, false).filter(|_| !name) {
                Some(('-', _)) if last.is_some() && !dash => dash = true,
                Some((c, _)) if dash => {
                    ranges.push(last.take().unwrap_or(c)..=c);
                    dash = false;
                }
                Some((c, _)) => {
                    ranges.push(c..=c);
                    last = Some(c);
                }
                None => (last, dash) = (None, false),
            }
        }
        match next {
            ')' if !class => {
                let (start, end, before) = around.pop().unwrap_or((item, ")", modes));
                (item, modes) = (start, before);
                quantified = end.ends_with('*');
                text.push_str(end);
                rest = after;
                continue;
            }
            // All up to where the pattern in it would match.
            '(' if !class && after.starts_with("?~") && !after.starts_with("?~|") => {
                around.push((item, ")(?s:.))*", modes));
                text.push_str("(?:(?!");
                rest = &after[2..];
                continue;
            }
            // One that is the start of what a letter can be, such as `\x73` for that of `ss`.
            '\\' if !class && modes.icase && !modes.behind && letter(rest, false).is_some() => {
                let whole = 1 + escape(after).0;
                let (length, same) = in_other_letters(rest, modes.extended).unwrap_or((whole, None));
                push_ways(text, &rest[..length], same);
                rest = &rest[length..];
                continue;
            }
            '\\' => {
                let (length, _) = escape(after);
                let Some(letter) = after.chars().next() else {
                    text.push('\\');
                    break;
                };
                match letter {
                    'k' | 'g' if !class => {
                        let name = after[1..].strip_prefix('<').map(|name| (name, '>'));
                        let name = name.or(after[1..].strip_prefix('\'').map(|name| (name, '\'')));
                        let name = name.and_then(|(name, close)| name.split_once(close));
                        if let Some((name, after)) = name.filter(|name| begins_name(name.0)) {
                            let own = all.names.iter().filter(|(_, known)| known == name);
                            let to = |own: &str| format!("\\{letter}<{own}>");
                            let mut ways: Vec<_> = own.map(|(own, _)| to(own)).collect();
                            if ways.is_empty() {
                                if letter == 'k' {
                                    missing = missing.or(Some(name));
                                }
                                ways.push(to(&own_name(name)));
                            }
                            called = called.or(Some(name));
                            if letter == 'g' {
                                run.push(name);
                            }
                            if letter == 'k' && ways.len() > 1 {
                                // The last group that has what comes here, and then no other one.
                                ways.reverse();
                                text.push_str(&format!("(?>{})", ways.join("|")));
                            } else {
                                text.push_str(&ways[0]);
                            }
                            rest = after;
                            continue;
                        }
                        text.push('\\');
                        text.push(letter);
                    }
                    // Capital letters are those also where the case of others says nothing.
                    'p' | 'P' if after[1..].starts_with('{') => {
                        let name = after[2..].split_once('}').map_or("", |(name, _)| name);
                        let own = property(letter, name);
                        let set = format!("[{own}]");
                        if Regex::new(&set).is_err() {
                            let what = "invalid character property name";
                            let cut = name.char_indices().nth(27).filter(|_| name.len() > 30);
                            let name = cut.map_or(name.into(), |(at, _)| format!("{}...", &name[..at]));
                            return fail(format!("Regex failure: {what} {{{name}}}"));
                        }
                        match class {
                            true => text.push_str(&own),
                            false => text.push_str(&format!("(?-i:{set})")),
                        }
                    }
                    'v' => text.push_str("\\x0b"),
                    'O' if !class => text.push_str("(?s:.)"),
                    'h' | 'H' | 'V' | 'i'..='j' | 'I'..='J' | 'l'..='m' | 'L'..='M' | 'q' | 'T'
                    | 'u' | 'U' | 'F' | 'C' => text.push(letter),
                    _ => {
                        text.push('\\');
                        text.push_str(&after[..length]);
                    }
                }
                rest = &after[length..];
                continue;
            }
            '[' if !class => {
                class = true;
                ranges.clear();
                (last, dash) = (None, false);
                // The first one is a member of the class.
                let start = if after.starts_with('^') { 1 } else { 0 };
                let start = start + usize::from(after[start..].starts_with(']'));
                text.push('[');
                text.push_str(&after[..start]);
                rest = &after[start..];
                continue;
            }
            '[' if after.starts_with([':', '.', '=']) => {
                let end = after.find(']').map_or(after.len(), |end| end + 1);
                text.push('[');
                text.push_str(&after[..end]);
                rest = &after[end..];
                continue;
            }
            ']' if class => {
                class = false;
                // Letters for one of its characters count as well, if it is not one of all others.
                if modes.icase && !modes.behind && !text[item..].starts_with("[^") {
                    let mut ways = Vec::new();
                    SPELLED.with(|all| {
                        let all = all.iter().filter(|(_, c)| ranges.iter().any(|r| r.contains(c)));
                        ways.extend(all.map(|(letters, _)| letters.clone()));
                    });
                    ways.dedup();
                    if !ways.is_empty() {
                        text.insert_str(item, "(?:");
                        text.push_str(&format!("]|{})", ways.join("|")));
                        rest = after;
                        continue;
                    }
                }
            }
            '$' if !class && !lines => {
                text.push_str("\\Z");
                rest = after;
                continue;
            }
            '{' if !class && after.starts_with(',') => text.push('\\'),
            '(' if !class && after.starts_with("?^") => {
                return fail("Regex failure: undefined group option");
            }
            '(' if !class => {
                let options = options(after, modes);
                if let Some((new, length)) = options {
                    let end = length + 1;
                    text.push('(');
                    text.push_str(&after[..end]);
                    if after[..end].ends_with(':') {
                        around.push((item, ")", modes));
                    }
                    modes = new;
                    rest = &after[end..];
                    continue;
                }
                around.push((item, ")", modes));
                modes.behind |= after.starts_with("?<=") || after.starts_with("?<!");
                let name = after.strip_prefix("?<").filter(|name| !name.starts_with(['=', '!']));
                let name = name.map(|name| (name, '>'));
                let name = name.or(after.strip_prefix("?'").map(|name| (name, '\'')));
                if let Some((name, close)) = name {
                    if name.is_empty() {
                        return fail("Regex failure: end pattern with unmatched parenthesis");
                    }
                    if name.starts_with(close) {
                        return fail("Regex failure: group name is empty");
                    }
                    // All but the first character can be anything.
                    let end = name.char_indices().skip(1).find(|(_, c)| *c == close || *c == ')');
                    let (name, after) = name.split_at(end.map_or(name.len(), |(end, _)| end));
                    if !begins_name(name) {
                        let number = |c: char| c.is_ascii_digit() || "+-".contains(c);
                        let what = match name.starts_with(number) {
                            true => "group name",
                            false => "char in group name",
                        };
                        return fail(format!("Regex failure: invalid {what} <{name}>"));
                    }
                    if !after.starts_with(close) {
                        // Where the pattern ends in it, the message leaves out the last character.
                        let cut = name.char_indices().last().filter(|(at, _)| *at > 0);
                        let cut = cut.filter(|_| after.is_empty());
                        let name = &name[..cut.map_or(name.len(), |(at, _)| at)];
                        return fail(format!("Regex failure: invalid group name <{name}>"));
                    }
                    let mut own = own_name(name);
                    while all.names.iter().any(|(known, _)| *known == own) {
                        own = format!("{own}__{}", all.names.len());
                    }
                    text.push_str("(?<");
                    text.push_str(&own);
                    text.push('>');
                    all.names.push((own, name.into()));
                    rest = &after[1..];
                    continue;
                }
            }
            _ if modes.icase && !modes.behind && !class => {
                if let Some((length, same)) = in_other_letters(rest, modes.extended) {
                    push_ways(text, &rest[..length], same);
                    rest = &rest[length..];
                    continue;
                }
            }
            _ => {}
        }
        text.push(next);
        rest = after;
    }
    let unknown = |called: &&str| !all.names.iter().any(|(_, name)| name == called);
    if let Some(name) = missing.or(called.filter(unknown)) {
        return fail(format!("Regex failure: undefined name <{name}> reference"));
    }
    let twice = |name: &&&str| all.names.iter().filter(|(_, known)| known == **name).count() > 1;
    match run.iter().find(twice) {
        Some(name) => fail(format!("Regex failure: multiplex definition name <{name}> call")),
        None => Ok(all),
    }
}

/// The letters of a character whose capital form has more of them, such as those of the German
/// sharp s: the rows F of Unicode's CaseFolding.txt.
fn spelled(c: char) -> Option<String> {
    let has = matches!(u32::from(c), 0xdf | 0x149 | 0x1f0 | 0x390 | 0x3b0 | 0x587
        | 0x1e96..=0x1e9a | 0x1e9e | 0x1f50..=0x1ffc | 0xfb00..=0xfb17);
    let c = if c == 'ẞ' { 'ß' } else { c };
    let letters: String = c.to_uppercase().flat_map(char::to_lowercase).collect();
    (has && letters.chars().count() > 1).then_some(letters)
}
thread_local! {
    /// All such characters after their letters, the longest ones first.
    static SPELLED: Vec<(String, char)> = {
        let all = "ßẞŉǰΐΰև".chars().chain('ẖ'..='ẚ').chain('ὐ'..='ῼ').chain('ﬀ'..='ﬗ');
        let mut all: Vec<_> = all.filter_map(|c| Some((spelled(c)?, c))).collect();
        all.sort_by_key(|(letters, _)| std::cmp::Reverse(letters.len()));
        all
    };
}
/// What else can stand for the start of a pattern where the case says nothing, and how much of
/// it that is. A quantifier after letters is only for the last of them.
fn in_other_letters(rest: &str, extended: bool) -> Option<(usize, Option<String>)> {
    let (first, after) = letter(rest, false)?;
    if let Some(letters) = spelled(first) {
        return Some((rest.len() - after.len(), Some(letters)));
    }
    if !first.is_alphabetic() && !first.is_ascii_punctuation() {
        return None;
    }
    SPELLED.with(|all| {
        all.iter().find_map(|(letters, c)| {
            let mut left = rest;
            for want in letters.chars() {
                let (c, after) = letter(left, extended)?;
                if !c.to_lowercase().eq(want.to_lowercase()) {
                    return None;
                }
                left = after;
            }
            let length = rest.len() - left.len();
            quantifier(after_comments(left, extended)).is_none().then(|| (length, Some(c.to_string())))
        })
    })
}
/// Write a part of a pattern, with what else can stand for it.
fn push_ways(text: &mut String, part: &str, same: Option<String>) {
    match same {
        Some(same) => text.push_str(&format!("(?:{part}|{same})")),
        None => text.push_str(part),
    }
}

/// The length of the quantifier at the start of a pattern.
fn quantifier(rest: &str) -> Option<usize> {
    let length = match rest.strip_prefix('{') {
        Some(inner) => {
            let (range, _) = inner.split_once('}')?;
            let (least, most) = range.split_once(',').unwrap_or((range, ""));
            let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
            (!least.is_empty() && digits(least) && digits(most)).then_some(range.len() + 2)?
        }
        None => rest.starts_with(['*', '+', '?']).then_some(1)?,
    };
    Some(length + usize::from(rest[length..].starts_with(['?', '+'])))
}
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn begins_name(name: &str) -> bool {
    name.starts_with(|c: char| in_name(c) && !c.is_ascii_digit())
}
/// A name for the library, which takes only letters, digits, and underscores.
fn own_name(name: &str) -> String {
    let mut own = String::with_capacity(name.len());
    for c in name.chars() {
        match in_name(c) {
            true => own.push(c),
            false => own.push_str(&format!("_{:x}_", u32::from(c))),
        }
    }
    own
}

/// A pattern with the flags that say how to use it.
pub struct Pattern {
    regex: Regex,
    /// The name of each group.
    names: Vec<Value>,
    all: bool,
    source: (Text, Option<Text>),
    longest: bool,
}
/// The last patterns that were used, so that each is read only once.
#[derive(Default)]
pub struct Patterns(RefCell<Vec<Rc<Pattern>>>);
const KEPT: usize = 32;

/// How the reason is called here.
fn reason(error: Error) -> String {
    let Error::Syntax(text) = error else { return error.to_string() };
    let known = match text {
        "missing closing parenthesis" => "end pattern with unmatched parenthesis",
        "missing terminating ] for character class" => "premature end of char-class",
        "quantifier does not follow a repeatable item" => {
            "target of repeat operator is not specified"
        }
        "numbers out of order in {} quantifier" => {
            "upper is smaller than lower in repeat range"
        }
        "\\ at end of pattern" => "end pattern at escape",
        "unmatched closing parenthesis" => "unmatched close parenthesis",
        "range out of order in character class" => "empty range in char class",
        "unrecognized character after (? or (?-" => "undefined group option",
        "reference to non-existent subpattern" => "invalid backref number/name",
        "unknown POSIX class name" => "invalid POSIX bracket type",
        "length of lookbehind assertion is not limited" => "invalid pattern in look-behind",
        other => other,
    };
    known.into()
}

impl Patterns {
    fn get(&self, pattern: &Value, flags: &Value) -> Result<Rc<Pattern>> {
        let mut kept = self.0.borrow_mut();
        let same = |known: &Rc<Pattern>| {
            pattern.text_bytes() == Some(known.source.0.as_bytes())
                && flags.text_bytes() == known.source.1.as_ref().map(Text::as_bytes)
                && (flags.text().is_some() || matches!(flags, Value::Null))
        };
        if let Some(at) = kept.iter().position(same) {
            return Ok(kept[at].clone());
        }
        let new = Rc::new(Pattern::read(pattern, flags)?);
        if kept.len() == KEPT {
            kept.pop();
        }
        kept.insert(0, new.clone());
        Ok(new)
    }
}

impl Pattern {
    fn read(pattern: &Value, flags: &Value) -> Result<Self> {
        let Ok(text) = pattern.clone().into_text() else {
            return fail(format!("{} is not a string", told(pattern)));
        };
        let mut all = false;
        let mut not_empty = false;
        let mut inner = String::new();
        let (mut icase, mut longest) = (false, false);
        let known = match flags {
            Value::Null => None,
            flags => match flags.clone().into_text() {
                Ok(flags) => Some(flags),
                Err(_) => return fail(format!("{} is not a string", told(flags))),
            },
        };
        for flag in known.as_ref().map_or("", Text::as_str).chars() {
            match flag {
                'g' => all = true,
                'i' => icase = true,
                'x' => inner.push('x'),
                'p' => inner.push('s'),
                'n' => not_empty = true,
                // The start and the end of a line are those of the text all the same.
                's' => {}
                'l' => longest = true,
                _ => {
                    let flags = known.as_ref().map_or("", Text::as_str);
                    return fail(format!("{flags} is not a valid modifier string"));
                }
            }
        }
        // Classes know all letters. Saying so costs time where there are none.
        let classes = text.as_str().contains('\\') || text.as_str().contains("[:");
        let mut source = String::from(if classes { "(*UCP)" } else { "" });
        if not_empty {
            source.push_str("(*NOTEMPTY)");
        }
        if !inner.is_empty() {
            source.push_str(&format!("(?{inner})"));
        }
        let modes = Modes { icase, extended: inner.contains('x'), behind: false };
        let translated = translated(text.as_str(), modes)?;
        source.push_str(&translated.text);
        let options = Options { charset: Charset::Utf8, icase, whole: false };
        let regex = match Regex::with_any_lookbehind(source.as_bytes(), options) {
            Ok(regex) => regex,
            Err(error) => return fail(format!("Regex failure: {}", reason(error))),
        };
        let mut names = vec![Value::Null; regex.group_count()];
        for (group, name) in regex.named_groups() {
            let known = translated.names.iter().find(|(own, _)| own == name);
            names[group - 1] = known.map_or(name, |(_, name)| name).as_str().into();
        }
        Ok(Self { regex, names, all, source: (text, known), longest })
    }

    /// Call DONE with each match.
    fn each(&self, text: &str, mut done: impl FnMut(Captures) -> Result<()>) -> Result<()> {
        let mut from = 0;
        let searches = self.regex.searches(text.as_bytes());
        while from <= text.len() {
            let found = match self.longest {
                true => searches.longest_at(from),
                false => searches.captures_at(from),
            };
            let found = match found {
                Ok(found) => found,
                Err(error) => return fail(format!("Regex failure: {}", reason(error))),
            };
            let Some(captures) = found else { break };
            let whole = captures[0].clone().unwrap_or(from..from);
            from = whole.end;
            if whole.is_empty() {
                from += text[from..].chars().next().map_or(1, char::len_utf8);
            }
            done(captures)?;
            if !self.all {
                break;
            }
        }
        Ok(())
    }
}

/// Counts characters up to places that come one after another.
struct Places<'a> {
    text: &'a str,
    ascii: bool,
    at: usize,
    count: usize,
}
impl<'a> Places<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, ascii: text.is_ascii(), at: 0, count: 0 }
    }
    fn of(&mut self, place: usize) -> usize {
        if self.ascii {
            return place;
        }
        let text = self.text.as_bytes();
        if place < self.at {
            self.count -= utf8::count(&text[place..self.at]);
        } else {
            self.count += utf8::count(&text[self.at..place]);
        }
        self.at = place;
        self.count
    }
    fn length(&self, text: &str) -> usize {
        if self.ascii {
            text.len()
        } else {
            utf8::count(text.as_bytes())
        }
    }
}

/// A match as `match` gives it.
fn told_match(pattern: &Pattern, places: &mut Places<'_>, captures: &Captures) -> Value {
    let text = places.text;
    let whole = captures[0].clone().unwrap_or_default();
    let offset = places.of(whole.start);
    let string = &text[whole.clone()];
    let mut object = Object::with_capacity(4);
    object.insert("offset".into(), offset.into());
    object.insert("length".into(), places.length(string).into());
    object.insert("string".into(), string.into());
    let groups = pattern.names.iter().enumerate().map(|(group, name)| {
        let mut object = Object::with_capacity(4);
        let part = captures.get(group + 1).cloned().flatten();
        let (at, length, string) = match part {
            _ if whole.is_empty() => (offset.into(), 0, Value::from("")),
            Some(part) => {
                let string = &text[part.clone()];
                (places.of(part.start).into(), places.length(string), string.into())
            }
            None => ((-1.0).into(), 0, Value::Null),
        };
        object.insert("offset".into(), at);
        if length == 0 {
            object.insert("string".into(), string);
            object.insert("length".into(), length.into());
        } else {
            object.insert("length".into(), length.into());
            object.insert("string".into(), string);
        }
        object.insert("name".into(), name.clone());
        object.into()
    });
    let groups: Vec<Value> = groups.collect();
    object.insert("captures".into(), groups.into());
    object.into()
}
/// The groups with names, as an object.
fn told_names(pattern: &Pattern, text: &str, captures: &Captures) -> Value {
    let empty = captures[0].as_ref().is_none_or(std::ops::Range::is_empty);
    let mut object = Object::default();
    for (group, name) in pattern.names.iter().enumerate() {
        let Ok(name) = name.clone().into_text() else { continue };
        let value = match captures.get(group + 1).cloned().flatten() {
            _ if empty => "".into(),
            Some(part) => text[part].into(),
            None => Value::Null,
        };
        object.insert(name, value);
    }
    object.into()
}

fn text_of(value: &Value) -> Result<&str> {
    match value.text() {
        Some(text) => Ok(text),
        None => fail(format!("{} cannot be matched, as it is not a string", told(value))),
    }
}

/// The pattern and the flags where they can come as an array.
fn pair(pattern: &Value) -> Result<(Value, Value)> {
    match pattern {
        Value::Array(pair) if !pair.as_slice().is_empty() => {
            let pair = pair.as_slice();
            Ok((pair[0].clone(), pair.get(1).cloned().unwrap_or_default()))
        }
        _ if pattern.text().is_some() => Ok((pattern.clone(), Value::Null)),
        _ => fail(format!("{} not a string or array", pattern.kind().name())),
    }
}

/// What to make from matches.
#[derive(Clone, Copy, PartialEq)]
pub enum Wanted {
    Matches,
    Names,
    Scan,
}

impl Patterns {
    pub fn test(&self, value: &Value, pattern: &Value, flags: Option<&Value>) -> Result<Value> {
        let text = text_of(value)?;
        let pattern = self.found(pattern, flags)?;

        match pattern.regex.is_match(text) {
            Ok(is) => Ok(is.into()),
            Err(error) => fail(format!("Regex failure: {}", reason(error))),
        }
    }
    fn found(&self, pattern: &Value, flags: Option<&Value>) -> Result<Rc<Pattern>> {
        match flags {
            Some(flags) => self.get(pattern, flags),
            None if pattern.text().is_some() => self.get(pattern, &Value::Null),
            None => {
                let (pattern, flags) = pair(pattern)?;
                self.get(&pattern, &flags)
            }
        }
    }
    /// All matches, as an array.
    pub fn matches(
        &self,
        value: &Value,
        pattern: &Value,
        flags: Option<&Value>,
        wanted: Wanted,
    ) -> Result<Value> {
        let text = text_of(value)?;
        let pattern = self.found(pattern, flags)?;
        let mut places = Places::new(text);
        let mut all = Vec::new();
        pattern.each(text, |captures| {
            all.push(match wanted {
                Wanted::Matches => told_match(&pattern, &mut places, &captures),
                Wanted::Names => told_names(&pattern, text, &captures),
                Wanted::Scan if pattern.names.is_empty() => {
                    text[captures[0].clone().unwrap_or_default()].into()
                }
                Wanted::Scan => {
                    let empty = captures[0].as_ref().is_none_or(std::ops::Range::is_empty);
                    let groups = captures[1..].iter().map(|part| match part {
                        _ if empty => "".into(),
                        Some(part) => text[part.clone()].into(),
                        None => Value::Null,
                    });
                    groups.collect::<Vec<Value>>().into()
                }
            });
            Ok(())
        })?;
        Ok(all.into())
    }
    pub fn split(&self, value: &Value, pattern: &Value, flags: &Value) -> Result<Value> {
        let flags = with_all(flags)?;
        let text = text_of(value)?;
        let pattern = self.get(pattern, &flags)?;
        let mut parts = Vec::new();
        let mut from = 0;
        pattern.each(text, |captures| {
            let whole = captures[0].clone().unwrap_or_default();
            parts.push(text[from..whole.start].into());
            from = whole.end;
            Ok(())
        })?;
        parts.push(text[from..].into());
        Ok(parts.into())
    }
    /// The text with other ones for its matches: one for each output that REPLACE gives for a
    /// match, whose outputs go into the results in turn.
    pub fn substitute(
        &self,
        value: &Value,
        pattern: &Value,
        flags: &Value,
        mut replace: impl FnMut(Value, &mut dyn FnMut(Value) -> Result<()>) -> Result<()>,
    ) -> Result<Vec<Value>> {
        let text = text_of(value)?;
        let pattern = self.get(pattern, flags)?;
        let mut results: Vec<Text> = Vec::new();
        let mut from = 0;
        pattern.each(text, |captures| {
            let whole = captures[0].clone().unwrap_or_default();
            let gap = &text[from..whole.start];
            let names = told_names(&pattern, text, &captures);
            let mut at = 0;
            replace(names, &mut |new| {
                if at == results.len() {
                    results.push(String::with_capacity(text.len()).into());
                }
                results[at].push(gap);
                match new.text() {
                    Some(new) => results[at].push(new),
                    None if matches!(new, Value::Null) => {}
                    None => {
                        let before = results[at].clone().into();
                        return crate::operate::add(before, new).map(|_| ());
                    }
                }
                at += 1;
                Ok(())
            })?;
            from = whole.end;
            Ok(())
        })?;
        if results.is_empty() {
            return Ok(vec![value.clone()]);
        }
        for result in &mut results {
            result.push(&text[from..]);
        }
        Ok(results.into_iter().map(Value::from).collect())
    }
}

/// The flags and g.
pub fn with_all(flags: &Value) -> Result<Value> {
    crate::operate::add("g".into(), flags.clone())
}
