use bu_bytes::{Charset, Unit};
use bu_locale::places::{OfLocale, Places};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// Match one shell pattern. The caller selects the basename or whole path
/// and decides whether to include dotfiles. Only the last star needs a
/// backtracking point, since it can absorb any earlier star's expansion.
pub fn matches(pattern: impl AsRef<OsStr>, name: impl AsRef<OsStr>) -> bool {
    matches_bytes(pattern.as_ref().as_bytes(), name.as_ref().as_bytes(), false)
}

/// Match the full operand or any suffix starting after a slash.
pub fn matches_path_suffix(pattern: &[u8], path: &[u8], places: OfLocale) -> bool {
    let slashes = path.iter().enumerate().filter(|(_, &b)| b == b'/');
    let mut starts = std::iter::once(0).chain(slashes.map(|(i, _)| i + 1));
    starts.any(|start| matches_in_locale(pattern, &path[start..], false, places))
}

/// The characters are those of the locale. `fold` is for literals and ranges.
/// Classes look at the name as it is.
pub fn matches_bytes(pattern: &[u8], name: &[u8], fold: bool) -> bool {
    matches_in(Charset::of_locale(), pattern, name, fold)
}

/// The same, where a range such as `[a-z]` goes by the places in the locale too.
pub fn matches_in_locale(pattern: &[u8], name: &[u8], fold: bool, places: OfLocale) -> bool {
    matches_with(Charset::of_locale(), pattern, name, fold, places)
}

/// The same where the caller of the program must not choose the characters. In
/// UTF-8, a name or a pattern that is malformed or that does not match is
/// compared once more by bytes, as the GNU commands do: `??` also finds a name
/// of one accented letter.
pub fn matches_in(charset: Charset, pattern: &[u8], name: &[u8], fold: bool) -> bool {
    matches_with(charset, pattern, name, fold, || None)
}

fn matches_with(charset: Charset, pattern: &[u8], name: &[u8], fold: bool, places: OfLocale) -> bool {
    let valid = |text| str::from_utf8(text).is_ok();
    let whole = charset == Charset::Utf8 && valid(pattern) && valid(name);
    whole && find(pattern, name, fold, false, Charset::Utf8, places)
        // Where the name is of ASCII alone, the bytes say nothing new.
        || !(whole && name.is_ascii()) && find(pattern, name, fold, false, Charset::Bytes, places)
}

/// Match a whole path whose components count: neither one star nor a question
/// mark matches a slash, but two stars do, and so does a set.
pub fn matches_components(pattern: &[u8], name: &[u8], fold: bool) -> bool {
    find(pattern, name, fold, true, Charset::of_locale(), || None)
}

/// One star needs no more than the place of the last one. Two stars need a
/// place of their own, to go back to when the last single star gets to a slash.
fn find(
    pattern: &[u8],
    name: &[u8],
    fold: bool,
    parts: bool,
    charset: Charset,
    places: OfLocale,
) -> bool {
    let (mut p, mut s) = (pattern, name);
    let mut star = None;
    let mut wide = None;
    // After a star and a byte that stands for itself, only the places of that byte count.
    let ahead = |rest: &[u8], from| match rest.first() {
        Some(&byte) if byte.is_ascii() && !fold && !parts && !b"*?[\\".contains(&byte) => {
            bu_bytes::find_byte(from, byte).map(|at| &from[at..])
        }
        _ => Some(from),
    };
    while let Some(c) = charset.units(s).next() {
        let slash = parts && c == Unit::Scalar('/');
        if let Some(rest) = p.strip_prefix(b"**").filter(|_| parts) {
            (star, wide) = (None, Some((rest, s)));
            p = rest;
        } else if let Some(rest) = p.strip_prefix(b"*") {
            if rest.is_empty() && !parts {
                return true;
            }
            let Some(from) = ahead(rest, s) else {
                return false;
            };
            star = Some((rest, from));
            (p, s) = (rest, from);
        } else if let Some(rest) =
            consume(p, c, fold, charset, places).filter(|_| !slash || !p.starts_with(b"?"))
        {
            p = rest;
            s = &s[c.width()..];
        } else {
            // Let a star take one more. A single one stops at a slash.
            let skip = |place: Option<_>, slashes: bool| {
                let (rest, from): (_, &[u8]) = place?;
                let next = charset.units(from).next()?;
                let ends = !slashes && next == Unit::Scalar('/');
                (!ends).then(|| (rest, &from[next.width()..]))
            };
            star = skip(star, !parts).and_then(|(rest, from)| Some((rest, ahead(rest, from)?)));
            let next = star.or_else(|| {
                wide = skip(wide, true);
                wide
            });
            let Some(next) = next else {
                return false;
            };
            (p, s) = next;
        }
    }
    p.iter().all(|&b| b == b'*')
}

