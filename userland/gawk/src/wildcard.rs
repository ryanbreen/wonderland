//! The function of the module fnmatch: whether a text fits a pattern for file names, as
//! fnmatch(3) in the Linux manual describes it.
use bu_bytes::{Charset, Unit};
use bu_regex::{Options, Regex};

pub(super) const PATHNAME: i32 = 1;
pub(super) const NOESCAPE: i32 = 2;
pub(super) const PERIOD: i32 = 4;
pub(super) const LEADING_DIR: i32 = 8;
pub(super) const CASEFOLD: i32 = 16;

enum Token {
    One(Unit),
    Any,
    Many,
    Set(Option<Regex>),
}

/// A pattern, with the flags it was given.
pub(super) struct Wildcard {
    source: Vec<u8>,
    flags: i32,
    charset: Charset,
    /// None if the pattern fits no text.
    tokens: Option<Vec<Token>>,
}

impl Wildcard {
    /// Whether TEXT fits PATTERN, which LAST can be. With BYTES, a character is a byte.
    pub(super) fn matches(
        last: &mut Option<Self>,
        pattern: &[u8],
        text: &[u8],
        flags: i32,
        bytes: bool,
    ) -> bool {
        let valid = |s: &[u8]| std::str::from_utf8(s).is_ok();
        let charset = if bytes || !valid(pattern) || !valid(text) {
            Charset::Bytes
        } else {
            Charset::Utf8
        };
        let same = |w: &&mut Self| w.source == pattern && w.flags == flags && w.charset == charset;
        if last.as_mut().filter(same).is_none() {
            *last = Some(Self {
                source: pattern.to_vec(),
                flags,
                charset,
                tokens: tokens(pattern, flags, charset),
            });
        }
        let tokens = last.as_ref().and_then(|w| w.tokens.as_ref());
        tokens.is_some_and(|tokens| fits(tokens, text, flags, charset))
    }
}

fn fits(tokens: &[Token], text: &[u8], flags: i32, charset: Charset) -> bool {
    let on = |flag: i32| flags & flag != 0;
    let text: Vec<_> = charset.units(text).collect();
    let slash = Unit::Scalar('/');
    let is_slash = |unit: Unit| on(PATHNAME) && unit == slash;
    // A period at the start, which only a period in the pattern fits.
    let hidden = |at: usize| {
        let start = at == 0 || is_slash(text[at - 1]);
        on(PERIOD) && start && text[at] == Unit::Scalar('.')
    };
    let takes = |token: &Token, at: usize| {
        let unit = text[at];
        match token {
            Token::One(c) if on(CASEFOLD) => folded(*c) == folded(unit),
            Token::One(c) => *c == unit,
            _ if is_slash(unit) || hidden(at) => false,
            Token::Set(set) => {
                let mut one = bu_bytes::ByteString::default();
                one.push_unit(if on(CASEFOLD) { folded(unit) } else { unit });
                set.as_ref()
                    .is_some_and(|set| set.is_match_bytes(&one).unwrap_or(false))
            }
            Token::Any | Token::Many => true,
        }
    };
    let (mut at, mut next) = (0, 0);
    // Where to go on after the last star has taken one character more.
    let mut star = None;
    loop {
        let fine = match (tokens.get(next), text.get(at)) {
            (None, None) => return true,
            (None, Some(unit)) if on(LEADING_DIR) && *unit == slash => return true,
            (None, Some(_)) => false,
            (Some(Token::Many), rest) => {
                if rest.is_some() && hidden(at) {
                    return false;
                }
                star = Some((next + 1, at));
                next += 1;
                continue;
            }
            (Some(_), None) => return false,
            (Some(token), Some(_)) => takes(token, at),
        };
        if fine {
            next += 1;
            at += 1;
            continue;
        }
        match &mut star {
            Some((behind, from)) if !is_slash(text[*from]) => {
                *from += 1;
                (next, at) = (*behind, *from);
            }
            _ => return false,
        }
    }
}

fn folded(unit: Unit) -> Unit {
    match unit {
        Unit::Scalar(c) => Unit::Scalar(c.to_lowercase().next().unwrap_or(c)),
        Unit::Invalid(b) => Unit::Invalid(b.to_ascii_lowercase()),
    }
}

/// The parts of PATTERN. None if it ends in a backslash that quotes nothing.
fn tokens(pattern: &[u8], flags: i32, charset: Charset) -> Option<Vec<Token>> {
    let mut chars = Vec::new();
    let mut quoted = false;
    for unit in charset.units(pattern) {
        let is_backslash = unit == Unit::Scalar('\\');
        if is_backslash && flags & NOESCAPE != 0 {
            chars.push((unit, true));
        } else if is_backslash && !quoted {
            quoted = true;
        } else {
            chars.push((unit, std::mem::take(&mut quoted)));
        }
    }
    if quoted {
        return None;
    }
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(&(unit, quoted)) = chars.get(i) {
        let mut width = 1;
        found.push(match unit {
            Unit::Scalar('?') if !quoted => Token::Any,
            Unit::Scalar('*') if !quoted => Token::Many,
            Unit::Scalar('[') if !quoted => match closing(&chars[i..]) {
                Some(end) => {
                    width = end + 1;
                    Token::Set(set(&chars[i..=i + end], flags, charset))
                }
                None => Token::One(unit),
            },
            unit => Token::One(unit),
        });
        i += width;
    }
    Some(found)
}

/// Where the bracket ends that CHARS start with.
fn closing(chars: &[(Unit, bool)]) -> Option<usize> {
    let is = |i: usize, c: char| chars.get(i) == Some(&(Unit::Scalar(c), false));
    let mut i = 1 + usize::from(is(1, '!') || is(1, '^'));
    let first = i;
    while i < chars.len() {
        if is(i, ']') && i > first {
            return Some(i);
        }
        let kind = [':', '.', '='].into_iter().find(|c| is(i + 1, *c));
        let name = kind.filter(|_| is(i, '['));
        let end = name.and_then(|c| (i + 2..chars.len()).find(|&j| is(j, c) && is(j + 1, ']')));
        i = end.map_or(i + 1, |end| end + 2);
    }
    None
}

/// The bracket CHARS as one of a regular expression, whose ranges and classes are the same. None
/// if that is none, which no character fits.
fn set(chars: &[(Unit, bool)], flags: i32, charset: Charset) -> Option<Regex> {
    let mut text = bu_bytes::ByteString::default();
    let mut chars = chars.iter().peekable();
    text.extend_from_slice(b"^[");
    chars.next();
    if chars
        .next_if(|c| matches!(c, (Unit::Scalar('!' | '^'), false)))
        .is_some()
    {
        text.push(b'^');
    }
    let mut class = false;
    let mut last = None;
    for &(unit, quoted) in chars {
        class = match (last, unit) {
            (Some(Unit::Scalar('[')), Unit::Scalar(':')) => true,
            (Some(Unit::Scalar(':')), Unit::Scalar(']')) => false,
            _ => class,
        };
        last = Some(unit).filter(|_| !quoted);
        let folds = flags & CASEFOLD != 0 && !class;
        let unit = if folds { folded(unit) } else { unit };
        if quoted {
            text.extend_from_slice(b"[.");
            text.push_unit(unit);
            text.extend_from_slice(b".]");
        } else {
            text.push_unit(unit);
        }
    }
    text.push(b'$');
    let options = Options {
        charset,
        places: bu_nls::own_places,
        empty_ranges: true,
        ..Options::default()
    };
    Regex::new_bytes(&text, options).ok()
}
