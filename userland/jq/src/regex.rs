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

/// What the two do not agree on: some letters after a backslash that mean nothing here, the end
/// of the text, which can be before a newline, and `{,2}`, which is only text.
fn translated(pattern: &str, icase: bool) -> Result<Translated> {
    let mut all = Translated { text: String::with_capacity(pattern.len()), names: Vec::new() };
    let text = &mut all.text;
    // With the option m, the end of each line counts.
    let lines = pattern.split("(?").skip(1).any(|rest| {
        let letters = rest.bytes().take_while(u8::is_ascii_lowercase);
        letters.into_iter().any(|letter| letter == b'm')
    });
    let mut class = false;
    // Where the last item starts in TEXT, those around it with what comes after them, and
    // whether a quantifier has it already. Another one is for both of them.
    let (mut item, mut around, mut quantified) = (0, Vec::new(), false);
    // The first name that is asked for before its group (for \k), or at all (for \g).
    let (mut missing, mut called) = (None, None);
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
        if !class {
            quantified = false;
            item = text.len();
        }
        match next {
            ')' if !class => {
                let (start, end) = around.pop().unwrap_or((item, ")"));
                item = start;
                quantified = end.ends_with('*');
                text.push_str(end);
                rest = after;
                continue;
            }
            // All up to where the pattern in it would match.
            '(' if !class && after.starts_with("?~") && !after.starts_with("?~|") => {
                around.push((item, ")(?s:.))*"));
                text.push_str("(?:(?!");
                rest = &after[2..];
                continue;
            }
            '\\' if after.starts_with('Q') && !class => {
                let end = after.find("\\E").map_or(after.len(), |end| end + 2);
                text.push('\\');
                text.push_str(&after[..end]);
                rest = &after[end..];
                continue;
            }
            '\\' => {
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
                    'p' | 'P' if !class && after[1..].starts_with('{') => {
                        let end = after.find('}').map_or(after.len(), |end| end + 1);
                        text.push_str("(?-i:\\");
                        text.push_str(&after[..end]);
                        text.push(')');
                        rest = &after[end..];
                        continue;
                    }
                    'v' => text.push_str("\\x0b"),
                    'O' if !class => text.push_str("(?s:.)"),
                    'h' | 'H' | 'V' | 'i'..='j' | 'I'..='J' | 'l'..='m' | 'L'..='M' | 'q' | 'T'
                    | 'u' | 'U' | 'F' | 'C' => text.push(letter),
                    _ => {
                        text.push('\\');
                        text.push(letter);
                    }
                }
                rest = &after[letter.len_utf8()..];
                continue;
            }
            '[' if !class => {
                class = true;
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
            ']' => class = false,
            '$' if !class && !lines => {
                text.push_str("\\Z");
                rest = after;
                continue;
            }
            '{' if !class && after.starts_with(',') => text.push('\\'),
            '(' if !class && after.starts_with("?#") && after.contains(')') => {
                rest = after.split_once(')').map_or("", |(_, rest)| rest);
                continue;
            }
            '(' if !class => {
                around.push((item, ")"));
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
            _ if icase && !class => {
                let end = |length: usize| quantifier(&rest[length..]).is_none();
                if let Some((length, same)) = in_other_letters(rest).filter(|found| end(found.0)) {
                    text.push_str(&format!("(?:{}|{same})", &rest[..length]));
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
    match missing.or(called.filter(unknown)) {
        Some(name) => fail(format!("Regex failure: undefined name <{name}> reference")),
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
/// What else can stand for the start of a pattern where the case says nothing, and how much of
/// it that is.
fn in_other_letters(rest: &str) -> Option<(usize, String)> {
    let first = rest.chars().next()?;
    if let Some(letters) = spelled(first) {
        return Some((first.len_utf8(), letters));
    }
    if !first.is_alphabetic() && !first.is_ascii_punctuation() || rest.len() < 2 {
        return None;
    }
    thread_local!(static SPELLED: Vec<(String, char)> = {
        let all = "ßŉǰΐΰև".chars().chain('ẖ'..='ẚ').chain('ὐ'..='ῼ').chain('ﬀ'..='ﬗ');
        let mut all: Vec<_> = all.filter_map(|c| Some((spelled(c)?, c))).collect();
        // The longest ones come first.
        all.sort_by_key(|(letters, _)| std::cmp::Reverse(letters.len()));
        all
    });
    SPELLED.with(|all| {
        all.iter().find_map(|(letters, c)| {
            let mut left = rest.char_indices();
            let same = |want: char| {
                left.next().is_some_and(|(_, c)| c.to_lowercase().eq(want.to_lowercase()))
            };
            letters.chars().all(same).then(|| {
                let end = left.next().map_or(rest.len(), |(at, _)| at);
                (end, c.to_string())
            })
        })
    })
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
        let translated = translated(text.as_str(), icase || text.as_str().starts_with("(?i)"))?;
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
        while from <= text.len() {
            let found = match self.longest {
                true => self.regex.longest_at_bytes(text.as_bytes(), from),
                false => self.regex.captures_at_bytes(text.as_bytes(), from),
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
