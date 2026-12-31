//! Words that are made of others: Vim's reference manual, spell-compound.
use super::list::{
    case_of, folded, Case, Flag, Found, Part, BANNED, INSIDE_COMPOUND, NOT_IN_COMPOUND, RARE,
    TWO_WORDS,
};
use std::collections::HashSet;

/// How many parts are looked up for one word, and how many can be in it.
const MOST_LOOKUPS: usize = 3000;
const MOST_PARTS: usize = 40;

struct Group {
    flags: Vec<Flag>,
    optional: bool,
    repeats: bool,
}
type Rule = Vec<Group>;

#[derive(Default)]
pub(super) struct Compounds {
    rules: Vec<Rule>,
    any: Vec<Flag>,
    first: Vec<Flag>,
    middle: Vec<Flag>,
    last: Vec<Flag>,
    least: Option<usize>,
    most_words: Option<usize>,
    most_syllables: Option<usize>,
    vowels: String,
    vowel_runs: Vec<String>,
    /// The end of a word and the start of the next one that do not go together.
    apart: Vec<(String, String)>,
    no_twins: bool,
    no_triples: bool,
    pub no_break: bool,
}

/// Where a word is in each of the rules: a bit for each group that can come next, and one
/// after the last for the end.
type State = Vec<u64>;

fn open(rule: &Rule, from: usize) -> u64 {
    let mut bits = 0;
    for at in from..=rule.len() {
        bits |= 1 << at;
        if rule.get(at).is_none_or(|group| !group.optional) {
            break;
        }
    }
    bits
}

