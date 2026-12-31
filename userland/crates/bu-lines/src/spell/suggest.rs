//! Words that are like a wrong one. What each difference counts was measured, with `z=` and the
//! option verbose, for words that were made for it.
use super::{
    check::{Checker, Verdict},
    list::{
        case_of, fold, folded, is_letter, upper, with_capital, Case, Found, BANNED, HUSHED, KEEP,
        ONLY_IN_COMPOUND, RARE,
    },
};
use crate::interrupt;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// A word that can take the place of one, or of one with more after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub text: String,
    /// How many bytes it takes the place of.
    pub len: usize,
    pub score: i64,
    /// The part of it that is for how it sounds, if that counts.
    pub sound: Option<i64>,
}

const OTHER: i64 = 93;
const ALIKE: i64 = 33;
const MISSING: i64 = 96;
const MISSING_TWIN: i64 = 67;
const TOO_MUCH: i64 = 94;
const TOO_MUCH_TWIN: i64 = 66;
const SWAPPED: i64 = 75;
const SWAPPED_AROUND: i64 = 110;
const TURNED: i64 = 110;
const REPLACED: i64 = 65;
const OTHER_CASE: i64 = 52;
const SPLIT: i64 = 149;
/// Measured: a rare word is only there when nothing else has to change.
const RARER: i64 = 300;
const ELSEWHERE: i64 = 200;
const COMMON: i64 = 40;
/// What is less like the word than this is no suggestion.
const MOST: i64 = 350;

/// How a word is compared.
struct Costs<'a> {
    replace: Vec<(Vec<char>, Vec<char>)>,
    alike: Vec<&'a HashMap<char, usize>>,
}
impl Costs<'_> {
    fn other(&self, a: char, b: char) -> i64 {
        let same = |table: &&HashMap<char, usize>| {
            let one = table.get(&a);
            one.is_some() && one == table.get(&b)
        };
        if self.alike.iter().any(same) {
            ALIKE
        } else {
            OTHER
        }
    }
    /// For each start of `bad`, what it takes to make `good` of it. Above `most` it does not
    /// matter how much.
    fn from(&self, bad: &[char], good: &[char], most: i64, rows: &mut Vec<Vec<i64>>) -> bool {
        let far = i64::MAX / 4;
        let width = bad.len() + 1;
        while rows.len() < good.len() + 1 {
            rows.push(Vec::new());
        }
        rows[0].clear();
        rows[0].push(0);
        for i in 1..width {
            let twin = i > 1 && bad[i - 1] == bad[i - 2];
            let step = if twin { TOO_MUCH_TWIN } else { TOO_MUCH };
            let before = rows[0][i - 1];
            rows[0].push(before + step);
        }
        for j in 1..=good.len() {
            let (done, rest) = rows.split_at_mut(j);
            let row = &mut rest[0];
            row.clear();
            let g = good[j - 1];
            let twin = j > 1 && good[j - 2] == g;
            let missing = if twin { MISSING_TWIN } else { MISSING };
            row.push(done[j - 1][0] + missing);
            let mut least = row[0];
            for i in 1..width {
                let b = bad[i - 1];
                let before = &done[j - 1];
                let mut best = match b == g {
                    true => before[i - 1],
                    false if before[i - 1] < most => before[i - 1] + self.other(b, g),
                    false => far,
                };
                let twin = i > 1 && bad[i - 2] == b;
                best = best.min(row[i - 1] + if twin { TOO_MUCH_TWIN } else { TOO_MUCH });
                best = best.min(before[i] + missing);
                if i > 1 && j > 1 && bad[i - 2] == g && b == good[j - 2] && b != g {
                    best = best.min(done[j - 2][i - 2] + SWAPPED);
                }
                if i > 2 && j > 2 && b != g {
                    let (x, y, z) = (bad[i - 3], bad[i - 2], b);
                    let three = (good[j - 3], good[j - 2], g);
                    let cost = match three {
                        _ if three == (z, y, x) => SWAPPED_AROUND,
                        _ if three == (y, z, x) || three == (z, x, y) => TURNED,
                        _ => far,
                    };
                    best = best.min(done[j - 3][i - 3] + cost);
                }
                for (from, to) in &self.replace {
                    if i >= from.len()
                        && j >= to.len()
                        && bad[..i].ends_with(from)
                        && good[..j].ends_with(to)
                    {
                        best = best.min(done[j - to.len()][i - from.len()] + REPLACED);
                    }
                }
                least = least.min(best);
                row.push(best);
            }
            if least > most && self.replace.is_empty() {
                let before = done[j - 1].iter().min();
                if before.is_none_or(|before| *before + SWAPPED > most) {
                    return false;
                }
            }
        }
        true
    }
}

