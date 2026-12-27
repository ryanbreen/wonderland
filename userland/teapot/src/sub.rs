//! sub_filter: texts of an answer that others take the place of.
use crate::{conf::Settings, serve::Exchange, value::Value};

/// The rules for one answer, and what of its body is not settled.
pub struct Filter {
    rules: Vec<Rule>,
    is_once: bool,
    /// Which bytes a text can begin with.
    starts: [bool; 256],
    /// The end of what came, which can be the beginning of a text.
    held: Vec<u8>,
}
struct Rule {
    /// The text to look for, in small letters.
    text: Vec<u8>,
    to: Value,
    /// What that says, once a text needs it.
    word: Option<Vec<u8>>,
}
impl Filter {
    /// The filter of an answer, if there is one for its type.
    pub fn new(x: &mut Exchange, settings: &Settings, kind: &[u8]) -> Option<Self> {
        if settings.sub_filter.is_empty() || !settings.sub_filter_types.has(kind) {
            return None;
        }
        let mut rules = Vec::new();
        for (text, to) in settings.sub_filter.iter() {
            let text = x.expand(text).to_ascii_lowercase();
            if !text.is_empty() {
                let (to, word) = (to.clone(), None);
                rules.push(Rule { text, to, word });
            }
        }
        let mut filter = Self {
            rules,
            is_once: settings.sub_filter_once,
            starts: [false; 256],
            held: Vec::new(),
        };
        filter.settle();
        (!filter.rules.is_empty()).then_some(filter)
    }
    fn settle(&mut self) {
        self.starts = [false; 256];
        for rule in &self.rules {
            self.starts[usize::from(rule.text[0])] = true;
            self.starts[usize::from(rule.text[0].to_ascii_uppercase())] = true;
        }
    }
    /// Take a part of the body, and give what is settled. The rule that comes first counts where
    /// two texts begin at the same place.
    pub fn go(&mut self, x: &mut Exchange, part: Vec<u8>, is_last: bool) -> Vec<u8> {
        self.pass(part, is_last, |value| x.expand(value))
    }
    fn pass(
        &mut self,
        part: Vec<u8>,
        is_last: bool,
        mut expand: impl FnMut(&Value) -> Vec<u8>,
    ) -> Vec<u8> {
        let part = match self.held.is_empty() {
            true => part,
            false => [std::mem::take(&mut self.held), part].concat(),
        };
        let mut out = Vec::new();
        // What is behind this has not gone anywhere.
        let mut from = 0;
        let mut at = 0;
        'all: while !self.rules.is_empty() {
            let next = part[at..]
                .iter()
                .position(|byte| self.starts[usize::from(*byte)]);
            let Some(next) = next else {
                break;
            };
            at += next;
            for number in 0..self.rules.len() {
                let rule = &mut self.rules[number];
                let size = rule.text.len().min(part.len() - at);
                if !part[at..at + size].eq_ignore_ascii_case(&rule.text[..size]) {
                    continue;
                }
                if size < rule.text.len() {
                    // Only what comes next can tell.
                    if is_last {
                        continue;
                    }
                    self.held = part[at..].into();
                    out.extend(&part[from..at]);
                    return out;
                }
                out.extend(&part[from..at]);
                let word = rule.word.get_or_insert_with(|| expand(&rule.to));
                out.extend(&*word);
                at += size;
                from = at;
                if self.is_once {
                    self.rules.remove(number);
                    self.settle();
                }
                continue 'all;
            }
            at += 1;
        }
        // Most parts have nothing to change.
        if from == 0 {
            return part;
        }
        out.extend(&part[from..]);
        out
    }
}

/// However a body is cut up, the same comes out.
#[test]
fn texts_in_parts() {
    let make = |rules: &[(&str, &str)], is_once| {
        let rule = |(text, to): &(&str, &str)| Rule {
            text: text.as_bytes().into(),
            to: Value::text(to.as_bytes()),
            word: None,
        };
        let mut filter = Filter {
            rules: rules.iter().map(rule).collect(),
            is_once,
            starts: [false; 256],
            held: Vec::new(),
        };
        filter.settle();
        filter
    };
    for (rules, is_once, body, wanted) in [
        (
            &[("aab", "X"), ("abd", "Y"), ("ab", "Z")][..],
            false,
            "aab aaab aBcabd xabaB aa",
            "X aX ZcY xZZ aa",
        ),
        (
            &[("abcd", "W"), ("bc", "S")],
            false,
            "abcd xabcy abc",
            "W xaSy aS",
        ),
        (
            &[("abc", "S"), ("abcd", "W")],
            false,
            "abcd xabcy ab",
            "Sd xSy ab",
        ),
        (
            &[("one", "two"), ("two", "one"), ("one", "")],
            true,
            "one two one one",
            "two one  one",
        ),
    ] {
        for size in 1..=body.len() {
            let mut filter = make(rules, is_once);
            let mut out = Vec::new();
            for part in body.as_bytes().chunks(size) {
                let expand = |value: &Value| value.plain().unwrap().to_vec();
                out.extend(filter.pass(part.into(), false, expand));
            }
            out.extend(filter.pass(Vec::new(), true, |_| Vec::new()));
            assert_eq!(String::from_utf8(out).unwrap(), wanted, "{body} by {size}");
        }
    }
}
