//! Brace expansion, as bash(1) describes it. The parser finds the braces, and
//! each command that runs makes the words.
use crate::{
    ast::{Brace, Bytes, Name, Param, Part, Word},
    parser::{mark_tildes, name_byte, push},
};

/// Braces inside this many others are ordinary text.
const MOST_LEVELS: usize = 256;

/// A range of this many steps or more is ordinary text.
const MOST_STEPS: u64 = i32::MAX as u64 - 2;

/// A byte of literal text, or a part that braces cannot reach into.
enum Piece {
    Byte(u8),
    Part(Part),
}

/// Where a brace closes, and where the commas between its alternatives are.
#[derive(Default)]
struct Pair {
    end: usize,
    commas: Vec<usize>,
}

/// Whether a part makes several words.
pub fn has_any(parts: &[Part]) -> bool {
    let opens = |part: &Part| matches!(part, Part::Lit(text) if text.contains(&b'{'));
    parts.iter().any(opens) && {
        let bytes = |part: &Part| match part {
            Part::Lit(text) => text.iter().copied().map(Piece::Byte).collect(),
            _ => vec![Piece::Part(Part::Lit(Vec::new()))],
        };
        let pieces = parts.iter().flat_map(bytes).collect();
        build(pieces).iter().any(|p| matches!(p, Part::Brace(_)))
    }
}

/// Turn the braces in the literal text of a word into parts.
pub fn parse(parts: Vec<Part>) -> Vec<Part> {
    if !parts
        .iter()
        .any(|part| matches!(part, Part::Lit(text) if text.contains(&b'{')))
    {
        return parts;
    }
    let mut pieces = Vec::new();
    for part in parts {
        match part {
            Part::Lit(text) => pieces.extend(text.into_iter().map(Piece::Byte)),
            part => pieces.push(Piece::Part(part)),
        }
    }
    build(pieces)
}

fn build(pieces: Vec<Piece>) -> Vec<Part> {
    let mut pairs: Vec<Option<Pair>> = Vec::new();
    pairs.resize_with(pieces.len(), || None);
    let mut open: Vec<(usize, Vec<usize>)> = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Byte(b'{') => open.push((i, Vec::new())),
            Piece::Byte(b',') => {
                if let Some((_, commas)) = open.last_mut() {
                    commas.push(i);
                }
            }
            Piece::Byte(b'}') => {
                if let Some((start, commas)) = open.pop() {
                    pairs[start] = Some(Pair { end: i, commas });
                }
            }
            _ => {}
        }
    }
    let mut pieces: Vec<_> = pieces.into_iter().map(Some).collect();
    let end = pieces.len();
    range(&mut pieces, &pairs, 0, end, 0)
}

fn range(
    pieces: &mut [Option<Piece>],
    pairs: &[Option<Pair>],
    mut start: usize,
    end: usize,
    depth: usize,
) -> Vec<Part> {
    let mut parts = Vec::new();
    while start < end {
        if let Some(pair) = pairs[start].as_ref().filter(|_| depth < MOST_LEVELS) {
            if let Some(brace) = sequence(&pieces[start + 1..pair.end]) {
                parts.push(Part::Brace(brace.into()));
                start = pair.end + 1;
                continue;
            }
            if !pair.commas.is_empty() {
                let mut list = Vec::new();
                let mut from = start + 1;
                for &to in pair.commas.iter().chain([&pair.end]) {
                    list.push(range(pieces, pairs, from, to, depth + 1));
                    from = to + 1;
                }
                parts.push(Part::Brace(Brace::List(list).into()));
                start = pair.end + 1;
                continue;
            }
        }
        match pieces[start].take() {
            Some(Piece::Byte(b)) => push(&mut parts, b),
            Some(Piece::Part(part)) => parts.push(part),
            None => {}
        }
        start += 1;
    }
    parts
}

/// Read `1..5`, `a..e`, or either with a step.
fn sequence(pieces: &[Option<Piece>]) -> Option<Brace> {
    let mut text = Vec::new();
    for piece in pieces {
        match piece {
            Some(Piece::Byte(b)) => text.push(*b),
            _ => return None,
        }
    }
    let source = [b"{", &text[..], b"}"].concat();
    let text = String::from_utf8(text).ok()?;
    let mut ends = text.split("..");
    let (first, last, step) = (ends.next()?, ends.next()?, ends.next());
    if ends.next().is_some() {
        return None;
    }
    let step = match step {
        Some(step) => number(step)?.saturating_abs().max(1),
        None => 1,
    };
    if let ([a], [b]) = (first.as_bytes(), last.as_bytes()) {
        if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() {
            return Some(Brace::Letters {
                first: *a,
                last: *b,
                step,
                source,
            });
        }
    }
    let padded = |text: &str| {
        let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
        digits.len() > 1 && digits.starts_with('0')
    };
    let width = if padded(first) || padded(last) {
        first.len().max(last.len())
    } else {
        0
    };
    let (first, last) = (number(first)?, number(last)?);
    if first.abs_diff(last) / step.unsigned_abs() >= MOST_STEPS {
        return None;
    }
    Some(Brace::Numbers {
        first,
        last,
        step,
        width,
        source,
    })
}

fn number(text: &str) -> Option<i64> {
    text.parse().ok()
}