/// How two sounds differ.
fn sound_distance(bad: &[char], good: &[char]) -> i64 {
    let mut before: Vec<i64> = (0..=bad.len() as i64).map(|n| n * TOO_MUCH).collect();
    for (j, g) in good.iter().enumerate() {
        let mut row = vec![(j as i64 + 1) * TOO_MUCH];
        for (i, b) in bad.iter().enumerate() {
            let other = before[i] + if b == g { 0 } else { OTHER };
            row.push(other.min(row[i] + TOO_MUCH).min(before[i + 1] + TOO_MUCH));
        }
        before = row;
    }
    before.last().copied().unwrap_or(0)
}

/// How suggestions are looked for: the option spellsuggest.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Method {
    Best,
    Fast,
}

/// The word that is wrong, with what comes after it.
pub(super) struct Wanted<'a> {
    pub text: &'a str,
    /// Where the word ends, in bytes.
    pub end: usize,
    pub capital: bool,
    pub most: usize,
    pub method: Method,
    pub limit: Option<Duration>,
}

/// A word of a list with the case of the wrong one, and whether it is another case than that.
fn in_case(typed: &str, found: &str, keep: bool) -> (String, bool) {
    let own = case_of(found);
    if keep {
        return (found.to_owned(), own != Case::Lower && typed != found);
    }
    let letters = typed.chars().filter(|c| is_letter(*c)).count();
    match case_of(typed) {
        Case::All if letters > 1 => (found.chars().map(upper).collect(), false),
        Case::All | Case::First | Case::Mixed if typed.starts_with(char::is_uppercase) => (
            with_capital(found),
            !matches!(own, Case::Lower | Case::First),
        ),
        _ => (found.to_owned(), own != Case::Lower),
    }
}

#[derive(Default)]
struct Best {
    all: HashMap<(String, usize), (i64, Option<i64>)>,
    limit: i64,
}
impl Best {
    fn put(&mut self, text: String, len: usize, score: i64, sound: Option<i64>, most: usize) {
        if score > self.limit {
            return;
        }
        let known = self.all.entry((text, len)).or_insert((score, sound));
        if score < known.0 {
            *known = (score, sound);
        }
        // Those that are left have more in common with the word than all that are gone.
        if self.all.len() > most * 6 + 200 {
            let mut scores: Vec<i64> = self.all.values().map(|own| own.0).collect();
            let (_, limit, _) = scores.select_nth_unstable(most * 2 + 40);
            self.limit = *limit;
            let limit = self.limit;
            self.all.retain(|_, own| own.0 <= limit);
        }
    }
}

/// The best words for the two parts of a wrong one, by where it is cut.
struct Parts {
    first: Vec<Vec<(i64, String)>>,
    last: Vec<Vec<(i64, String)>>,
}
const MOST_PARTS: usize = 12;
fn keep(all: &mut Vec<(i64, String)>, score: i64, text: impl FnOnce() -> String) {
    if all.len() == MOST_PARTS && all[MOST_PARTS - 1].0 <= score {
        return;
    }
    let text = text();
    if all.iter().any(|own| own.1 == text) {
        return;
    }
    let at = all.partition_point(|own| own.0 <= score);
    all.insert(at, (score, text));
    all.truncate(MOST_PARTS);
}

