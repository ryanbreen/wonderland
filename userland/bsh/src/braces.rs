//! Brace expansion, as bash(1) describes it. It comes before all other expansions, and only braces
//! that somebody typed without quotes take part.
use crate::{
    text::Bytes,
    words::{Part, Word},
};

/// Braces inside this many others are ordinary text.
const MOST_LEVELS: usize = 256;
/// The most words that one can make. No system takes as many arguments, and a word that would make
/// more stays as it is.
const MOST_WORDS: usize = 1 << 20;

/// A byte without quotes, or a part that braces cannot reach into.
enum Item<'a> {
    Byte(u8),
    Part(&'a Part),
}

struct TooMany;
type Made = Result<Vec<Word>, TooMany>;

/// The words that the braces of a word make, unless it has none.
pub fn expand(word: &Word) -> Option<Vec<Word>> {
    let opens = |part: &Part| matches!(part, Part::Text(text, false) if text.contains(&b'{'));
    if !word.parts.iter().any(opens) {
        return None;
    }
    let mut items = Vec::new();
    for part in &word.parts {
        match part {
            Part::Text(text, false) => items.extend(text.iter().copied().map(Item::Byte)),
            part => items.push(Item::Part(part)),
        }
    }
    let mut made = words(&items, 0).ok()?;
    for own in &mut made {
        own.quoted = word.quoted;
        own.find_home();
    }
    Some(made)
}

/// The first brace changes the slowest.
fn words(items: &[Item], depth: usize) -> Made {
    let mut made = vec![Word::default()];
    let mut i = 0;
    while let Some(item) = items.get(i) {
        let choices = match item {
            Item::Byte(b'{') if depth < MOST_LEVELS => choices(&items[i + 1..], depth)?,
            _ => None,
        };
        if let Some((choices, len)) = choices {
            if made.len().saturating_mul(choices.len()) > MOST_WORDS {
                return Err(TooMany);
            }
            let joined = made
                .iter()
                .flat_map(|word| choices.iter().map(|own| word.joined(own)));
            made = joined.collect();
            i += len + 1;
            continue;
        }
        for word in &mut made {
            match item {
                Item::Byte(b) => word.add(&[*b], false),
                Item::Part(part) => word.parts.push((*part).clone()),
            }
        }
        i += 1;
    }
    Ok(made)
}

/// What stands between a brace and its end, and how many items that takes with the end.
fn choices(items: &[Item], depth: usize) -> Result<Option<(Vec<Word>, usize)>, TooMany> {
    let mut open = 0;
    let mut starts = vec![0];
    let mut end = None;
    for (i, item) in items.iter().enumerate() {
        match item {
            Item::Byte(b'{') => open += 1,
            Item::Byte(b'}') if open > 0 => open -= 1,
            Item::Byte(b'}') => {
                end = Some(i);
                break;
            }
            Item::Byte(b',') if open == 0 => starts.push(i + 1),
            _ => {}
        }
    }
    let Some(end) = end else {
        return Ok(None);
    };
    if let Some(list) = sequence(&items[..end])? {
        return Ok(Some((list, end + 1)));
    }
    if starts.len() == 1 {
        return Ok(None);
    }
    let mut made = Vec::new();
    let ends = starts[1..].iter().map(|start| start - 1).chain([end]);
    for (&start, end) in starts.iter().zip(ends) {
        made.extend(words(&items[start..end], depth + 1)?);
        if made.len() > MOST_WORDS {
            return Err(TooMany);
        }
    }
    Ok(Some((made, end + 1)))
}

/// The words of `1..5`, of `a..e`, or of either with a step.
fn sequence(items: &[Item]) -> Result<Option<Vec<Word>>, TooMany> {
    let byte = |item: &Item| match item {
        Item::Byte(b) => Some(*b),
        Item::Part(_) => None,
    };
    let text: Option<Bytes> = items.iter().map(byte).collect();
    let Some(text) = text.and_then(|text| String::from_utf8(text).ok()) else {
        return Ok(None);
    };
    let parts: Vec<_> = text.split("..").collect();
    let (first, last, step) = match parts[..] {
        [first, last] => (first, last, Some(1_i64)),
        [first, last, step] => (first, last, step.parse().ok()),
        _ => return Ok(None),
    };
    let letter = |text: &str| match text.as_bytes() {
        [b] if b.is_ascii_alphabetic() => Some(i64::from(*b)),
        _ => None,
    };
    let number = |text: &str| text.parse::<i64>().ok();
    let (letters, ends) = match (letter(first), letter(last)) {
        (Some(a), Some(b)) => (true, (Some(a), Some(b))),
        _ => (false, (number(first), number(last))),
    };
    let (Some(step), (Some(from), Some(to))) = (step, ends) else {
        return Ok(None);
    };
    // The sign of a step says nothing, and none is a step of one.
    let step = step.unsigned_abs().max(1);
    let count = from.abs_diff(to) / step;
    if count >= MOST_WORDS as u64 {
        return Err(TooMany);
    }
    let padded = |text: &str| {
        let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
        digits.len() > 1 && digits.starts_with('0')
    };
    let width = match padded(first) || padded(last) {
        true => first.len().max(last.len()),
        false => 0,
    };
    let list = (0..=count).map(|i| {
        let far = i128::from(i) * i128::from(step);
        let n = i128::from(from) + if from <= to { far } else { -far };
        let text = match letters {
            true => vec![n as u8],
            false => format!("{n:0width$}").into(),
        };
        let mut word = Word::default();
        word.add(&text, false);
        word
    });
    Ok(Some(list.collect()))
}