fn take(input: &mut &[u8], charset: Charset) -> Option<Unit> {
    let unit = charset.units(input).next()?;
    *input = &input[unit.width()..];
    Some(unit)
}

// Commit to a collating symbol or equivalence class only after its closing
// delimiter. Otherwise the opening bracket is a literal member of the set.
fn symbol(input: &mut &[u8], charset: Charset) -> Option<(Unit, bool)> {
    let (&mark @ (b'.' | b'='), mut rest) = input.split_first()? else {
        return None;
    };
    let unit = take(&mut rest, charset)?;
    *input = rest.strip_prefix(&[mark, b']'])?;
    Some((unit, mark == b'='))
}

/// Whether a character is in a range of the locale. One without a place is not, and
/// nothing is in a range that ends at one.
fn is_between(places: &Places, fold: bool, ends: [char; 2], c: char) -> bool {
    let place = |c: char| {
        let small = c.to_lowercase().next().unwrap_or(c);
        places.place(if fold { small } else { c })
    };
    let [first, last] = ends.map(place);
    first.zip(last).zip(place(c)).is_some_and(|((first, last), at)| (first..=last).contains(&at))
}

fn consume(pattern: &[u8], c: Unit, fold: bool, charset: Charset, places: OfLocale) -> Option<&[u8]> {
    let key = |unit: Unit| match unit {
        Unit::Scalar(ch) if fold => ch.to_lowercase().next().unwrap() as u32,
        Unit::Scalar(ch) => ch as u32,
        Unit::Invalid(b) => 0x110000 + u32::from(b),
    };
    if let Some(rest) = pattern.strip_prefix(b"?") {
        return Some(rest);
    }
    if let Some(body) = pattern.strip_prefix(b"[") {
        let negate = matches!(body.first(), Some(b'!' | b'^'));
        let mut rest = &body[usize::from(negate)..];
        let mut first = true;
        let mut hit = false;
        while let Some(mut lo) = take(&mut rest, charset) {
            if lo == Unit::Scalar(']') && !first {
                return (hit != negate).then_some(rest);
            }
            first = false;
            let mut is_class = false;
            if lo == Unit::Scalar('[') {
                if let Some((unit, class)) = symbol(&mut rest, charset) {
                    (lo, is_class) = (unit, class);
                } else if rest.starts_with(b".") {
                    return None;
                } else if let Some(class_body) = rest.strip_prefix(b":") {
                    if let Some(end) = class_body.windows(2).position(|s| s == b":]") {
                        let name = std::str::from_utf8(&class_body[..end]).ok()?;
                        use bu_locale::Class::*;
                        let class = match name {
                            "alnum" => Alnum,
                            "alpha" => Alpha,
                            "blank" => Blank,
                            "cntrl" => Cntrl,
                            "digit" => Digit,
                            "graph" => Graph,
                            "lower" => Lower,
                            "print" => Print,
                            "punct" => Punct,
                            "space" => Space,
                            "upper" => Upper,
                            "xdigit" => Xdigit,
                            _ => {
                                if hit && !negate {
                                    return rest[end + 3..].strip_prefix(b"]");
                                }
                                return None;
                            }
                        };
                        hit |= c.scalar().is_some_and(|ch| class.matches(ch));
                        rest = &class_body[end + 2..];
                        continue;
                    }
                }
            } else if lo == Unit::Scalar('\\') {
                lo = take(&mut rest, charset)?;
            }
            if rest.starts_with(b"-") && !rest.starts_with(b"-]") {
                rest = &rest[1..];
                let mut hi = take(&mut rest, charset)?;
                if hi == Unit::Scalar('[') {
                    hi = symbol(&mut rest, charset).map_or(hi, |(unit, _)| unit);
                }
                let of_locale = if charset == Charset::Utf8 { places() } else { None };
                hit |= match (of_locale.as_deref(), lo, hi, c) {
                    (Some(places), Unit::Scalar(lo), Unit::Scalar(hi), Unit::Scalar(c)) => {
                        is_between(places, fold, [lo, hi], c)
                    }
                    _ => (key(lo)..=key(hi)).contains(&key(c)),
                };
            } else if let (true, Unit::Scalar(lo), Unit::Scalar(c)) = (is_class, lo, c) {
                let of_locale = if charset == Charset::Utf8 { places() } else { None };
                hit |= of_locale.is_some_and(|places| places.is_same(lo, c))
                    || key(Unit::Scalar(lo)) == key(Unit::Scalar(c));
            } else {
                hit |= key(lo) == key(c);
            }
        }
    }
    let mut literal = pattern.strip_prefix(b"\\").unwrap_or(pattern);
    (key(take(&mut literal, charset)?) == key(c)).then_some(literal)
}

