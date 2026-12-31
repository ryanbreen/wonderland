//! The functions and expressions that options name, and that the editor asks while someone
//! types: Vim's reference manual, indentexpr, formatexpr, operatorfunc, and complete-functions.
use super::{locks::Lock, value::Value, Editor, Result};
use std::{io::Write, rc::Rc};

/// So many functions without a name of their own an option can hold.
const MOST: usize = 10_000;
const UNSET: &str = "E764: Option not set";
const NO_OPERATOR: &str = "E774: 'operatorfunc' is empty";
const NO_TEXT: &str = "E731: Using a Dictionary as a String";

/// One match that a function offers.
#[derive(Clone, Default)]
pub struct Offer {
    pub text: Vec<u8>,
    /// What the list shows in its place, what kind it is, and what else there is to say.
    pub shown: Vec<u8>,
    pub kind: Vec<u8>,
    pub menu: Vec<u8>,
    pub info: Vec<u8>,
    /// Case does not count when it is compared with the others.
    pub any_case: bool,
    /// It stays whatever is typed.
    pub equal: bool,
    /// It can be there twice.
    twice: bool,
    /// What v:completed_item is once it is taken.
    data: Option<Value>,
}
/// Where a completion starts, as a function says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Start {
    At(usize),
    /// Nothing happens, and the keys after Ctrl-X go on or are over.
    Stays,
    Leaves,
}

impl Editor {
    /// Whether an option names something to ask.
    pub fn asks(&self, option: &str) -> bool {
        !self.value(option).is_empty()
    }
    /// Keep the function that an option gets from a script, so that its text finds it again.
    /// Returns the text of the option.
    pub(crate) fn hold_call(&mut self, option: &'static str, value: &Value) -> Result<Vec<u8>> {
        let text = value.written()?;
        self.hold_as(option, &text, value.clone());
        Ok(text)
    }
    /// What a text of an option calls.
    pub(crate) fn hold_as(&mut self, option: &'static str, text: &[u8], callee: Value) {
        if self.calls.len() >= MOST {
            self.calls.clear();
        }
        self.calls.insert((option, text.to_vec()), callee);
    }
    /// The value of an expression that an option has, with variables of v: for it.
    fn ask_option(
        &mut self,
        option: &'static str,
        own: &[(&str, Value)],
        lock: Lock,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let code = self.value(option).to_vec();
        let boxed = self.has_boxed(option);
        let mut before = Vec::new();
        for (name, value) in own {
            let old = self
                .own_variables
                .insert(name.as_bytes().to_vec(), value.clone());
            before.push((name.as_bytes().to_vec(), old));
        }
        let result = self.locked(lock, |editor| {
            editor.run_stored(boxed, |editor| editor.whole_value(&code, out))
        });
        for (name, old) in before {
            match old {
                Some(old) => drop(self.own_variables.insert(name, old)),
                None => drop(self.own_variables.remove(&name)),
            }
        }
        result
    }
    /// Call the function that an option names.
    pub(crate) fn call_option(
        &mut self,
        option: &'static str,
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let text = self.value(option).to_vec();
        let boxed = self.has_boxed(option);
        let known = self.calls.get(&(option, text.clone())).cloned();
        self.run_stored(boxed, |editor| {
            let made = [&b"function("[..], b"funcref(", b"{"];
            let callee = match known {
                Some(callee) => callee,
                None if made.iter().any(|start| text.starts_with(start)) => {
                    editor.whole_value(&text, out)?
                }
                None => Value::Text(text),
            };
            editor.call_value(&callee, given, out)
        })
    }

    /// The indent that the expression of indentexpr has for a line, or None to leave it.
    pub fn indent_asked(&mut self, row: usize, out: &mut dyn Write) -> Result<Option<usize>> {
        let own = [("lnum", Value::Number(row as i64))];
        let value = self.ask_option("indentexpr", &own, Lock::Text, out);
        // Vim's reference manual, debug: an error in it is not said.
        Ok(self
            .unless_wrong(value)
            .and_then(|n| usize::try_from(n).ok()))
    }
    /// Let formatexpr format some lines. Returns whether it leaves that to the editor.
    pub fn format_asked(&mut self, row: usize, rows: usize, out: &mut dyn Write) -> Result<bool> {
        let own = [
            ("lnum", Value::Number(row as i64)),
            ("count", Value::Number(rows as i64)),
            ("char", Value::Text(Vec::new())),
        ];
        let value = self.ask_option("formatexpr", &own, Lock::Free, out);
        Ok(self.unless_wrong(value).is_some_and(|n| n != 0))
    }
    /// The number that an expression says, or none if it has an error.
    fn unless_wrong(&mut self, value: Result<Value>) -> Option<i64> {
        let number = value.and_then(|value| value.number());
        if number.is_err() {
            (self.thrown, self.reported) = (None, None);
            self.detail.clear();
        }
        number.ok()
    }
    /// The name of a file that includeexpr makes of one that is not there.
    pub fn include_asked(&mut self, name: &[u8], missing: bool) -> Result<Option<Vec<u8>>> {
        if !missing || !self.asks("includeexpr") {
            return Ok(None);
        }
        let own = [("fname", Value::Text(name.to_vec()))];
        let mut nobody = std::io::sink();
        let value = self.ask_option("includeexpr", &own, Lock::Text, &mut nobody)?;
        value.text().map(Some)
    }
    /// Call operatorfunc for the text between the marks [ and ].
    pub fn operate_asked(&mut self, kind: &str, out: &mut dyn Write) -> Result<()> {
        if !self.asks("operatorfunc") {
            return Err(NO_OPERATOR);
        }
        let kind = Value::Text(kind.as_bytes().to_vec());
        self.call_option("operatorfunc", vec![kind], out).map(drop)
    }