impl Compounds {
    /// An item of an .aff file. Returns whether it is known.
    pub fn item(&mut self, item: &str, args: &[&str], read: &dyn Fn(&str) -> Vec<Flag>) -> bool {
        let arg = args.first().copied().unwrap_or("");
        let number = arg.parse::<usize>().ok();
        match item {
            "COMPOUNDFLAG" => self.any.extend(read(arg)),
            "COMPOUNDBEGIN" | "COMPOUNDFIRST" => self.first.extend(read(arg)),
            "COMPOUNDMIDDLE" => self.middle.extend(read(arg)),
            "COMPOUNDEND" | "COMPOUNDLAST" => self.last.extend(read(arg)),
            // hunspell(5) has a line with the number of the rules first.
            "COMPOUNDRULE" if number.is_some() && self.rules.is_empty() => {}
            "COMPOUNDRULE" => {
                let rule = parsed(arg, read);
                if self.rules.len() < 200 && (1..64).contains(&rule.len()) {
                    self.rules.push(rule);
                }
            }
            "COMPOUNDMIN" => self.least = number,
            "COMPOUNDWORDMAX" => self.most_words = number,
            "COMPOUNDSYLMAX" => self.most_syllables = number,
            "SYLLABLE" => {
                let mut parts = arg.split('/');
                self.vowels = parts.next().unwrap_or("").to_owned();
                self.vowel_runs = parts.map(str::to_owned).collect();
                self.vowel_runs
                    .sort_by_key(|run| std::cmp::Reverse(run.len()));
            }
            "CHECKCOMPOUNDPATTERN" => {
                if let [end, start, ..] = args {
                    let plain = |text: &str| folded(text.split('/').next().unwrap_or(""));
                    self.apart.push((plain(end), plain(start)));
                }
            }
            "CHECKCOMPOUNDDUP" => self.no_twins = true,
            "CHECKCOMPOUNDTRIPLE" => self.no_triples = true,
            "NOBREAK" => self.no_break = true,
            "CHECKCOMPOUNDCASE"
            | "CHECKCOMPOUNDREP"
            | "COMPOUNDMORESUFFIXES"
            | "SIMPLIFIEDTRIPLE"
            | "COMPOUNDSYLLABLE" => {}
            _ => return false,
        }
        true
    }
    /// All items were read.
    pub fn finish(&mut self) {
        let group = |flags: &[&Vec<Flag>], optional, repeats| Group {
            flags: flags
                .iter()
                .flat_map(|flags| flags.iter().copied())
                .collect(),
            optional,
            repeats,
        };
        let places = !(self.first.is_empty() && self.middle.is_empty() && self.last.is_empty());
        if places {
            self.rules.push(vec![
                group(&[&self.any, &self.first], false, false),
                group(&[&self.any, &self.middle], true, true),
                group(&[&self.any, &self.last], false, false),
            ]);
            // What hunspell(5) has for a file that does not say it.
            self.least = self.least.or(Some(3));
        } else if !self.any.is_empty() {
            self.rules.push(vec![group(&[&self.any], false, true)]);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
    fn start(&self) -> State {
        self.rules.iter().map(|rule| open(rule, 0)).collect()
    }
    /// The state after a word with some flags.
    fn step(&self, state: &[u64], has: &dyn Fn(Flag) -> bool) -> Option<State> {
        let mut next = vec![0; state.len()];
        for ((rule, bits), next) in self.rules.iter().zip(state).zip(&mut next) {
            for (at, group) in rule.iter().enumerate() {
                if bits >> at & 1 == 1 && group.flags.iter().any(|flag| has(*flag)) {
                    *next |= open(rule, at + 1);
                    if group.repeats {
                        *next |= 1 << at;
                    }
                }
            }
        }
        next.iter().any(|bits| *bits > 0).then_some(next)
    }
    fn is_whole(&self, state: &[u64]) -> bool {
        let mut both = self.rules.iter().zip(state);
        both.any(|(rule, bits)| bits >> rule.len() & 1 == 1)
    }
    fn syllables(&self, word: &str) -> usize {
        let (mut count, mut rest, mut inside) = (0, word, false);
        while let Some(c) = rest.chars().next() {
            let run = self
                .vowel_runs
                .iter()
                .find(|run| !run.is_empty() && rest.starts_with(&***run));
            if let Some(run) = run {
                (count, inside) = (count + 1, false);
                rest = &rest[run.len()..];
                continue;
            }
            let vowel = self.vowels.contains(c);
            count += usize::from(vowel && !inside);
            inside = vowel;
            rest = &rest[c.len_utf8()..];
        }
        count
    }
}

/// A rule with groups: flags, each in parentheses if they are long, sets of them, and marks.
fn parsed(text: &str, read: &dyn Fn(&str) -> Vec<Flag>) -> Rule {
    let mut rule: Rule = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (inner, more) = match c {
            '*' | '+' | '?' => {
                if let Some(group) = rule.last_mut() {
                    group.optional |= c != '+';
                    group.repeats |= c != '?';
                }
                rest = &rest[1..];
                continue;
            }
            '[' | '(' => {
                let end = if c == '[' { ']' } else { ')' };
                let close = rest.find(end).unwrap_or(rest.len());
                (&rest[1..close], rest.get(close + 1..).unwrap_or(""))
            }
            _ => {
                // One flag, of as many characters as they have here.
                let mut ends = rest.char_indices().skip(1).map(|(at, _)| at);
                let one = ends.next().unwrap_or(rest.len());
                let two = ends.next().unwrap_or(rest.len());
                let end = if read(&rest[..one]).is_empty() {
                    two
                } else {
                    one
                };
                rest.split_at(end)
            }
        };
        rule.push(Group {
            flags: read(inner),
            optional: false,
            repeats: false,
        });
        rest = more;
    }
    rule
}

struct Search<'a> {
    part: &'a Part,
    /// The word without case, and where its characters start.
    word: &'a str,
    /// The word as the first part has to have it.
    typed: &'a str,
    capitals: bool,
    ends: Vec<usize>,
    fits: &'a dyn Fn(&str, &Found) -> bool,
    seen: HashSet<(usize, State, usize)>,
    lookups: usize,
    rare: bool,
}

