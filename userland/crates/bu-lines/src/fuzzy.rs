//! matchfuzzy() and matchfuzzypos(): the texts that have the characters of another one in their
//! order, the best first. Vim's reference manual, fuzzy-matching, says what counts for a text.
//! How much is our own: the order of the results is measured, and the numbers are not Vim's.
use super::{
    builtin::numbers,
    editing::item,
    texts::DICT,
    value::{still_wanted, Value},
    Editor, Result,
};
use std::{borrow::Cow, io::Write};
use Value::{Number, Text};

/// The longest text to look for, as Vim has it, and how much of a longer one is looked at.
const MOST: usize = 256;
const FAR: usize = 4096;

/// What a character is worth that comes right after the last one, starts the text, a word, a
/// part of a name, or a hump, and has another case.
const NEXT: i64 = 24;
const FIRST: i64 = 20;
const WORD: i64 = 14;
const PART: i64 = 10;
const HUMP: i64 = 20;
const CASE: i64 = -5;
/// What each character in front of the first one costs, up to a limit.
const AHEAD: i64 = -3;
const MOST_AHEAD: i64 = 5;
const NONE: i64 = i64::MIN / 4;

/// What a place in a text is worth by itself.
fn worth(text: &[char], at: usize, wanted: char, humps: bool) -> i64 {
    let here = text[at];
    let case = if here == wanted { 0 } else { CASE };
    let place = match at.checked_sub(1).map(|before| text[before]) {
        None => FIRST,
        Some(before) if before.is_whitespace() => WORD,
        Some('/' | '\\' | '_' | '-' | '.' | ':' | ',') => PART,
        Some(before) if humps && before.is_lowercase() && here.is_uppercase() => HUMP,
        Some(_) => 0,
    };
    place + case
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Where the best places of the characters of a text start in a line, and where they end.
pub(crate) fn first_place(line: &[u8], wanted: &[u8]) -> Option<(usize, usize)> {
    let line = String::from_utf8_lossy(line);
    let text: Vec<char> = line.chars().take(FAR).collect();
    let wanted = String::from_utf8_lossy(wanted);
    let wanted: Vec<char> = wanted
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(MOST)
        .collect();
    let (_, places) = find(&text, &wanted, true)?;
    let bytes = |count: usize| text[..count].iter().map(|c| c.len_utf8()).sum::<usize>();
    Some((bytes(*places.first()?), bytes(*places.last()? + 1)))
}

/// The best places of some characters in a text, and what they are worth.
fn find(text: &[char], wanted: &[char], humps: bool) -> Option<(i64, Vec<usize>)> {
    // Most texts do not have them at all.
    let mut rest = wanted.iter();
    let mut next = rest.next()?;
    let mut all = text.iter().filter(|here| {
        let found = same(**here, *next);
        if found {
            match rest.next() {
                Some(more) => next = more,
                None => next = &'\0',
            }
        }
        found
    });
    all.nth(wanted.len() - 1)?;
    let count = text.len();
    let mut best = vec![NONE; count];
    let mut from = vec![0u32; count * wanted.len()];
    for (nth, &one) in wanted.iter().enumerate() {
        let before = std::mem::replace(&mut best, vec![NONE; count]);
        // The best of those that are not right before this place, as if it were at place 0.
        let (mut far, mut far_at) = (NONE, 0);
        for at in 0..count {
            if at >= 2 && before[at - 2] + at as i64 - 2 > far {
                (far, far_at) = (before[at - 2] + at as i64 - 2, at - 2);
            }
            if !same(text[at], one) {
                continue;
            }
            let own = worth(text, at, one, humps);
            if nth == 0 {
                best[at] = own + AHEAD * (at as i64).min(MOST_AHEAD);
                continue;
            }
            let (mut score, mut last) = (far - at as i64 + 1, far_at);
            if at >= 1 && before[at - 1] + NEXT >= score {
                (score, last) = (before[at - 1] + NEXT, at - 1);
            }
            if score > NONE / 2 {
                best[at] = score + own;
                from[nth * count + at] = last as u32;
            }
        }
    }
    let (mut at, score) = best
        .iter()
        .enumerate()
        .filter(|(_, score)| **score > NONE / 2)
        .fold(None, |old: Option<(usize, i64)>, (at, &score)| match old {
            Some((_, best)) if best >= score => old,
            _ => Some((at, score)),
        })?;
    let mut places = vec![at];
    for nth in (1..wanted.len()).rev() {
        at = from[nth * count + at] as usize;
        places.push(at);
    }
    places.reverse();
    Some((score - (count - wanted.len()) as i64, places))
}

/// The same for all words of a text, which can be anywhere.
fn find_all(text: &[u8], words: &[Vec<char>], humps: bool) -> Option<(i64, Vec<usize>)> {
    // Most texts of a long list do not have the characters, which their bytes say sooner.
    let ascii = |word: &&Vec<char>| word.iter().all(char::is_ascii);
    if text.is_ascii() {
        for word in words.iter().filter(ascii) {
            let mut left = text[..text.len().min(FAR)].iter();
            let mut found = |c: &char| left.any(|b| b.eq_ignore_ascii_case(&(*c as u8)));
            if !word.iter().all(&mut found) {
                return None;
            }
        }
    }
    let text = String::from_utf8_lossy(text);
    let text: Vec<char> = text.chars().take(FAR).collect();
    let (mut score, mut places) = (0, Vec::new());
    for word in words {
        let (own, found) = find(&text, word, humps)?;
        score += own;
        places.extend(found);
    }
    Some((score, places))
}

impl Editor {
    /// The functions of this file.
    pub(crate) fn on_fuzzy(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let whole = match name {
            b"matchfuzzy" => false,
            b"matchfuzzypos" => true,
            _ => return Ok(None),
        };
        let Value::List(list) = &given[0] else {
            return Err(match whole {
                true => "E686: Argument of matchfuzzypos() must be a List",
                false => "E686: Argument of matchfuzzy() must be a List",
            });
        };
        let list = list.items.borrow().clone();
        let wanted = String::from_utf8_lossy(&given[1].text()?).into_owned();
        let none = dict_or_none(given.get(2))?;
        let how = none.unwrap_or(Number(0));
        let key = item(&how, "key").map(|key| key.text()).transpose()?;
        let call = item(&how, "text_cb");
        let limit = item(&how, "limit").map_or(Ok(0), |n| n.number())?;
        let limit = usize::try_from(limit).ok().filter(|n| *n > 0);
        let humps = match item(&how, "camelcase") {
            None => true,
            Some(on @ Value::Special(_)) => on.is_true()?,
            Some(_) => return Err("E475: Invalid value for argument camelcase"),
        };
        let words: Vec<Vec<char>> = match item(&how, "matchseq") {
            Some(_) => vec![wanted.chars().collect()],
            None => wanted
                .split_whitespace()
                .map(|word| word.chars().collect())
                .collect(),
        };
        let fits = wanted.chars().count() <= MOST && words.iter().any(|word| !word.is_empty());
        let mut found: Vec<(i64, Vec<usize>, Value)> = Vec::new();
        for one in list.into_iter().filter(|_| fits) {
            still_wanted()?;
            let text = match (&one, &key, &call) {
                (Text(text), ..) => Some(Cow::Borrowed(&text[..])),
                (Value::Dict(_), Some(key), _) => {
                    let text = item(&one, &String::from_utf8_lossy(key));
                    text.map(|text| text.text().map(Cow::Owned)).transpose()?
                }
                (Value::Dict(_), None, Some(call)) => {
                    let text = self.call_value(call, vec![one.clone()], out)?;
                    Some(Cow::Owned(text.text()?))
                }
                _ => None,
            };
            let place = text.and_then(|text| find_all(&text, &words, humps));
            if let Some((score, places)) = place {
                found.push((score, places, one));
                if limit == Some(found.len()) {
                    break;
                }
            }
        }
        found.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
        if !whole {
            let all: Vec<Value> = found.into_iter().map(|(.., value)| value).collect();
            return Ok(Some(all.into()));
        }
        let (mut values, mut places, mut scores) = (Vec::new(), Vec::new(), Vec::new());
        for (score, place, value) in found {
            values.push(value);
            places.push(numbers(&place));
            scores.push(Number(score));
        }
        let parts = [values, places, scores].map(Value::from);
        Ok(Some(parts.to_vec().into()))
    }
}

fn dict_or_none(value: Option<&Value>) -> Result<Option<Value>> {
    match value {
        None => Ok(None),
        Some(dict @ Value::Dict(_)) => Ok(Some(dict.clone())),
        Some(_) => Err(DICT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_with_many_places_has_an_answer() {
        let text = vec!['a'; FAR];
        let wanted = vec!['a'; MOST];
        let (_, places) = find(&text, &wanted, true).unwrap();
        assert_eq!(places, (0..MOST).collect::<Vec<_>>());
        assert_eq!(find(&text, &['a', 'b'], true), None);
        assert_eq!(find(&[], &['a'], true), None);
    }
}
