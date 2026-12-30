//! Globs in the syntax of gitignore(5), and many of them at once.
use std::{borrow::Cow, collections::HashMap, fmt};

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Bytes(Vec<u8>),
    /// One byte that is no slash, or with the first field also a slash.
    One(bool),
    /// Any number of characters that are no slashes, or any at all.
    Star(bool),
    /// Any number of folders with their slashes.
    Folders,
    /// One byte in these ranges, or in none of them.
    Set(bool, Vec<(char, char)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub Cow<'static, str>);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a glob is read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Syntax {
    pub icase: bool,
    /// A star, a question mark, and a set stop at a slash.
    pub separate: bool,
}

/// A glob for a whole text.
#[derive(Debug, Clone, PartialEq)]
pub struct Glob {
    tokens: Vec<Token>,
    icase: bool,
}

/// The most globs that the braces of one can stand for.
const MOST: usize = 4096;

const DANGLING: &str = "dangling '\\'";
const UNCLOSED: &str = "unclosed character class; missing ']'";

fn wrong<T>(text: &'static str) -> Result<T, Error> {
    Err(Error(text.into()))
}

/// The globs that TEXT with its braces stands for. What is empty in braces stands for none. A
/// brace that closes nothing stays.
fn expand(text: &str) -> Result<Vec<String>, Error> {
    let chars: Vec<char> = text.chars().collect();
    // The globs so far, and inside braces the ones before them and the parts that are done.
    let mut now = vec![String::new()];
    let mut outer: Option<(Vec<String>, Vec<String>)> = None;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let start = at;
        at += 1;
        match c {
            '\\' if at == chars.len() => return wrong(DANGLING),
            '\\' => at += 1,
            '[' => {
                // The braces and commas of a set stand for themselves.
                let mut end = at + usize::from(matches!(chars.get(at), Some('!' | '^')));
                end += usize::from(chars.get(end) == Some(&']'));
                let close = chars[end.min(chars.len())..].iter().position(|&c| c == ']');
                let Some(close) = close else {
                    return wrong(UNCLOSED);
                };
                at = end + close + 1;
            }
            '{' if outer.is_some() => return wrong("nested alternate groups are not allowed"),
            '{' => {
                outer = Some((std::mem::replace(&mut now, vec![String::new()]), Vec::new()));
                continue;
            }
            ',' if outer.is_some() => {
                if let Some((_, done)) = &mut outer {
                    done.append(&mut now);
                    now.push(String::new());
                }
                continue;
            }
            '}' if outer.is_some() => {
                if let Some((before, mut done)) = outer.take() {
                    done.append(&mut now);
                    if done.iter().any(|part| !part.is_empty()) {
                        done.retain(|part| !part.is_empty());
                    }
                    if before.len() * done.len() > MOST {
                        return wrong("the braces stand for too many globs");
                    }
                    let all = before.iter();
                    let joined = all.flat_map(|b| done.iter().map(move |d| format!("{b}{d}")));
                    now = joined.collect();
                }
                continue;
            }
            _ => {}
        }
        for text in &mut now {
            text.extend(&chars[start..at]);
        }
    }
    if outer.is_some() {
        return wrong("unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)");
    }
    Ok(now)
}

fn small(text: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(text) {
        Ok(text) => text.to_lowercase().into_bytes(),
        Err(_) => text.to_ascii_lowercase(),
    }
}

impl Glob {
    /// The globs that TEXT stands for. There is more than one if it has braces.
    pub fn read(text: &str, syntax: Syntax) -> Result<Vec<Self>, Error> {
        let texts = match text.contains(['{', '}']) {
            true => expand(text)?,
            false => vec![text.to_string()],
        };
        texts.iter().map(|text| Self::one(text, syntax)).collect()
    }

