use bu_bytes::{Charset, Unit};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// Match one shell pattern. The caller selects the basename or whole path
/// and decides whether to include dotfiles. Only the last star needs a
/// backtracking point, since it can absorb any earlier star's expansion.
pub fn matches(pattern: impl AsRef<OsStr>, name: impl AsRef<OsStr>) -> bool {
    matches_with_case(pattern, name, false)
}

/// Match the full operand or any suffix starting after a slash.
pub fn matches_path_suffix(pattern: &OsStr, path: &std::path::Path) -> bool {
    let text = path.as_os_str().as_bytes();
    matches(pattern, path)
        || text
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'/' && matches_bytes(pattern.as_bytes(), &text[i + 1..], false))
}

/// Fold literal comparisons only. Character classes inspect the original name.
pub fn matches_with_case(pattern: impl AsRef<OsStr>, name: impl AsRef<OsStr>, fold: bool) -> bool {
    matches_bytes(pattern.as_ref().as_bytes(), name.as_ref().as_bytes(), fold)
}

/// The characters are those of the locale.
pub fn matches_bytes(pattern: &[u8], name: &[u8], fold: bool) -> bool {
    matches_in(Charset::of_locale(), pattern, name, fold)
}

/// The same where the caller of the program must not choose the characters. In
/// UTF-8, a name or a pattern that is malformed or that does not match is
/// compared once more by bytes, as the GNU commands do: `??` also finds a name
/// of one accented letter.
pub fn matches_in(charset: Charset, pattern: &[u8], name: &[u8], fold: bool) -> bool {
    let valid = |text| str::from_utf8(text).is_ok();
    let whole = charset == Charset::Utf8 && valid(pattern) && valid(name);
    whole && find(pattern, name, fold, false, Charset::Utf8)
        // Where the name is of ASCII alone, the bytes say nothing new.
        || !(whole && name.is_ascii()) && find(pattern, name, fold, false, Charset::Bytes)
}

/// Match a whole path whose components count: neither one star nor a question
/// mark matches a slash, but two stars do, and so does a set.
pub fn matches_components(pattern: &[u8], name: &[u8], fold: bool) -> bool {
    find(pattern, name, fold, true, Charset::of_locale())
}

/// One star needs no more than the place of the last one. Two stars need a
/// place of their own, to go back to when the last single star gets to a slash.
fn find(pattern: &[u8], name: &[u8], fold: bool, parts: bool, charset: Charset) -> bool {
    let (mut p, mut s) = (pattern, name);
    let mut star = None;
    let mut wide = None;
    while let Some(c) = charset.units(s).next() {
        let slash = parts && c == Unit::Scalar('/');
        if let Some(rest) = p.strip_prefix(b"**").filter(|_| parts) {
            (star, wide) = (None, Some((rest, s)));
            p = rest;
        } else if let Some(rest) = p.strip_prefix(b"*") {
            star = Some((rest, s));
            p = rest;
        } else if let Some(rest) =
            consume(p, c, fold, charset).filter(|_| !slash || !p.starts_with(b"?"))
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
            star = skip(star, !parts);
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
fn symbol(input: &mut &[u8], charset: Charset) -> Option<Unit> {
    let (&mark @ (b'.' | b'='), mut rest) = input.split_first()? else {
        return None;
    };
    let unit = take(&mut rest, charset)?;
    *input = rest.strip_prefix(&[mark, b']'])?;
    Some(unit)
}

fn consume(pattern: &[u8], c: Unit, fold: bool, charset: Charset) -> Option<&[u8]> {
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
            if lo == Unit::Scalar('[') {
                if let Some(unit) = symbol(&mut rest, charset) {
                    lo = unit;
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
                    hi = symbol(&mut rest, charset).unwrap_or(hi);
                }
                hit |= (key(lo)..=key(hi)).contains(&key(c));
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