impl Part {
    /// Whether the list has the words that a word is made of, and lets them stand together.
    /// Later parts have small letters, or the whole word has capitals.
    pub fn is_compound(
        &self,
        typed: &str,
        word: &str,
        fits: &dyn Fn(&str, &Found) -> bool,
    ) -> Option<bool> {
        if self.compounds.is_empty() {
            return None;
        }
        let mut search = Search {
            part: self,
            word,
            typed,
            ends: word
                .char_indices()
                .map(|(at, _)| at)
                .chain([word.len()])
                .collect(),
            fits,
            capitals: case_of(typed) == Case::All,
            seen: HashSet::new(),
            lookups: 0,
            rare: false,
        };
        let state = self.compounds.start();
        search.go(0, state, 0, "").then_some(search.rare)
    }
}

impl Search<'_> {
    fn go(&mut self, from: usize, state: State, count: usize, before: &str) -> bool {
        let rules = &self.part.compounds;
        let left = self.ends.len() - 1 - from;
        if left == 0 {
            let words = rules.most_words.is_none_or(|most| count <= most);
            let fits = match rules.most_syllables {
                Some(most) if !rules.vowels.is_empty() => rules.syllables(self.word) <= most,
                _ => words,
            };
            return count > 1 && fits && rules.is_whole(&state);
        }
        let limited = rules.most_syllables.is_none();
        if count >= MOST_PARTS || limited && rules.most_words.is_some_and(|most| count >= most) {
            return false;
        }
        if !self.seen.insert((from, state.clone(), count)) {
            return false;
        }
        let least = rules.least.unwrap_or(1).max(1);
        for len in least..=left {
            let to = from + len;
            if to - from == self.ends.len() - 1 || left - len > 0 && left - len < least {
                continue;
            }
            self.lookups += 1;
            if self.lookups > MOST_LOOKUPS {
                return false;
            }
            let piece = &self.word[self.ends[from]..self.ends[to]];
            if count > 0 && self.are_apart(before, piece) {
                continue;
            }
            // Measured: only the first part can have capitals, if not all are.
            let own = &self.typed[self.ends[from]..self.ends[to]];
            if from > 0 && !self.capitals && own.contains(char::is_uppercase) {
                break;
            }
            let mut found: Vec<(State, bool, usize)> = Vec::new();
            let mut banned = false;
            let part = self.part;
            let first = (from == 0).then(|| &self.typed[..self.ends[to]]);
            part.look_up(piece, &mut |one| {
                banned |= one.marks & BANNED != 0 && one.prefix.is_none() && one.suffix.is_none();
                let inside = |rule: Option<usize>, edge: bool| {
                    rule.is_none_or(|rule| edge || part.rules[rule].marks & INSIDE_COMPOUND != 0)
                };
                if one.marks & (BANNED | NOT_IN_COMPOUND) != 0
                    || !inside(one.prefix, from == 0)
                    || !inside(one.suffix, left == len)
                    || first.is_some_and(|typed| !(self.fits)(typed, one))
                {
                    return;
                }
                let has = |flag: Flag| {
                    let mut sets = one.sets.iter();
                    sets.any(|set| part.set(*set).binary_search(&flag).is_ok())
                };
                if let Some(next) = rules.step(&state, &has) {
                    let words = if one.marks & TWO_WORDS != 0 { 2 } else { 1 };
                    let made = (next, one.marks & RARE != 0, words);
                    if !found.contains(&made) {
                        found.push(made);
                    }
                }
            });
            if banned {
                continue;
            }
            for (next, rare, words) in found {
                let piece = &self.word[self.ends[from]..self.ends[to]];
                if self.go(to, next, count + words, piece) {
                    self.rare |= rare;
                    return true;
                }
            }
        }
        false
    }
    fn are_apart(&self, before: &str, after: &str) -> bool {
        let rules = &self.part.compounds;
        if rules.no_twins && before == after {
            return true;
        }
        if rules.no_triples {
            let (mut end, mut start) = (before.chars().rev(), after.chars());
            let near = [end.next(), start.next()];
            let more = [end.next(), start.next()];
            if near[0] == near[1] && more.contains(&near[0]) {
                return true;
            }
        }
        let mut pairs = rules.apart.iter();
        pairs.any(|(end, start)| before.ends_with(&**end) && after.starts_with(&**start))
    }
}