// GNU find -name and grep --include.
#[test]
fn the_locale_decides_what_one_character_is() {
    use Charset::{Bytes, Utf8};
    for (charset, pattern, name, expected) in [
        (Utf8, "?", "é", true),
        (Utf8, "??", "é", true),
        (Utf8, "???", "é", false),
        (Utf8, "[!a]?", "é", true),
        (Utf8, "[[:alpha:]]", "é", true),
        (Bytes, "?", "é", false),
        (Bytes, "??", "é", true),
        (Bytes, "[é]", "é", false),
        (Bytes, "[é][é]", "é", true),
        (Bytes, "[[:alpha:]]*", "é", false),
        (Bytes, "*é", "né", true),
    ] {
        let found = matches_in(charset, pattern.as_bytes(), name.as_bytes(), false);
        assert_eq!(found, expected, "{charset:?} {pattern} {name}");
    }
    // A malformed pattern can match a name that is not.
    let odd: [(&[u8], bool); 4] = [(b"[!\xff]", true), (b"[a\xff]", true), (b"*[\xff]", false), (b"\xff", false)];
    for (pattern, expected) in odd {
        assert_eq!(matches_in(Utf8, pattern, b"a", false), expected, "{pattern:?}");
    }
}

// From captures of unzip -W.
#[test]
fn components_keep_single_stars_apart() {
    let names: [&[u8]; 6] = [b"b", b"a/b", b"a/c/b", b"a/", b"/b", b"axb"];
    let cases: [(&[u8], &[usize]); 9] = [
        (b"*b", &[0, 5]),
        (b"**b", &[0, 1, 2, 4, 5]),
        (b"a?b", &[5]),
        (b"a[/]b", &[1]),
        (b"a*", &[5]),
        (b"a/*", &[1, 3]),
        (b"a/**", &[1, 2, 3]),
        (b"*/b", &[1, 4]),
        (b"**/b", &[1, 2, 4]),
    ];
    for (pattern, wanted) in cases {
        let found = names.map(|n| matches_components(pattern, n, false));
        assert_eq!(found, std::array::from_fn(|i| wanted.contains(&i)));
    }
}
