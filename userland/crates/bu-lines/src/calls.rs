//! The functions and expressions that options name, and that the editor asks while someone
//! types: Vim's reference manual, indentexpr, formatexpr, operatorfunc, and complete-functions.
use super::{locks::Lock, value::Value, Editor, Result};
use std::{io::Write, rc::Rc};

/// So many functions without a name of their own an option can hold.
const MOST: usize = 10_000;
const UNSET: &str = "E764: Option not set";
const NO_OPERATOR: &str = "E774: 'operatorfunc' is empty";
const ONLY_THERE: &str = "E785: complete() can only be used in Insert mode";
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
impl Offer {
    /// One that is a word and nothing else.
    pub fn named(text: &[u8]) -> Self {
        Self {
            text: text.to_vec(),
            ..Self::default()
        }
    }
    /// What complete_info() and v:completed_item say of it.
    fn item(&self) -> Value {
        if let Some(data) = &self.data {
            return data.clone();
        }
        let text = |text: &[u8]| Value::Text(text.to_vec());
        super::editing::dictionary([
            ("word", text(&self.text)),
            ("abbr", text(&self.shown)),
            ("menu", text(&self.menu)),
            ("kind", text(&self.kind)),
            ("info", text(&self.info)),
            ("user_data", text(b"")),
        ])
    }
}

/// What functions are told of a completion that goes on.
#[derive(Clone)]
pub struct Completing {
    pub mode: &'static str,
    pub offers: Rc<Vec<Offer>>,
    /// Those that go with what is typed, and the one that is selected.
    pub visible: Vec<usize>,
    pub selected: Option<usize>,
    /// Where the menu is, if there is one: its height, width, row, column, and whether it has
    /// a bar at its side.
    pub place: Option<([usize; 4], bool)>,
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
    pub(crate) fn ask_option(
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
    /// complete_add(): 0 if it is no match or no function looks for matches, and 2 if it is
    /// there already.
    pub(crate) fn add_offer(&mut self, value: &Value) -> i64 {
        let Some(offers) = &mut self.offers else {
            return 0;
        };
        match offer_of(value) {
            Ok(Some(_)) if add_offers(offers, std::slice::from_ref(value)) > 0 => 1,
            Ok(Some(_)) => 2,
            _ => 0,
        }
    }
    /// Say which match a completion took, for v:completed_item.
    pub fn completed(&mut self, offer: Option<&Offer>) {
        let item = offer.map_or_else(|| super::editing::dictionary([]), Offer::item);
        self.own_variables.insert(b"completed_item".to_vec(), item);
    }
    /// The functions about a completion: Vim's reference manual, complete() and what follows it.
    pub(crate) fn on_completing(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"complete" => {
                if !self.mode.starts_with(['i', 'R']) {
                    return Err(ONLY_THERE);
                }
                self.unlocked()?;
                let at = given[0].number()?;
                let Value::List(list) = &given[1] else {
                    return Err("E1211: List required for argument 2");
                };
                let mut offers = Vec::new();
                add_offers(&mut offers, &list.items.borrow());
                if at > 0 {
                    self.offered = Some((at as usize - 1, offers));
                }
                Value::Number(0)
            }
            b"complete_add" => {
                if let Value::List(_) = &given[0] {
                    return Err("E730: Using a List as a String");
                }
                Value::Number(self.add_offer(&given[0]))
            }
            b"complete_check" => Value::Number(super::interrupted().into()),
            b"complete_info" => self.completion_facts(given.first())?,
            b"pum_getpos" => match &self.completing {
                Some(completing) => super::editing::dictionary(menu_facts(completing)),
                None => super::editing::dictionary([]),
            },
            _ => return Ok(None),
        }))
    }
    fn completion_facts(&self, what: Option<&Value>) -> Result<Value> {
        let wanted: Vec<Vec<u8>> = match what {
            Some(Value::List(list)) => {
                let items = list.items.borrow();
                items.iter().map(Value::text).collect::<Result<_>>()?
            }
            Some(_) => return Err("E714: List required"),
            None => ["mode", "pum_visible", "items", "selected"]
                .iter()
                .map(|name| name.as_bytes().to_vec())
                .collect(),
        };
        let now = self.completing.as_ref();
        let wants = |name: &str| wanted.iter().any(|item| item == name.as_bytes());
        let both = wants("items") && wants("matches");
        let mut facts = Vec::new();
        if wants("mode") {
            let mode = now.map_or("", |now| now.mode);
            facts.push(("mode", Value::Text(mode.into())));
        }
        if wants("pum_visible") {
            facts.push(("pum_visible", Value::Number(self.menu.into())));
        }
        if wants("items") || wants("matches") {
            let mut list = Vec::new();
            for (at, offer) in now.iter().flat_map(|now| now.offers.iter().enumerate()) {
                let fits = now.is_some_and(|now| now.visible.binary_search(&at).is_ok());
                if !fits && !wants("items") {
                    continue;
                }
                let item = match (offer.item(), both) {
                    (Value::Dict(dict), true) => {
                        let mut items = dict.items.borrow().clone();
                        items.insert(b"match".to_vec(), Value::from_truth(fits));
                        Value::Dict(super::value::Shared::new(items))
                    }
                    (item, _) => item,
                };
                list.push(item);
            }
            let name = if wants("items") { "items" } else { "matches" };
            facts.push((name, list.into()));
        }
        let selected = now.and_then(|now| now.selected);
        if wants("selected") {
            let at = selected.map_or(-1, |at| at as i64);
            facts.push(("selected", Value::Number(at)));
        }
        if let Some((at, now)) = selected.zip(now).filter(|_| wants("completed")) {
            facts.push(("completed", now.offers[at].item()));
        }
        Ok(super::editing::dictionary(facts))
    }
    /// The list of matches is another one, or another match is selected: CompleteChanged.
    pub fn run_completion(&mut self, out: &mut dyn Write) -> Result<()> {
        let Some(now) = &self.completing else {
            return Ok(());
        };
        let item = match now.selected {
            Some(at) => now.offers[at].item(),
            None => super::editing::dictionary([]),
        };
        let mut facts = menu_facts(now);
        facts.push(("completed_item", item));
        let what = super::coming::facts(facts);
        self.run_of_text("CompleteChanged", vec![what], out)
    }
    /// A completion is over, with a match that was taken or without one: CompleteDone.
    pub fn run_completed(
        &mut self,
        mode: &'static str,
        word: Vec<u8>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let what = super::coming::facts([
            ("complete_word", Value::Text(word)),
            ("complete_type", Value::Text(mode.into())),
        ]);
        self.run_of_text("CompleteDone", vec![what], out)
    }
}

fn menu_facts(now: &Completing) -> Vec<(&'static str, Value)> {
    let Some(([height, width, row, col], bar)) = now.place else {
        return Vec::new();
    };
    let number = |n: usize| Value::Number(n as i64);
    vec![
        ("height", number(height)),
        ("width", number(width)),
        ("row", number(row)),
        ("col", number(col)),
        ("size", number(now.visible.len())),
        ("scrollbar", Value::from_truth(bar)),
    ]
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
        // Measured: case counts here, whatever the match says of it.
        if offer.twice || !known.contains(&offer.text) {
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