/// The numbers from one end to the other.
fn steps(first: i64, last: i64, step: i64) -> impl Iterator<Item = i64> {
    let mut next = Some(first);
    std::iter::from_fn(move || {
        let now = next?;
        let after = if first <= last {
            now.checked_add(step).filter(|&n| n <= last)
        } else {
            now.checked_sub(step).filter(|&n| n >= last)
        };
        next = after;
        Some(now)
    })
}

/// Call `each` with the text of every step.
fn texts<E>(brace: &Brace, mut each: impl FnMut(Bytes) -> Result<(), E>) -> Result<(), E> {
    match *brace {
        Brace::List(_) => {}
        Brace::Numbers {
            first,
            last,
            step,
            width,
            ..
        } => {
            for n in steps(first, last, step) {
                each(format!("{n:0width$}").into())?;
            }
        }
        Brace::Letters {
            first, last, step, ..
        } => {
            for n in steps(first.into(), last.into(), step) {
                each(vec![n as u8])?;
            }
        }
    }
    Ok(())
}

/// A word that is being made, which borrows its parts or has made them.
#[derive(Clone)]
enum Made<'a> {
    Part(&'a Part),
    Text(Bytes),
    /// A parameter whose name goes on with what a brace expansion gave.
    Longer(Param),
}

/// Give the text after `$name` to the name, since the braces come first.
fn lengthen(made: Vec<Made<'_>>) -> Vec<Made<'_>> {
    let mut joined = Vec::with_capacity(made.len());
    for part in made {
        let text = match &part {
            Made::Part(Part::Lit(text)) | Made::Text(text) => &text[..],
            _ => b"",
        };
        let more = text.iter().take_while(|&&b| name_byte(b)).count();
        let last = match joined.last() {
            Some(Made::Part(Part::Param(param))) => Some(&**param),
            Some(Made::Longer(param)) => Some(param),
            _ => None,
        };
        let last = last.filter(|param| more > 0 && param.bare);
        let Some((param, Name::Var(name))) = last.map(|param| (param, &param.name)) else {
            // Nothing keeps a name from the text after it.
            if !matches!(&part, Made::Part(Part::Lit(text)) | Made::Text(text) if text.is_empty()) {
                joined.push(part);
            }
            continue;
        };
        let longer = Param {
            name: Name::Var([&name[..], &text[..more]].concat()),
            ..param.clone()
        };
        let rest = text[more..].to_vec();
        joined.pop();
        joined.push(Made::Longer(longer));
        if !rest.is_empty() {
            joined.push(Made::Text(rest));
        }
    }
    joined
}

/// Call `each` with every word that the braces of a word make, in order.
pub fn expand<E>(word: &Word, mut each: impl FnMut(&[&Part]) -> Result<(), E>) -> Result<(), E> {
    // The usual loop over numbers needs no list of them all.
    if let [Part::Brace(brace)] = &word.0[..] {
        if !matches!(**brace, Brace::List(_)) {
            return texts(brace, |text| each(&[&Part::Lit(text)]));
        }
    }
    for made in words(&word.0) {
        let made = lengthen(made);
        let text = |made: &Made| match made {
            Made::Part(Part::Lit(text)) | Made::Text(text) => Some(text.clone()),
            Made::Part(_) | Made::Longer(_) => None,
        };
        // The literal text at the start can be a tilde prefix now.
        let start: Vec<_> = made.iter().map_while(text).collect();
        let start = Some(start).filter(|start| start.iter().flatten().next() == Some(&b'~'));
        if let Some(start) = start {
            let mut parts = vec![Part::Lit(start.concat())];
            let rest = made[start.len()..].iter().filter_map(|made| match made {
                Made::Part(part) => Some(*part),
                Made::Text(_) | Made::Longer(_) => None,
            });
            let rest: Vec<_> = rest.collect();
            let slash = matches!(&parts[0], Part::Lit(text) if text.contains(&b'/'));
            if rest.is_empty() || slash {
                mark_tildes(&mut parts, false);
            }
            let only_parts = made[start.len()..]
                .iter()
                .all(|m| matches!(m, Made::Part(_)));
            if only_parts {
                each(&parts.iter().chain(rest).collect::<Vec<_>>())?;
                continue;
            }
        }
        let own: Vec<_> = made
            .into_iter()
            .map(|made| match made {
                Made::Part(part) => (Some(part), None),
                Made::Text(text) => (None, Some(Part::Lit(text))),
                Made::Longer(param) => (None, Some(Part::Param(Box::new(param)))),
            })
            .collect();
        let parts: Vec<&Part> = own
            .iter()
            .filter_map(|(part, text)| part.or(text.as_ref()))
            .collect();
        each(&parts)?;
    }
    Ok(())
}

/// The words of some parts. The first brace changes the slowest.
fn words(parts: &[Part]) -> Vec<Vec<Made<'_>>> {
    let mut words = vec![Vec::new()];
    for part in parts {
        let Part::Brace(brace) = part else {
            words.iter_mut().for_each(|w| w.push(Made::Part(part)));
            continue;
        };
        let mut choices = Vec::new();
        if let Brace::List(list) = &**brace {
            choices.extend(list.iter().flat_map(|parts| self::words(parts)));
        } else {
            let _ = texts(brace, |text| {
                choices.push(vec![Made::Text(text)]);
                Ok::<_, ()>(())
            });
        }
        let mut next = Vec::with_capacity(words.len() * choices.len());
        for word in &words {
            for choice in &choices {
                next.push([&word[..], choice].concat());
            }
        }
        words = next;
    }
    words
}
