//! What a word sounds like: Vim's reference manual, spell-SAL and spell-SOFOFROM.
use std::collections::HashMap;

struct Rule {
    /// Letters, one letter out of some after them, and how many of all stay for the next rule.
    text: Vec<char>,
    one_of: Vec<char>,
    stay: usize,
    again: bool,
    at_start: bool,
    at_end: bool,
    rank: u8,
    to: String,
}

#[derive(Default)]
pub(super) struct Sounds {
    from: Vec<char>,
    to: Vec<char>,
    map: HashMap<char, char>,
    rules: HashMap<char, Vec<Rule>>,
    /// Rules for what follows are not asked before one is taken.
    alone: bool,
    collapse: bool,
}

impl Sounds {
    pub fn is_empty(&self) -> bool {
        self.map.is_empty() && self.rules.is_empty()
    }
    pub fn item(&mut self, item: &str, args: &[&str]) {
        let arg = args.first().copied().unwrap_or("");
        let more = args.get(1).copied().unwrap_or("");
        let is_true = matches!(more, "1" | "true");
        match (item, arg) {
            ("SOFOFROM", _) => self.from = arg.chars().collect(),
            ("SOFOTO", _) => self.to = arg.chars().collect(),
            (_, "followup") => self.alone = !is_true,
            (_, "collapse_result") => self.collapse = is_true,
            (_, "remove_accents" | "version") => {}
            _ => self.rule(arg, more),
        }
        if self.from.len() == self.to.len() {
            self.map = self
                .from
                .iter()
                .copied()
                .zip(self.to.iter().copied())
                .collect();
        }
    }
    fn rule(&mut self, text: &str, to: &str) {
        let mut rule = Rule {
            text: Vec::new(),
            one_of: Vec::new(),
            stay: 0,
            again: false,
            at_start: false,
            at_end: false,
            rank: 5,
            to: if to == "_" {
                String::new()
            } else {
                to.to_lowercase()
            },
        };
        let mut chars = text.chars();
        let mut letters = true;
        while let Some(c) = chars.next() {
            match c {
                '(' => {
                    rule.one_of = chars
                        .by_ref()
                        .take_while(|c| *c != ')')
                        .map(super::list::fold)
                        .collect();
                    letters = false;
                }
                '-' => rule.stay += 1,
                '<' => rule.again = true,
                '^' => rule.at_start = true,
                '$' => rule.at_end = true,
                '0'..='9' => rule.rank = c as u8 - b'0',
                _ if letters => rule.text.push(super::list::fold(c)),
                // A letter after the marks is in no word there.
                _ => return,
            }
        }
        if let Some(first) = rule.text.first().filter(|_| rule.text.len() < 100) {
            self.rules.entry(*first).or_default().push(rule);
        }
    }
    /// The sound of a word.
    pub fn of(&self, word: &str) -> String {
        let folded = super::list::folded(word);
        if self.is_empty() {
            return folded;
        }
        let mut made = String::new();
        if !self.map.is_empty() {
            for c in word.chars() {
                let to = match c.is_whitespace() {
                    true => Some(' '),
                    false => self.map.get(&c).copied(),
                };
                made.extend(to.filter(|to| !made.ends_with(*to)));
            }
            return made;
        }
        let mut text: Vec<char> = Vec::new();
        for c in folded.chars() {
            match c.is_whitespace() {
                true if text.last() != Some(&' ') => text.push(' '),
                false if super::list::is_letter(c) => text.push(c),
                _ => {}
            }
        }
        let (mut at, mut turns) = (0, 0);
        while at < text.len() && turns < 1000 {
            turns += 1;
            if text[at] == ' ' {
                made.push(' ');
                at += 1;
                continue;
            }
            let Some((rule, len)) = self.matching(&text, at) else {
                at += 1;
                continue;
            };
            // A rule that starts with the last letter of this one goes first.
            if !self.alone && len > 1 && rule.stay == 0 {
                let last = at + len - 1;
                let next = self.matching(&text, last);
                if next.is_some_and(|(next, len)| len > 1 && next.rank >= rule.rank) {
                    let one = self.rules.get(&text[at]).into_iter().flatten();
                    let one = one.filter(|rule| rule.text.len() == 1 && rule.one_of.is_empty());
                    let mut one = one.filter(|rule| !rule.at_start && !rule.at_end);
                    // The letters before that one stand alone.
                    if len == 2 {
                        made.push_str(one.next().map_or("", |rule| &rule.to));
                        at = last;
                        continue;
                    }
                }
            }
            if rule.again {
                let to: Vec<char> = rule.to.chars().filter(|c| *c != ' ').collect();
                if to.first() == Some(&text[at]) && to.len() >= len {
                    at += len;
                    continue;
                }
                text.splice(at..at + len, to);
                continue;
            }
            made.push_str(&rule.to);
            at += (len - rule.stay.min(len - 1)).max(1);
        }
        if self.collapse {
            let mut last = None;
            made.retain(|c| last.replace(c) != Some(c));
        }
        made
    }
    fn matching(&self, text: &[char], at: usize) -> Option<(&Rule, usize)> {
        let rules = self.rules.get(&text[at])?;
        let letter = |at: usize| text.get(at).is_some_and(|c| *c != ' ');
        rules.iter().find_map(|rule| {
            if !text[at..].starts_with(&rule.text) {
                return None;
            }
            let mut len = rule.text.len();
            if !rule.one_of.is_empty() {
                if !text.get(at + len).is_some_and(|c| rule.one_of.contains(c)) {
                    return None;
                }
                len += 1;
            }
            let start = !rule.at_start || at == 0;
            let end = !rule.at_end || !letter(at + len) && (at > 0 && letter(at - 1));
            (start && end).then_some((rule, len))
        })
    }
}
