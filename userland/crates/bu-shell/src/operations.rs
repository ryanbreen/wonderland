//! What the parameter expansions of bash(1) do to a value.
use crate::{
    ast::{Bytes, Place},
    pattern::Pattern,
    variables::Letters,
};
use bu_bytes::{Charset, Unit};

fn put(out: &mut Bytes, c: impl Iterator<Item = char>, old: char) {
    let mut c = c;
    // A character whose other case is several characters stays as it is.
    let new = match (c.next(), c.next()) {
        (Some(new), None) => new,
        _ => old,
    };
    out.extend(new.encode_utf8(&mut [0; 4]).as_bytes());
}

fn upper(out: &mut Bytes, c: char) {
    put(out, c.to_uppercase(), c);
}
fn lower(out: &mut Bytes, c: char) {
    put(out, c.to_lowercase(), c);
}

/// A value in the letters of `declare -l`, `-u`, or `-c`.
pub fn with_letters(text: &[u8], letters: Letters, charset: Charset) -> Bytes {
    let mut out = Vec::with_capacity(text.len());
    for (i, unit) in charset.unit_indices(text) {
        match (unit, letters) {
            (Unit::Invalid(b), _) => out.push(b),
            (Unit::Scalar(c), Letters::Upper) => upper(&mut out, c),
            (Unit::Scalar(c), Letters::Capital) if i == 0 => upper(&mut out, c),
            (Unit::Scalar(c), _) => lower(&mut out, c),
        }
    }
    out
}

/// `${name^pattern}` and the others. A letter that the pattern does not match
/// stays, and no pattern matches them all.
pub fn change_case(
    text: &[u8],
    letter: u8,
    all: bool,
    pattern: Option<&Pattern>,
    charset: Charset,
) -> Bytes {
    let mut out = Vec::with_capacity(text.len());
    for (i, unit) in charset.unit_indices(text) {
        let own = &text[i..i + unit.width()];
        let changes = (all || i == 0) && pattern.is_none_or(|pattern| pattern.matches(own));
        let Some(c) = unit.scalar().filter(|_| changes) else {
            out.extend(own);
            continue;
        };
        match letter {
            b'^' => upper(&mut out, c),
            b',' => lower(&mut out, c),
            _ if c.is_uppercase() => lower(&mut out, c),
            _ => upper(&mut out, c),
        }
    }
    out
}

/// Replace what a pattern matches. The replacement is in pieces, and what was
/// matched goes between them.
pub fn replace(
    text: &[u8],
    place: Place,
    pattern: &Pattern,
    pieces: &[Bytes],
    charset: Charset,
) -> Bytes {
    let mut out = Vec::with_capacity(text.len());
    let write = |out: &mut Bytes, matched: &[u8]| {
        for (i, piece) in pieces.iter().enumerate() {
            if i > 0 {
                out.extend(matched);
            }
            out.extend(piece);
        }
    };
    match place {
        // At an end, a pattern without text matches nothing at all.
        Place::Start if pattern.is_empty() => {
            write(&mut out, b"");
            out.extend(text);
        }
        Place::End if pattern.is_empty() => {
            out.extend(text);
            write(&mut out, b"");
        }
        Place::Start | Place::End => match pattern.replaced(text, place == Place::End) {
            Some(part) => {
                out.extend(&text[..part.start]);
                write(&mut out, &text[part.clone()]);
                out.extend(&text[part.end..]);
            }
            None => return text.to_vec(),
        },
        Place::First | Place::Every => {
            let mut done = 0;
            // The original finds only these patterns in an empty text.
            if text.is_empty() && pattern.is_repeated() && pattern.prefix(text).is_some() {
                write(&mut out, b"");
            }
            // What is left of a text can be valid when the whole is not.
            let mixed_end = pattern.mixed_end(text);
            let is_mixed = |done| {
                let inside = text.get(done).is_some_and(|byte| byte & 0xc0 == 0x80);
                done < mixed_end || mixed_end > 0 && inside
            };
            let mut search = pattern.search(text);
            while let Some((start, end)) = search.next(done, is_mixed(done)) {
                out.extend(&text[done..start]);
                write(&mut out, &text[start..end]);
                done = end;
                if place == Place::First || done == text.len() {
                    break;
                }
                if start == end {
                    // Look for more after the next character.
                    done += charset.first(&text[end..]);
                    out.extend(&text[end..done]);
                }
            }
            out.extend(&text[done..]);
        }
    }
    out
}

/// The bounds of `${name:offset:length}` in a list or text of a size. A
/// negative length counts from the end, and one that is too small is an error.
pub fn bounds(size: usize, offset: i64, length: Option<i64>) -> Result<(usize, usize), i64> {
    let size = size as i64;
    let start = if offset < 0 { offset + size } else { offset };
    if start < 0 || start > size {
        return Ok((0, 0));
    }
    let end = match length {
        None => size,
        Some(length) if length < 0 => {
            let end = size + length;
            if end < start {
                return Err(length);
            }
            end
        }
        Some(length) => start.saturating_add(length).min(size),
    };
    Ok((start as usize, end as usize))
}

/// The number of characters.
pub fn count(text: &[u8], charset: Charset) -> usize {
    if charset == Charset::Bytes {
        return text.len();
    }
    match std::str::from_utf8(text) {
        Ok(text) => text.chars().count(),
        Err(_) => charset.units(text).count(),
    }
}

/// Part of a value, counted in characters.
pub fn slice(
    text: &[u8],
    offset: i64,
    length: Option<i64>,
    charset: Charset,
) -> Result<Bytes, i64> {
    let ascii = charset == Charset::Bytes || text.is_ascii();
    let size = if ascii {
        text.len()
    } else {
        count(text, charset)
    };
    let (start, end) = bounds(size, offset, length)?;
    if ascii {
        return Ok(text[start..end].to_vec());
    }
    let units = charset.unit_indices(text).skip(start).take(end - start);
    let bytes = units.map(|(i, unit)| (i, i + unit.width()));
    let whole = bytes.reduce(|(first, _), (_, last)| (first, last));
    Ok(whole.map_or(Vec::new(), |(first, last)| text[first..last].to_vec()))
}