    fn one(text: &str, syntax: Syntax) -> Result<Self, Error> {
        let chars: Vec<char> = text.chars().collect();
        let mut tokens: Vec<Token> = Vec::new();
        let mut at = 0;
        fn push(tokens: &mut Vec<Token>, c: char) {
            if !matches!(tokens.last(), Some(Token::Bytes(_))) {
                tokens.push(Token::Bytes(Vec::new()));
            }
            if let Some(Token::Bytes(bytes)) = tokens.last_mut() {
                bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        while let Some(&c) = chars.get(at) {
            at += 1;
            match c {
                '\\' => {
                    let Some(&next) = chars.get(at) else {
                        return wrong(DANGLING);
                    };
                    at += 1;
                    push(&mut tokens, next);
                }
                '?' => tokens.push(Token::One(!syntax.separate)),
                '*' => {
                    let start = at - 1;
                    while chars.get(at) == Some(&'*') {
                        at += 1;
                    }
                    let opens = start == 0 || chars[start - 1] == '/';
                    let next = chars.get(at);
                    // Two stars that are all of a part of the path.
                    if at - start == 2 && opens && matches!(next, None | Some('/')) {
                        if next.is_some() {
                            at += 1;
                            if tokens.last() != Some(&Token::Folders) {
                                tokens.push(Token::Folders);
                            }
                        } else {
                            tokens.push(Token::Star(true));
                        }
                    } else if tokens.last() != Some(&Token::Star(!syntax.separate)) {
                        tokens.push(Token::Star(!syntax.separate));
                    }
                }
                // It closes nothing, and stands for nothing.
                '}' => tokens.push(Token::Bytes(Vec::new())),
                '[' => tokens.push(Self::set(&chars, &mut at)?),
                _ => push(&mut tokens, c),
            }
        }
        // Nothing but folders is any path.
        if tokens[..] == [Token::Folders] {
            tokens = vec![Token::Star(true)];
        }
        if syntax.icase {
            for token in &mut tokens {
                match token {
                    Token::Bytes(bytes) => *bytes = small(bytes),
                    Token::Set(_, ranges) => {
                        let mut more = Vec::new();
                        for &(lo, hi) in ranges.iter() {
                            for c in (lo..=hi).take(1 << 10) {
                                more.extend(c.to_lowercase().map(|c| (c, c)));
                            }
                        }
                        ranges.extend(more);
                    }
                    _ => {}
                }
            }
        }
        Ok(Self {
            tokens,
            icase: syntax.icase,
        })
    }

    fn set(chars: &[char], at: &mut usize) -> Result<Token, Error> {
        let unclosed = wrong(UNCLOSED);
        let mut i = *at;
        let negate = matches!(chars.get(i), Some('!' | '^'));
        i += usize::from(negate);
        let start = i;
        let mut ranges = Vec::new();
        loop {
            let Some(&lo) = chars.get(i) else {
                return unclosed;
            };
            if lo == ']' && i > start {
                break;
            }
            i += 1;
            let mut hi = lo;
            if chars.get(i) == Some(&'-') && chars.get(i + 1).is_some_and(|&c| c != ']') {
                hi = chars[i + 1];
                i += 2;
            }
            if lo > hi {
                return Err(Error(format!("invalid range; '{lo}' > '{hi}'").into()));
            }
            ranges.push((lo, hi));
        }
        *at = i + 1;
        Ok(Token::Set(negate, ranges))
    }

    /// Whether it matches all of TEXT.
    pub fn matches(&self, text: &[u8]) -> bool {
        match self.icase {
            true => self.matches_small(&small(text)),
            false => self.matches_small(text),
        }
    }

    fn matches_small(&self, text: &[u8]) -> bool {
        // A star takes little at first, and more when what follows it does not match. Only the
        // last one that stops at a slash and the last one that does not can still do so.
        let tokens = &self.tokens[..];
        let (mut token, mut at) = (0, 0);
        let mut near: Option<(usize, usize)> = None;
        let mut far: Option<(usize, usize)> = None;
        loop {
            let step = match tokens.get(token) {
                None if at == text.len() => return true,
                None => false,
                Some(Token::Bytes(bytes)) => {
                    let found = text[at..].starts_with(bytes);
                    at += if found { bytes.len() } else { 0 };
                    found
                }
                Some(Token::One(slash)) => {
                    let found = text.get(at).is_some_and(|&b| *slash || b != b'/');
                    at += usize::from(found);
                    found
                }
                Some(Token::Set(negate, ranges)) => {
                    let has = |b: u8| ranges.iter().any(|r| (r.0..=r.1).contains(&b.into()));
                    let fits = |&b: &u8| (b.is_ascii() && has(b)) != *negate;
                    let found = text.get(at).is_some_and(fits);
                    at += usize::from(found);
                    found
                }
                Some(Token::Star(false)) => {
                    near = Some((token, at));
                    true
                }
                Some(Token::Star(true) | Token::Folders) => {
                    (near, far) = (None, Some((token, at)));
                    true
                }
            };
            if step {
                token += 1;
                continue;
            }
            if let Some((star, from)) = near {
                if text.get(from).is_some_and(|&b| b != b'/') {
                    (token, at) = (star + 1, from + 1);
                    near = Some((star, from + 1));
                    continue;
                }
                near = None;
            }
            let Some((star, from)) = far else {
                return false;
            };
            let next = match tokens[star] {
                Token::Folders => {
                    let slash = text[from..].iter().position(|&b| b == b'/');
                    slash.map(|i| from + i + 1)
                }
                _ => (from < text.len()).then_some(from + 1),
            };
            let Some(next) = next else {
                return false;
            };
            (token, at) = (star + 1, next);
            far = Some((star, next));
        }
    }

    /// The text, if this matches only one.
    fn literal(&self) -> Option<&[u8]> {
        match &self.tokens[..] {
            [Token::Bytes(bytes)] => Some(bytes),
            _ => None,
        }
    }
}

/// What a glob of a list is about.
#[derive(Debug, Clone)]
struct Rule {
    glob: Glob,
    /// It is about the path from the folder of the list, and not about the name alone.
    path: bool,
    number: u32,
}

/// Globs in the order of a list, where the last that matches counts.
#[derive(Debug, Default, Clone)]
pub struct Globs {
    /// Names that a glob gives in full, and endings from the last dot on.
    names: HashMap<Vec<u8>, Vec<u32>>,
    endings: HashMap<Vec<u8>, Vec<u32>>,
    rest: Vec<Rule>,
    /// Whether each is about folders alone.
    folders: Vec<bool>,
    icase: bool,
}

impl Globs {
    /// Add a glob, which gets the next number. All of one list have the same regard to case.
    pub fn add(&mut self, text: &str, path: bool, folder: bool, syntax: Syntax) -> Result<u32, Error> {
        let globs = Glob::read(text, syntax)?;
        let number = self.folders.len() as u32;
        self.folders.push(folder);
        self.icase = syntax.icase;
        for mut glob in globs {
            let mut path = path;
            // Any folder will do for a name.
            let slash = |token: &Token| matches!(token, Token::Bytes(b) if b.contains(&b'/'));
            if path && glob.tokens.first() == Some(&Token::Folders) {
                let rest = &glob.tokens[1..];
                let far = |token: &Token| matches!(token, Token::Folders | Token::Star(true) | Token::One(true));
                if !rest.is_empty() && !rest.iter().any(|token| slash(token) || far(token) || matches!(token, Token::Set(..))) {
                    glob.tokens.remove(0);
                    path = false;
                }
            }
            // A set can take a slash, and then this is about more than the name.
            let slash = |token: &Token| match token {
                Token::Set(negate, runs) => runs.iter().any(|r| (r.0..=r.1).contains(&'/')) != *negate,
                _ => false,
            };
            if !path && glob.tokens.iter().any(slash) {
                glob.tokens.insert(0, Token::Folders);
                path = true;
            }
            if !path {
                if let Some(name) = glob.literal() {
                    self.names.entry(name.to_vec()).or_default().push(number);
                    continue;
                }
                if let [Token::Star(_), Token::Bytes(bytes)] = &glob.tokens[..] {
                    if bytes.first() == Some(&b'.') && !bytes[1..].contains(&b'.') {
                        self.endings.entry(bytes.clone()).or_default().push(number);
                        continue;
                    }
                }
            }
            self.rest.push(Rule { glob, path, number });
        }
        Ok(number)
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    /// The number of the last glob that matches PATH, whose last part starts at NAME.
    pub fn last(&self, path: &[u8], name: usize, folder: bool) -> Option<u32> {
        if self.is_empty() {
            return None;
        }
        if self.icase {
            let (start, end) = (small(&path[..name]), small(&path[name..]));
            return self.find(&[&start[..], &end].concat(), start.len(), folder);
        }
        self.find(path, name, folder)
    }

    fn find(&self, path: &[u8], at: usize, folder: bool) -> Option<u32> {
        let name = &path[at..];
        let fits = |number: &&u32| folder || !self.folders[**number as usize];
        let latest = |found: Option<&Vec<u32>>| found?.iter().rev().find(fits).copied();
        let mut best = match self.names.is_empty() {
            true => None,
            false => latest(self.names.get(name)),
        };
        if !self.endings.is_empty() {
            if let Some(dot) = name.iter().rposition(|&b| b == b'.') {
                best = best.max(latest(self.endings.get(&name[dot..])));
            }
        }
        for rule in self.rest.iter().rev() {
            if best.is_some_and(|best| rule.number <= best) {
                break;
            }
            let text = if rule.path { path } else { name };
            if fits(&&rule.number) && rule.glob.matches_small(text) {
                return Some(rule.number);
            }
        }
        best
    }
}

#[test]
fn globs_match_as_gitignore_says() {
    let separate = Syntax {
        separate: true,
        ..Default::default()
    };
    let is = |glob: &str, text: &str| {
        let globs = Glob::read(glob, separate).unwrap();
        globs.iter().any(|glob| glob.matches(text.as_bytes()))
    };
    for (glob, yes, no) in [
        ("a*b", "axxb ab", "axxbc a/b"),
        ("*a*b*c", "xaxbxc abc", "acb"),
        ("**/foo", "foo a/foo a/b/foo", "xfoo a/xfoo"),
        ("a/**/b", "a/b a/x/b a/x/y/b", "ab a/xb"),
        ("a/**", "a/x a/x/y", "a b/a"),
        ("**/a*c/*d", "abc/d x/ac/dd", "ac/x/d"),
        ("?[a-c]", "xa zb", "a xd /a éb"),
        // As in the original, what is not in the set can be a slash.
        ("[!a]b", "xb /b", "ab"),
        ("{a,bc,}e", "ae bce", "be e"),
        ("a}b", "ab", "a}b"),
        (r"\*\{", "*{", "x{"),
        ("[]]x", "]x", "x"),
    ] {
        for text in yes.split(' ') {
            assert!(is(glob, text), "{glob} {text}");
        }
        for text in no.split(' ') {
            assert!(!is(glob, text), "{glob} {text}");
        }
    }
}