    /// Where the completion of a function starts, before the column of the cursor.
    pub fn completion_start(
        &mut self,
        option: &'static str,
        col: usize,
        out: &mut dyn Write,
    ) -> Result<Start> {
        if !self.asks(option) {
            return Err(self.blame(option.as_bytes(), UNSET));
        }
        let given = vec![Value::Number(1), Value::Text(Vec::new())];
        let start = self.locked(Lock::Text, |editor| editor.call_option(option, given, out))?;
        Ok(match start.number()? {
            -2 => Start::Stays,
            -3 => Start::Leaves,
            at => Start::At(usize::try_from(at).map_or(col, |at| at.min(col))),
        })
    }
    /// The matches of a function for some text, and whether it is to be asked again when that
    /// changes.
    pub fn completion_offers(
        &mut self,
        option: &'static str,
        text: &[u8],
        out: &mut dyn Write,
    ) -> Result<(Vec<Offer>, bool)> {
        self.offers = Some(Vec::new());
        let given = vec![Value::Number(0), Value::Text(text.to_vec())];
        let result = self.locked(Lock::Text, |editor| editor.call_option(option, given, out));
        // Those of complete_add() come first.
        let mut offers = self.offers.take().unwrap_or_default();
        let (list, again) = match result? {
            Value::Dict(dict) => {
                let items = dict.items.borrow();
                let again = matches!(items.get(&b"refresh"[..]), Some(Value::Text(word)) if word == b"always");
                (items.get(&b"words"[..]).cloned(), again)
            }
            value => (Some(value), false),
        };
        if let Some(Value::List(list)) = list {
            add_offers(&mut offers, &list.items.borrow());
        }
        Ok((offers, again))
    }
    /// complete_add(): 0 if the match is there already or is no match, and 2 where no function
    /// looks for matches.
    pub(crate) fn add_offer(&mut self, value: &Value) -> i64 {
        let Some(offers) = &mut self.offers else {
            return 0;
        };
        i64::from(add_offers(offers, std::slice::from_ref(value)) > 0)
    }
    /// Say which match a completion took, for v:completed_item.
    pub fn completed(&mut self, offer: Option<&Offer>) {
        let item = offer.and_then(|offer| offer.data.clone());
        let item =
            item.unwrap_or_else(|| Value::Dict(super::value::Shared::new(Default::default())));
        self.own_variables.insert(b"completed_item".to_vec(), item);
    }
}

/// Add matches to others, but for those that are there already. Returns how many it added.
pub(crate) fn add_offers(all: &mut Vec<Offer>, list: &[Value]) -> usize {
    let before = all.len();
    let mut known: std::collections::HashSet<Vec<u8>> =
        all.iter().map(|o| o.text.clone()).collect();
    for value in list {
        // Vim's reference manual, complete-items: one that is wrong ends the list.
        let Ok(offer) = offer_of(value) else { break };
        let Some(offer) = offer else { continue };
        let is_known = known.contains(&offer.text)
            || offer.any_case && all.iter().any(|o| o.text.eq_ignore_ascii_case(&offer.text));
        if offer.twice || !is_known {
            known.insert(offer.text.clone());
            all.push(offer);
        }
    }
    all.len() - before
}
fn offer_of(value: &Value) -> Result<Option<Offer>> {
    let item = |data: Vec<(&str, Value)>| {
        let items = data
            .into_iter()
            .map(|(name, value)| (name.as_bytes().to_vec(), value));
        Value::Dict(super::value::Shared::new(items.collect()))
    };
    let text = |text: &[u8]| Value::Text(text.to_vec());
    let Value::Dict(dict) = value else {
        let word = value.text()?;
        if word.is_empty() {
            return Ok(None);
        }
        let mut data: Vec<_> = ["abbr", "menu", "kind", "info", "user_data"]
            .iter()
            .map(|name| (*name, text(b"")))
            .collect();
        data.push(("word", text(&word)));
        return Ok(Some(Offer {
            text: word,
            data: Some(item(data)),
            ..Offer::default()
        }));
    };
    let dict: Rc<_> = dict.clone();
    let items = dict.items.borrow();
    let of = |name: &str| match items.get(name.as_bytes()) {
        Some(Value::Dict(_) | Value::List(_)) => Err(NO_TEXT),
        Some(value) => value.text(),
        None => Ok(Vec::new()),
    };
    let on = |name: &str| items.get(name.as_bytes()).is_some_and(Value::is_something);
    if !items.contains_key(&b"word"[..]) {
        return Ok(None);
    }
    let mut offer = Offer {
        text: of("word")?,
        shown: of("abbr")?,
        kind: of("kind")?,
        menu: of("menu")?,
        info: of("info")?,
        any_case: on("icase"),
        equal: on("equal"),
        twice: on("dup"),
        data: None,
    };
    if offer.text.is_empty() && !on("empty") {
        return Ok(None);
    }
    let data = items.get(&b"user_data"[..]).cloned();
    offer.data = Some(item(vec![
        ("word", text(&offer.text)),
        ("abbr", text(&offer.shown)),
        ("menu", text(&offer.menu)),
        ("kind", text(&offer.kind)),
        ("info", text(&offer.info)),
        ("user_data", data.unwrap_or_else(|| text(b""))),
    ]));
    Ok(Some(offer))
}