impl Checker {
    pub(super) fn hints(&self, wanted: &Wanted) -> Vec<Hint> {
        let start = Instant::now();
        let text = wanted.text;
        let chars: Vec<(usize, char)> = text.char_indices().take(120).collect();
        let place = |at: usize| chars.get(at).map_or(text.len(), |(at, _)| *at);
        let end = chars
            .iter()
            .position(|(at, _)| *at >= wanted.end)
            .unwrap_or(chars.len());
        // The word can go on in what follows it.
        let mut ends = vec![end];
        for at in end + 1..=chars.len().min(end + 24) {
            let letter = |at: usize| chars.get(at).is_some_and(|(_, c)| is_letter(*c));
            if letter(at - 1) && !letter(at) {
                ends.push(at);
            }
        }
        let last = ends.last().copied().unwrap_or(end);
        let bad: Vec<char> = chars[..last].iter().map(|(_, c)| fold(*c)).collect();
        let back: Vec<char> = bad[..end].iter().rev().copied().collect();
        let word = &text[..place(end)];
        let mut costs = Costs {
            replace: Vec::new(),
            alike: Vec::new(),
        };
        let mut common: HashMap<&str, ()> = HashMap::new();
        for (list, _) in &self.lists {
            for (from, to) in list.traits.replace.iter().take(300) {
                costs.replace.push((
                    from.chars().map(fold).collect(),
                    to.chars().map(fold).collect(),
                ));
            }
            costs.alike.push(&list.traits.alike);
            common.extend(list.traits.common.iter().map(|word| (&**word, ())));
        }
        costs.replace.retain(|(from, to)| {
            let there = bad.windows(from.len().max(1)).any(|part| part == from);
            !from.is_empty() && !to.is_empty() && there
        });
        let turned = Costs {
            replace: costs
                .replace
                .iter()
                .map(|(from, to)| {
                    (
                        from.iter().rev().copied().collect(),
                        to.iter().rev().copied().collect(),
                    )
                })
                .collect(),
            alike: costs.alike.clone(),
        };
        let sounds = self.lists.iter().map(|(list, _)| &list.traits.sounds);
        let sounds = sounds.filter(|sounds| !sounds.is_empty()).next();
        let sounds = sounds.filter(|_| wanted.method == Method::Best);
        let sound: Vec<char> =
            sounds.map_or_else(Vec::new, |sounds| sounds.of(word).chars().collect());
        let limit = if sounds.is_some() { MOST + 121 } else { MOST };
        let far = if sounds.is_some() { 700 } else { MOST };
        let mut best = Best {
            limit,
            ..Best::default()
        };
        let splits = end > 1 && !self.no_break;
        let mut parts = Parts {
            first: vec![Vec::new(); end + 1],
            last: vec![Vec::new(); end + 1],
        };
        let (mut rows, mut rows_back) = (Vec::new(), Vec::new());
        let (mut seen, mut stop) = (0_u32, false);
        let reach = last + 6;
        for (list, regions) in &self.lists {
            for part in &list.parts {
                for at in 0..part.len() {
                    if stop {
                        break;
                    }
                    part.forms(at, &mut |found: &Found| {
                        seen += 1;
                        if seen % 4096 == 0 {
                            let late = wanted.limit.is_some_and(|limit| start.elapsed() > limit);
                            stop |= late || interrupt::interrupted();
                        }
                        if stop || found.marks & (BANNED | HUSHED | ONLY_IN_COMPOUND) != 0 {
                            return;
                        }
                        // As many characters more or less cannot be.
                        if found.text.len() > reach * 4 || found.text.chars().count() > reach {
                            return;
                        }
                        let good: Vec<char> = found.text.chars().map(fold).collect();
                        let mut more = 0;
                        if found.marks & RARE != 0 {
                            more += RARER;
                        }
                        if found.regions != 0 && found.regions & regions == 0 {
                            more += ELSEWHERE;
                        }
                        let keeps = found.marks & KEEP != 0;
                        let len = good.len();
                        let bonus = match common.is_empty() {
                            true => 0,
                            false => {
                                let low: String = good.iter().collect();
                                if common.contains_key(&*low) {
                                    COMMON
                                } else {
                                    0
                                }
                            }
                        };
                        if costs.from(&bad, &good, far, &mut rows) {
                            for &end in &ends {
                                let score = rows[len][end] + more;
                                if score > far {
                                    continue;
                                }
                                let typed = &text[..place(end)];
                                let (made, turned) = in_case(typed, found.text, keeps);
                                let score =
                                    (score + if turned { OTHER_CASE } else { 0 } - bonus).max(0);
                                if made == typed {
                                    continue;
                                }
                                match sounds {
                                    None => best.put(made, place(end), score, None, wanted.most),
                                    Some(sounds) => {
                                        let own: Vec<char> =
                                            sounds.of(found.text).chars().collect();
                                        let own = sound_distance(&sound, &own);
                                        let score = (3 * score + own) / 4;
                                        best.put(made, place(end), score, Some(own), wanted.most);
                                    }
                                }
                            }
                            for at in (1..end).filter(|_| splits) {
                                let score = rows[len][at] + more;
                                if score <= MOST - SPLIT {
                                    let typed = &text[..place(at)];
                                    let (made, turned) = in_case(typed, found.text, keeps);
                                    let score = score + if turned { OTHER_CASE } else { 0 };
                                    keep(&mut parts.first[at], score, || made);
                                }
                            }
                        }
                        let good: Vec<char> = good.into_iter().rev().collect();
                        if splits && turned.from(&back, &good, MOST - SPLIT, &mut rows_back) {
                            for at in 1..end {
                                let score = rows_back[len][end - at] + more;
                                if score <= MOST - SPLIT {
                                    let typed = &text[place(at)..place(end)];
                                    let (made, turned) = in_case(typed, found.text, keeps);
                                    let score = score + if turned { OTHER_CASE } else { 0 };
                                    keep(&mut parts.last[at], score, || made);
                                }
                            }
                        }
                    });
                }
            }
        }
        let has_compounds = self.lists.iter().any(|(list, _)| {
            !list.traits.no_compound_hints
                && list.parts.iter().any(|part| !part.compounds.is_empty())
        });
        let few = best.all.len() < wanted.most.min(5);
        let split = few || !self.lists.iter().any(|(list, _)| list.traits.no_split);
        for at in 1..end {
            for (one, first) in &parts.first[at] {
                for (two, last) in &parts.last[at] {
                    let score = one + two + SPLIT;
                    if split && score <= MOST {
                        let both = format!("{first} {last}");
                        best.put(both, place(end), score, None, wanted.most);
                    }
                    if has_compounds && one + two <= MOST {
                        let both = format!("{first}{last}");
                        let known = self.verdict(&both, &folded(&both));
                        if known == Some(Verdict::Good) && both != word {
                            best.put(both, place(end), one + two, None, wanted.most);
                        }
                    }
                }
            }
        }
        let mut all: Vec<Hint> = best
            .all
            .into_iter()
            .map(|((text, len), (score, sound))| Hint {
                text,
                len,
                score,
                sound,
            })
            .collect();
        if wanted.capital {
            all.iter_mut()
                .for_each(|hint| hint.text = with_capital(&hint.text));
        }
        // Measured: a good word can start with a capital.
        let good = matches!(self.verdict(word, &folded(word)), Some(Verdict::Good));
        if good && case_of(word) == Case::Lower && !word.is_empty() {
            let text = with_capital(word);
            all.retain(|hint| (&hint.text, hint.len) != (&text, word.len()));
            let sound = sounds.map(|_| 0);
            all.push(Hint {
                text,
                len: word.len(),
                score: OTHER_CASE,
                sound,
            });
        }
        all.sort_by(|a, b| (a.score, &a.text, a.len).cmp(&(b.score, &b.text, b.len)));
        all.dedup_by(|a, b| (&a.text, a.len) == (&b.text, b.len));
        all.truncate(wanted.most);
        all
    }
}
