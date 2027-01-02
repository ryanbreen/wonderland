//! Variables and their attributes, the arrays of bash(1), and the variables
//! that the shell itself computes.
use crate::{
    arith,
    ast::{Brace, Bytes, Element, Name, Op, Part, Word},
    builtins,
    input::{Host, Input},
    operations,
    options::{self, option_names},
    parser::{is_name, Parser},
    pattern::Charset,
    quote,
    shell::{Flow, Opt, Shell, Unwind},
    toggles::{Toggle, LEVEL},
};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::CString,
    time::{SystemTime, UNIX_EPOCH},
};

/// How many name references can lead to one another.
pub const MOST_REFERENCES: usize = 32;
/// The versions that BASH_COMPAT knows, as bash(1) lists them.
const LEVELS: [u8; 10] = [31, 32, 40, 41, 42, 43, 44, 50, 51, LEVEL];

#[derive(Clone, Debug, Default)]
pub struct Map {
    /// Each value, with its place in the order of the keys.
    entries: HashMap<Bytes, (u64, Bytes)>,
    next: u64,
}

impl Map {
    pub fn get(&self, key: &[u8]) -> Option<&Bytes> {
        self.entries.get(key).map(|(_, value)| value)
    }
    pub fn insert(&mut self, key: Bytes, value: Bytes) {
        let next = self.next;
        self.entries.entry(key).or_insert((next, Vec::new())).1 = value;
        self.next += 1;
    }
    /// The entries in the order in which their keys came.
    pub fn list(&self) -> Vec<(&Bytes, &Bytes)> {
        let mut list: Vec<_> = self.entries.iter().collect();
        list.sort_unstable_by_key(|(_, (place, _))| *place);
        let list = list.into_iter();
        list.map(|(key, (_, value))| (key, value)).collect()
    }
}

#[derive(Clone, Debug, Default)]
pub enum Value {
    #[default]
    Unset,
    Text(Bytes),
    List(BTreeMap<u64, Bytes>),
    Map(Map),
}

/// What an assignment does to the letters of a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Letters {
    Lower,
    Upper,
    Capital,
}

/// The variables that the shell computes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Own {
    Aliases,
    Argument0,
    /// The number of arguments of each call, and all of them.
    ArgumentCounts,
    Arguments,
    BashOptions,
    Command,
    CallLines,
    Commands,
    Directories,
    EpochRealTime,
    EpochSeconds,
    Functions,
    Groups,
    HistoryNumber,
    LastWord,
    Line,
    Options,
    Process,
    Random,
    Seconds,
    Sources,
    StrongRandom,
    Statuses,
    Subshell,
    WordBreaks,
}

#[derive(Clone, Debug, Default)]
pub struct Variable {
    pub value: Value,
    pub export: bool,
    pub readonly: bool,
    pub integer: bool,
    /// Its value is the name of another variable.
    pub reference: bool,
    pub trace: bool,
    pub letters: Option<Letters>,
    /// An array that nothing was assigned to.
    pub bare: bool,
    /// It came from the environment, and nothing was assigned to it.
    pub inherited: bool,
    /// It came from an assignment before a call or a command that still runs,
    /// and whether it goes to the function around that at the end.
    pub given: bool,
    pub lasts: bool,
    pub own: Option<Own>,
}

impl Own {
    /// Whether it cannot be local, and whether it cannot be unset either.
    pub fn is_fixed(self) -> (bool, bool) {
        use Own::*;
        let kept = matches!(self, ArgumentCounts | Arguments | CallLines | Sources);
        (kept || matches!(self, Functions | Groups), kept)
    }

    /// Whether it has a value only from the moment that a script asks for it.
    fn waits(self) -> bool {
        use Own::*;
        matches!(
            self,
            Argument0
                | Command
                | EpochRealTime
                | EpochSeconds
                | HistoryNumber
                | Line
                | Process
                | Random
                | Seconds
                | StrongRandom
                | Subshell
                | WordBreaks
        )
    }
}

impl Variable {
    pub fn new(value: Bytes) -> Self {
        Self {
            value: Value::Text(value),
            ..Self::default()
        }
    }

    /// The value where no subscript is, which for an array is that of 0.
    pub fn text(&self) -> Option<&Bytes> {
        match &self.value {
            Value::Unset => None,
            Value::Text(text) => Some(text),
            Value::List(list) => list.get(&0),
            Value::Map(map) => map.get(b"0"),
        }
    }

    pub fn is_array(&self) -> bool {
        matches!(self.value, Value::List(_) | Value::Map(_))
    }

    /// Whether it is text without an attribute that an assignment looks at.
    pub fn is_plain(&self) -> bool {
        let changes = self.readonly || self.integer || self.reference;
        !changes && self.letters.is_none() && self.own.is_none() && !self.is_array()
    }

    /// The attributes as `declare` spells them.
    pub fn attributes(&self) -> String {
        let letters = self.letters;
        let known = [
            (matches!(self.value, Value::List(_)), 'a'),
            (matches!(self.value, Value::Map(_)), 'A'),
            (self.integer, 'i'),
            (self.reference, 'n'),
            (self.readonly, 'r'),
            (self.trace, 't'),
            (self.export, 'x'),
            (letters == Some(Letters::Capital), 'c'),
            (letters == Some(Letters::Lower), 'l'),
            (letters == Some(Letters::Upper), 'u'),
        ];
        let known = known.into_iter().filter(|(on, _)| *on);
        known.map(|(_, letter)| letter).collect()
    }

    /// Become an array, with what the variable had as its first element.
    pub fn make_array(&mut self, map: bool) {
        if self.is_array() {
            return;
        }
        let old = std::mem::take(&mut self.value);
        self.bare = matches!(old, Value::Unset);
        self.value = match (old, map) {
            (Value::Text(text), false) => Value::List(BTreeMap::from([(0, text)])),
            (Value::Text(text), true) => {
                let mut map = Map::default();
                map.insert(b"0".to_vec(), text);
                Value::Map(map)
            }
            (_, false) => Value::List(BTreeMap::new()),
            (_, true) => Value::Map(Map::default()),
        };
    }

    /// The value as `declare -p` writes it after the equals sign.
    pub fn written(&self, charset: Charset) -> Option<Bytes> {
        let mut text = b"(".to_vec();
        match &self.value {
            Value::Unset => return None,
            Value::Text(text) => return Some(quote::value(text, charset)),
            _ if self.bare => return None,
            Value::List(list) => {
                for (i, (index, value)) in list.iter().enumerate() {
                    let blank = if i > 0 { " " } else { "" };
                    text.extend(format!("{blank}[{index}]=").as_bytes());
                    text.extend(quote::value(value, charset));
                }
            }
            Value::Map(map) => {
                for (key, value) in map.list() {
                    text.push(b'[');
                    text.extend(quote::key(key, charset));
                    text.extend(b"]=");
                    text.extend(quote::value(value, charset));
                    text.push(b' ');
                }
            }
        }
        text.push(b')');
        Some(text)
    }

    /// The command that makes this variable again.
    pub fn declaration(&self, name: &[u8], charset: Charset) -> Bytes {
        let attributes = self.attributes();
        let attributes = if attributes.is_empty() {
            "-".into()
        } else {
            attributes
        };
        let mut text = [b"declare -", attributes.as_bytes(), b" ", name].concat();
        if let Some(value) = self.written(charset) {
            text.push(b'=');
            text.extend(value);
        }
        text
    }
}

impl Item {
    /// One without a subscript.
    pub fn word(value: Bytes) -> Self {
        Self {
            subscript: None,
            append: false,
            value,
        }
    }
}

/// An evaluated subscript.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Index(u64),
    Name(Bytes),
}

impl Key {
    pub fn text(&self) -> Bytes {
        match self {
            Self::Index(index) => index.to_string().into(),
            Self::Name(name) => name.clone(),
        }
    }
}

/// A variable or an element, after name references.
#[derive(Clone, Debug)]
pub struct Place {
    pub name: Bytes,
    pub key: Option<Key>,
}

/// An element of `a=(...)` after its expansions.
#[derive(Clone, Debug)]
pub struct Item {
    /// The text of the subscript, if there is one.
    pub subscript: Option<Bytes>,
    pub append: bool,
    pub value: Bytes,
}

/// Whether an expansion of these runs a command.
fn runs(parts: &[Part]) -> bool {
    parts.iter().any(|part| match part {
        Part::Command(_) | Part::Unparsed(_) | Part::Late(_) => true,
        Part::Process { .. } | Part::Raw(_) => true,
        Part::Double(parts) | Part::Arith(parts) => runs(parts),
        Part::Varying(text) => runs(&text.parts),
        Part::Param(param) => {
            let hides = matches!(&param.name, Name::Element(_, subscript) if runs(subscript));
            hides || changes_by_command(&param.op)
        }
        Part::Brace(brace) => match &**brace {
            Brace::List(words) => words.iter().any(|parts| runs(parts)),
            Brace::Numbers { .. } | Brace::Letters { .. } => false,
        },
        Part::Lit(_) | Part::Quoted(_) | Part::Tilde(_) => false,
    })
}

/// Whether an operation runs a command for the pattern, the text, or the number that it has.
fn changes_by_command(op: &Op) -> bool {
    match op {
        Op::Value | Op::Length | Op::Keys | Op::Names(_) | Op::Bad(_) | Op::Failed(_) => false,
        Op::Test { word: Word(parts), .. }
        | Op::Trim { pattern: Word(parts), .. }
        | Op::Case { pattern: Word(parts), .. } => runs(parts),
        Op::Slice { offset, length } => runs(offset) || length.as_ref().is_some_and(|length| runs(length)),
        Op::Replace { pattern, text, .. } => runs(&pattern.0) || runs(&text.0),
        // The value is a prompt, and that can have commands.
        Op::Transform(letters) => letters.contains(&b'P'),
    }
}

/// The same for the elements of an array.
pub fn any_runs(elements: &[Element]) -> bool {
    elements.iter().any(|element| match element {
        Element::Word(word) => runs(&word.0),
        Element::Keyed {
            subscript, value, ..
        } => runs(subscript) || runs(&value.0),
    })
}

/// Split `name[subscript]`. The subscript is `None` for a plain name.
pub fn split_reference(text: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let Some(open) = text.iter().position(|&b| b == b'[') else {
        return is_name(text).then_some((text, None));
    };
    let subscript = text[open + 1..].strip_suffix(b"]")?;
    (is_name(&text[..open]) && !subscript.is_empty()).then_some((&text[..open], Some(subscript)))
}

pub const CIRCULAR: &str = "circular name reference";
pub const BAD_SUBSCRIPT: &str = "bad array subscript";
pub const NEEDS_SUBSCRIPT: &str = "must use subscript when assigning associative array";

/// The name of a variable outside every function while `local -n name=name`
/// has its own. No name of a script has a NUL.
pub fn outside(name: &[u8]) -> Bytes {
    [name, b"\0"].concat()
}

impl Shell {
    /// Follow a name reference to the name of a variable, and to a subscript
    /// if the reference is to an element.
    pub fn follow(&self, name: &[u8]) -> (Bytes, Option<Bytes>) {
        let mut now = name.to_vec();
        for _ in 0..MOST_REFERENCES {
            let next = match self.variables.get(&now) {
                Some(variable) if variable.reference => variable.text(),
                _ => return (now, None),
            };
            let Some(next) = next.filter(|next| !next.is_empty()) else {
                return (now, None);
            };
            match split_reference(next) {
                Some((next, subscript)) if next == now && self.is_outside(next) => {
                    self.warn_about(name, CIRCULAR);
                    if let Some(subscript) = subscript {
                        return (outside(next), Some(subscript.to_vec()));
                    }
                    // The one outside can be a reference too.
                    now = outside(next);
                }
                Some((name, Some(subscript))) => {
                    // `local` can have made a variable of the whole name.
                    if self.variables.contains_key(next) {
                        return (next.clone(), None);
                    }
                    return (name.to_vec(), Some(subscript.to_vec()));
                }
                Some((name, None)) => now = name.to_vec(),
                None => return (now, None),
            }
        }
        self.warn_about(name, CIRCULAR);
        (Vec::new(), None)
    }

    /// The names of the variables that a script can see.
    pub fn names(&self) -> impl Iterator<Item = &Bytes> {
        self.variables.keys().filter(|name| !name.contains(&0))
    }

    fn warn_about(&self, name: &[u8], reason: &str) {
        self.error(&[b"warning: ", name, b": ", reason.as_bytes()].concat());
    }

    pub fn is_reference(&self, name: &[u8]) -> bool {
        self.variables.get(name).is_some_and(|v| v.reference)
    }

    /// The variable itself, or what the shell computes for it. A reference
    /// leads to another variable.
    pub fn with_variable<T>(&self, name: &[u8], use_it: impl FnOnce(&Variable) -> T) -> Option<T> {
        let mut variable = self.variables.get(name)?;
        let followed;
        if variable.reference {
            followed = self.follow(name).0;
            variable = self.variables.get(&followed)?;
        }
        if let Some(own) = variable.own {
            self.read.set(self.read.get() | 1 << own as u32);
        }
        Some(self.with_computed(variable, use_it))
    }

    /// What a list of all variables has for this one. Most that the shell computes have
    /// no value there until a script has asked for one.
    pub fn with_listed<T>(&self, name: &[u8], use_it: impl FnOnce(&Variable) -> T) -> Option<T> {
        let variable = self.variables.get(name)?;
        // There is none before the first pipeline has ended.
        if variable.own == Some(Own::Statuses) && self.statuses.is_empty() {
            return None;
        }
        let empty = match variable.own {
            _ if variable.reference => None,
            Some(own) if own.waits() && self.read.get() >> own as u32 & 1 == 0 => {
                Some(Value::Unset)
            }
            Some(own @ (Own::Aliases | Own::Commands)) if self.read.get() >> own as u32 & 1 == 0 => {
                Some(Value::Map(Map::default()))
            }
            Some(own @ (Own::Directories | Own::Groups)) if self.read.get() >> own as u32 & 1 == 0 => {
                Some(Value::List(BTreeMap::new()))
            }
            Some(Own::ArgumentCounts | Own::Arguments)
                if self.arguments.is_empty() && self.first_arguments.get().is_none() =>
            {
                Some(Value::List(BTreeMap::new()))
            }
            _ => None,
        };
        Some(match empty {
            None => self.with_computed(variable, use_it),
            Some(value) => use_it(&Variable {
                value,
                // It counts as a number once it has one.
                integer: variable.integer && variable.own != Some(Own::Seconds),
                ..variable.clone()
            }),
        })
    }

    /// The variable itself, or what the shell computes for it.
    pub fn with_computed<T>(&self, variable: &Variable, use_it: impl FnOnce(&Variable) -> T) -> T {
        match variable.own {
            None => use_it(variable),
            Some(own) => {
                let mut computed = Variable {
                    value: self.compute(own, &variable.value),
                    ..variable.clone()
                };
                if own == Own::Functions {
                    // Outside every function it is an array without a value.
                    computed.bare = matches!(&computed.value, Value::List(l) if l.is_empty());
                }
                use_it(&computed)
            }
        }
    }

    /// The value of a variable for an expansion or an expression. The
    /// subscript of a reference to an element is evaluated each time.
    pub fn read_value(&mut self, name: &[u8]) -> Flow<Option<Bytes>> {
        match self.variables.get(name) {
            Some(variable) if variable.reference => {}
            Some(variable) if variable.own.is_none() => return Ok(variable.text().cloned()),
            _ => return Ok(self.value(name)),
        }
        let (target, Some(subscript)) = self.follow(name) else {
            return Ok(self.value(name));
        };
        if matches!(subscript[..], [b'@' | b'*']) {
            let values = self.element_values(&target);
            return Ok((!values.is_empty()).then(|| values.join(&b' ')));
        }
        if self.deep() {
            self.error_about(name, "expression recursion level exceeded");
            return Err(self.discard());
        }
        let subscript = self.subscript_text(&target, &subscript)?;
        let key = self.read_key(&target, &subscript)?;
        Ok(key.and_then(|key| self.element(&target, &key)))
    }

    /// `HOME`, or in bash without it, the home directory of the user.
    pub fn home(&self) -> Option<Bytes> {
        let home = self.value(b"HOME");
        if home.is_some() || !self.bash {
            return home;
        }
        let name = bu_sys::owner_name(bu_sys::user_ids().0);
        let home = name.and_then(|name| bu_sys::shell::home_directory(name.as_encoded_bytes()));
        Some(home.unwrap_or_else(|| b"/".into()))
    }

    /// The value of a variable without a subscript.
    pub fn value(&self, name: &[u8]) -> Option<Bytes> {
        let Some(variable) = self.variables.get(name) else {
            return (name == b"LINENO" && !self.bash && !self.dash).then(|| self.line.to_string().into());
        };
        if variable.reference {
            let (name, subscript) = self.follow(name);
            if let Some(subscript) = subscript {
                let key = self.quiet_key(&name, &subscript)?;
                return self.element(&name, &key);
            }
            if self.is_reference(&name) {
                return None;
            }
            return self.value(&name);
        }
        match variable.own {
            None => variable.text().cloned(),
            Some(_) => self.with_variable(name, |v| v.text().cloned()).flatten(),
        }
    }

    /// The key that the subscript of a reference stands for, where the text
    /// is a number or a name.
    fn quiet_key(&self, name: &[u8], subscript: &[u8]) -> Option<Key> {
        if self.is_map(name) {
            return Some(Key::Name(subscript.to_vec()));
        }
        let text = std::str::from_utf8(subscript).ok()?;
        let index = match text.parse() {
            Ok(index) => index,
            Err(_) => std::str::from_utf8(&self.value(subscript)?)
                .ok()?
                .parse()
                .ok()?,
        };
        self.index(name, index).map(Key::Index)
    }

    pub fn is_map(&self, name: &[u8]) -> bool {
        self.with_variable(name, |v| matches!(v.value, Value::Map(_)))
            .unwrap_or(false)
    }

    /// The place of an index, which counts from the end when it is negative.
    pub fn index(&self, name: &[u8], index: i64) -> Option<u64> {
        if let Ok(index) = u64::try_from(index) {
            return Some(index);
        }
        let end = self.with_variable(name, |v| match &v.value {
            Value::List(list) => list.last_key_value().map_or(0, |(last, _)| last + 1),
            Value::Text(_) => 1,
            _ => 0,
        });
        end.unwrap_or(0).checked_sub(index.unsigned_abs())
    }

    /// The value of an element.
    pub fn element(&self, name: &[u8], key: &Key) -> Option<Bytes> {
        self.with_variable(name, |v| match (&v.value, key) {
            (Value::List(list), Key::Index(index)) => list.get(index).cloned(),
            (Value::Map(map), Key::Name(key)) => map.get(key).cloned(),
            (Value::Text(text), Key::Index(0)) => Some(text.clone()),
            _ => None,
        })
        .flatten()
    }

    /// The elements of an array with their keys. Another variable is an array
    /// of one.
    pub fn elements(&self, name: &[u8]) -> Vec<(Key, Bytes)> {
        let list = self.with_variable(name, |v| match &v.value {
            Value::Unset => Vec::new(),
            Value::Text(text) => vec![(Key::Index(0), text.clone())],
            Value::List(list) => list
                .iter()
                .map(|(&index, value)| (Key::Index(index), value.clone()))
                .collect(),
            Value::Map(map) => map
                .list()
                .into_iter()
                .map(|(key, value)| (Key::Name(key.clone()), value.clone()))
                .collect(),
        });
        list.unwrap_or_default()
    }

    /// The values alone.
    pub fn element_values(&self, name: &[u8]) -> Vec<Bytes> {
        self.with_variable(name, |v| match &v.value {
            Value::Unset => Vec::new(),
            Value::Text(text) => vec![text.clone()],
            Value::List(list) => list.values().cloned().collect(),
            Value::Map(map) => map.list().into_iter().map(|(_, v)| v.clone()).collect(),
        })
        .unwrap_or_default()
    }

    pub fn element_count(&self, name: &[u8]) -> usize {
        self.with_variable(name, |v| match &v.value {
            Value::Unset => 0,
            Value::Text(_) => 1,
            Value::List(list) => list.len(),
            Value::Map(map) => map.entries.len(),
        })
        .unwrap_or(0)
    }

    /// What the shell computes for one of its own variables.
    fn compute(&self, own: Own, stored: &Value) -> Value {
        let text = |text: String| Value::Text(text.into());
        let list = |list: Vec<Bytes>| Value::List((0..).zip(list).collect());
        let now = || SystemTime::now().duration_since(UNIX_EPOCH);
        let now = || now().unwrap_or_default();
        match own {
            Own::Aliases => {
                let mut map = Map::default();
                for (name, value) in &self.aliases {
                    map.insert(name.clone(), value.clone());
                }
                Value::Map(map)
            }
            Own::Argument0 => Value::Text(self.name.clone()),
            Own::ArgumentCounts => {
                let counts = self.argument_stack().map(Vec::len);
                list(counts.map(|count| count.to_string().into()).collect())
            }
            Own::Arguments => list(self.argument_stack().flatten().cloned().collect()),
            Own::BashOptions => Value::Text(self.toggles.names()),
            Own::Command => Value::Text(self.running_command()),
            Own::CallLines => list(self.call_lines()),
            Own::Commands => {
                let mut map = Map::default();
                for (name, (path, ..)) in &self.hashed {
                    map.insert(name.clone(), path.clone());
                }
                Value::Map(map)
            }
            Own::Directories => list(self.directory_stack().into()),
            Own::EpochRealTime => {
                let now = now();
                let time = format!("{}.{:06}", now.as_secs(), now.subsec_micros());
                text(self.numbers().text(&time))
            }
            Own::EpochSeconds => text(now().as_secs().to_string()),
            Own::Functions => list(self.call_names()),
            Own::Groups => {
                let mut groups = bu_sys::privilege::groups().unwrap_or_default();
                // Measured: the shell's own group comes first, also when the system leaves it out.
                let own = bu_sys::real_gid();
                match groups.iter().position(|&group| group == own) {
                    Some(place) => groups.swap(0, place),
                    None => groups.insert(0, own),
                }
                list(groups.iter().map(|g| g.to_string().into()).collect())
            }
            Own::HistoryNumber => text(
                self.history_number(self.interactive && !self.runs_typed)
                    .to_string(),
            ),
            Own::Line => text(self.line.to_string()),
            Own::LastWord => Value::Text(self.last_word.clone()),
            Own::Options => Value::Text(option_names(self)),
            Own::Process => text(std::process::id().to_string()),
            Own::Random => {
                // The multiplier and the modulus of Park and Miller's minimal
                // standard generator, CACM 31(10), 1988.
                let next = self.random.get() * 48271 % 0x7fff_ffff;
                self.random.set(next);
                text((next >> 16 & 0x7fff).to_string())
            }
            Own::Seconds => text(self.seconds().to_string()),
            Own::Sources => list(self.call_sources()),
            Own::StrongRandom => {
                let mut bytes = [0; 4];
                match bu_sys::random_bytes(&mut bytes) {
                    Ok(_) => text(u32::from_ne_bytes(bytes).to_string()),
                    Err(_) => stored.clone(),
                }
            }
            Own::Statuses => list(
                self.statuses
                    .iter()
                    .map(|status| status.to_string().into())
                    .collect(),
            ),
            Own::WordBreaks => stored.clone(),
            Own::Subshell => text((self.subshells - usize::from(self.outside)).to_string()),
        }
    }

    /// Set the state behind one of the shell's own variables. Most take no
    /// value.
    fn set_own(&mut self, own: Own, value: &[u8]) {
        let number = || std::str::from_utf8(value).ok().and_then(|t| t.parse().ok());
        match own {
            Own::Random => {
                let seed: i64 = number().unwrap_or(0);
                self.random.set(seed.rem_euclid(0x7fff_fffe) as u64 + 1);
            }
            Own::Seconds => self.start_seconds(number().unwrap_or(0)),
            Own::Argument0 => {
                let name = std::mem::replace(&mut self.name, value.to_vec());
                self.script.get_or_insert(name);
                self.invoked = None;
            }
            _ => {}
        }
    }

    /// Set an alias, or where a command is.
    fn put_meaning(&mut self, own: Own, name: Bytes, value: Bytes) {
        if own == Own::Commands {
            if !value.contains(&b'/') || !self.refuses(&value) {
                self.hashed.insert(name, (value, 0, true));
            }
        } else if builtins::is_alias_name(&name) {
            self.aliases.insert(name, value);
        } else {
            let subject = [b"`", &name[..], b"'"].concat();
            self.error_about(&subject, "invalid alias name");
        }
    }

    /// The same for a word that the shell has expanded already. With
    /// `assoc_expand_once`, the subscript of an associative array stays.
    pub fn given_subscript(&mut self, name: &[u8], text: &[u8]) -> Flow<Bytes> {
        if self.toggles.is(Toggle::ExpandOnce) && self.is_map(name) {
            return Ok(text.to_vec());
        }
        self.subscript_text(name, text)
    }

    /// The text of a subscript in a string such as the operand of `unset`,
    /// with its parameters expanded. A command in it does not run, because
    /// the text can come from anywhere.
    pub fn subscript_text(&mut self, name: &[u8], text: &[u8]) -> Flow<Bytes> {
        if !text.iter().any(|b| b"$`\"'\\".contains(b)) {
            return Ok(text.to_vec());
        }
        let mut input = Input::fragment([text, b"]"].concat(), self.line);
        let parts = Parser::new(&mut input, self).whole_subscript();
        match parts.filter(|parts| !runs(parts)) {
            Some(parts) => self.expand_subscript_of(name, &parts),
            None if self.is_map(name) => Ok(text.to_vec()),
            None => {
                self.error_about(&[name, b"[", text, b"]"].concat(), BAD_SUBSCRIPT);
                Err(self.abort())
            }
        }
    }

    /// Evaluate the text of a subscript for the variable of a name that is
    /// not a reference.
    pub fn key(&mut self, name: &[u8], subscript: &[u8]) -> Flow<Key> {
        let key = self.key_or_message(name, subscript)?;
        key.ok_or_else(|| self.abort())
    }
    /// The same, or nothing after the message that no element can have this subscript.
    pub fn key_or_message(&mut self, name: &[u8], subscript: &[u8]) -> Flow<Option<Key>> {
        let bad = |shell: &mut Self| {
            let subject = [name, b"[", subscript, b"]"].concat();
            shell.error_about(&subject, BAD_SUBSCRIPT);
            Ok(None)
        };
        if self.is_map(name) {
            if subscript.is_empty() {
                return bad(self);
            }
            return Ok(Some(Key::Name(subscript.to_vec())));
        }
        let every = matches!(subscript, b"@" | b"*");
        if every || subscript.trim_ascii().is_empty() && !self.bash {
            return bad(self);
        }
        let index = self.evaluate_text(subscript, b"")?;
        match self.index(name, index) {
            Some(index) => Ok(Some(Key::Index(index))),
            None => bad(self),
        }
    }

    /// Evaluate an arithmetic expression, or end the command after a message.
    pub fn evaluate_text(&mut self, text: &[u8], command: &[u8]) -> Flow<i64> {
        if let Some(number) = std::str::from_utf8(text).ok().and_then(arith::plain_number) {
            return Ok(number);
        }
        arith::evaluate(text, self).map_err(|message| {
            let wrong = self.bash && !message.is_empty() && !message.ends_with(arith::UNBOUND);
            match self.arithmetic_error(&message, command) {
                Unwind::Discard => self.restart(),
                Unwind::Abort if wrong => self.restart(),
                unwind => unwind,
            }
        })
    }

    /// Write the message of an expression that failed, unless it is empty.
    pub fn arithmetic_error(&mut self, message: &[u8], command: &[u8]) -> Unwind {
        if message.is_empty() {
            return self.fail_part();
        }
        let prefix = if command.is_empty() {
            Vec::new()
        } else {
            [command, b": "].concat()
        };
        if message.ends_with(arith::UNBOUND) {
            self.error(message);
            return self.fail_expansion();
        }
        self.error(&[&prefix[..], message].concat());
        self.discard()
    }

    /// The place that a name and the text of its subscript stand for.
    pub fn place(&mut self, name: &[u8], subscript: Option<&[u8]>) -> Flow<Place> {
        let (name, own) = if self.is_reference(name) {
            self.follow(name)
        } else {
            (name.to_vec(), None)
        };
        let key = match (subscript, own) {
            (Some(subscript), _) => Some(self.key(&name, subscript)?),
            (None, Some(own)) => {
                let text = self.subscript_text(&name, &own)?;
                Some(self.key(&name, &text)?)
            }
            (None, None) => None,
        };
        Ok(Place { name, key })
    }

    /// The place of a string such as `a[1]`, or nothing if it is not one.
    pub fn place_of(&mut self, text: &[u8]) -> Flow<Option<Place>> {
        let Some((name, subscript)) = split_reference(text) else {
            return Ok(None);
        };
        let Some(subscript) = subscript.filter(|_| self.bash) else {
            let known = subscript.is_none();
            return Ok(if known {
                Some(self.place(name, None)?)
            } else {
                None
            });
        };
        let real = self.follow(name).0;
        let subscript = self.given_subscript(&real, subscript)?;
        self.place(name, Some(&subscript)).map(Some)
    }

    pub fn place_value(&self, place: &Place) -> Option<Bytes> {
        match &place.key {
            Some(key) => self.element(&place.name, key),
            None => self.value(&place.name),
        }
    }

    /// Set a variable or an element. An assignment to a read-only one, or an
    /// expression that is not valid, writes a message. The error then is what
    /// ends the command.
    pub fn put(&mut self, place: &Place, value: Bytes, append: bool) -> Flow {
        let name = &place.name;
        if !self.can_change(name) {
            return Err(self.abort());
        }
        if place.key.is_some() && self.is_reference(name) {
            self.error(b"`': not a valid identifier");
            return Err(self.abort());
        }
        // An element does not get the attribute, as it has no way out.
        let all = self.option(Opt::AllExport) && place.key.is_none();
        let (integer, letters, own) = self
            .variables
            .get(name)
            .map_or((false, None, None), |v| (v.integer, v.letters, v.own));
        if let Some(own) = own {
            if let (Own::Directories, Some(Key::Index(index))) = (own, &place.key) {
                self.put_directory(*index, &value, append);
            }
            if let Own::Aliases | Own::Commands = own {
                let old = self.place_value(place).filter(|_| append);
                let value = [old.unwrap_or_default(), value].concat();
                let name = place.key.as_ref().map_or_else(|| b"0".to_vec(), Key::text);
                self.put_meaning(own, name, value);
                return Ok(());
            }
            self.set_own(own, &value);
            if own != Own::Argument0 {
                self.read.set(self.read.get() | 1 << own as u32);
            }
            if own != Own::WordBreaks {
                return Ok(());
            }
        }
        let mut value = value;
        if integer {
            let mut number = self.evaluate_text(&value, b"")?;
            if append {
                let old = self.place_value(place).unwrap_or_default();
                number = number.wrapping_add(self.evaluate_text(&old, b"")?);
            }
            value = number.to_string().into();
        }
        let append = append && !integer;
        if letters.is_some() && append {
            let old = self.place_value(place).unwrap_or_default();
            value = [old, value].concat();
        }
        if let Some(letters) = letters {
            value = operations::with_letters(&value, letters, self.charset());
        }
        let append = append && letters.is_none();
        let set = |old: &mut Bytes| {
            if append {
                old.extend(&value);
            } else {
                *old = value;
            }
        };
        let variable = self.variable(name);
        variable.export |= all;
        variable.bare = false;
        variable.inherited = false;
        match (&mut variable.value, &place.key) {
            (Value::List(list), None) => set(list.entry(0).or_default()),
            (Value::List(list), Some(Key::Index(index))) => set(list.entry(*index).or_default()),
            (Value::Map(map), key) => {
                let key = key.as_ref().map_or_else(|| b"0".to_vec(), Key::text);
                let mut text = map.get(&key).cloned().unwrap_or_default();
                set(&mut text);
                map.insert(key, text);
            }
            (Value::Text(text), None) => set(text),
            (old, None) => {
                let mut text = Vec::new();
                set(&mut text);
                *old = Value::Text(text);
            }
            (_, Some(key)) => {
                variable.make_array(false);
                variable.bare = false;
                if let (Value::List(list), Key::Index(index)) = (&mut variable.value, key) {
                    set(list.entry(*index).or_default());
                }
            }
        }
        if name == b"PATH" {
            self.hashed.clear();
        }
        if name == b"POSIXLY_CORRECT" && self.bash && !self.for_program {
            options::turn_posix(self, true);
        }
        if name == b"OPTIND" {
            // The next `getopts` starts over, even at the same number.
            self.getopts.1 = 0;
            if self.dash {
                let value = self.value(name).unwrap_or_default();
                crate::dash::restart_getopts(self, &value)?;
            }
        }
        if name == b"BASH_XTRACEFD" && self.bash && !self.for_program {
            let value = self.value(name);
            self.move_trace(value.as_deref());
        }
        self.notice(name);
        Ok(())
    }

    /// Act as the bash of this level did.
    pub fn set_level(&mut self, level: u8) {
        self.level = level;
        self.toggles.set_level(level);
    }

    /// Whether the shell acts as the bash of this level did, or as an older one.
    pub fn acts_as(&self, level: u8) -> bool {
        self.level <= level
    }

    /// Follow a variable that has a new value, or none.
    pub fn notice(&mut self, name: &[u8]) {
        // One before the name of a program is for that program.
        let own = self.bash && !self.for_program;
        match name {
            b"HISTSIZE" | b"HISTFILESIZE" if own => self.follow_history(name),
            b"MAIL" | b"MAILPATH" if self.interactive => self.learn_mail(name),
            b"GLOBIGNORE" if self.bash && !self.option(Opt::Privileged) => {
                self.ignored_names = self.value(name);
                if self
                    .ignored_names
                    .as_ref()
                    .is_none_or(|own| !own.is_empty())
                {
                    let on = self.ignored_names.is_some();
                    self.toggles.set(Toggle::DotGlob, on);
                }
            }
            b"BASH_COMPAT" if own => {
                let text = self.value(name).unwrap_or_default();
                let level = match text[..] {
                    [] => Some(LEVEL),
                    [a, b'.', b] | [a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
                        Some((a - b'0') * 10 + b - b'0')
                    }
                    _ => None,
                };
                let level = level.filter(|level| LEVELS.contains(level));
                self.set_level(level.unwrap_or(LEVEL));
                if level.is_none() {
                    let subject = [b"BASH_COMPAT: ", &text[..]].concat();
                    self.error_about(&subject, "compatibility value out of range");
                }
            }
            _ => {}
        }
    }

    /// Whether a variable can change. If it is read-only, that is written.
    pub fn can_change(&self, name: &[u8]) -> bool {
        let readonly = self.variables.get(name).is_some_and(|v| v.readonly);
        if readonly {
            let dash = "is read only";
            self.error_about(name, if self.dash { dash } else { "readonly variable" });
        }
        !readonly && !name.is_empty()
    }

    /// Give a name reference its target, in the letters that `-u` and the like
    /// ask for.
    pub fn put_target(&mut self, name: &[u8], target: Bytes) -> Flow {
        if !self.can_change(name) {
            return Err(self.abort());
        }
        let charset = self.charset();
        let variable = self.variable(name);
        variable.value = Value::Text(match variable.letters {
            Some(letters) => operations::with_letters(&target, letters, charset),
            None => target,
        });
        Ok(())
    }

    /// Set a variable. An assignment to a read-only one ends a script.
    pub fn assign(&mut self, name: &[u8], value: Bytes) -> Flow {
        let all = self.option(Opt::AllExport);
        // Most assignments change the text of a variable without attributes.
        if let Some(variable) = self.variables.get_mut(name).filter(|v| v.is_plain()) {
            let watched = matches!(
                name,
                b"PATH"
                    | b"POSIXLY_CORRECT"
                    | b"OPTIND"
                    | b"BASH_XTRACEFD"
                    | b"HISTSIZE"
                    | b"HISTFILESIZE"
                    | b"GLOBIGNORE"
                    | b"BASH_COMPAT"
                    | b"MAIL"
                    | b"MAILPATH"
            );
            if !watched {
                variable.export |= all;
                variable.bare = false;
                variable.inherited = false;
                variable.value = Value::Text(value);
                return Ok(());
            }
        }
        if self.is_reference(name) {
            let (target, subscript) = self.follow(name);
            if subscript.is_none() && target == name {
                // It has no target yet, and this is it.
                return self.put_target(name, value);
            }
            let place = self.place(name, None)?;
            return self.put(&place, value, false);
        }
        let place = Place {
            name: name.to_vec(),
            key: None,
        };
        self.put(&place, value, false)
    }

    /// The same for a built-in, which goes on after an error.
    pub fn try_assign(&mut self, name: &[u8], value: Bytes) -> Flow<bool> {
        let status = self.status;
        let result = self.assign(name, value);
        self.went_on(result, status)
    }

    /// Whether an assignment of a built-in worked. After an error it goes on
    /// with the status from before, unless the shell ends.
    pub fn went_on(&mut self, result: Flow, status: i32) -> Flow<bool> {
        if let Err(unwind @ (Unwind::Exit | Unwind::Restart)) = result {
            return Err(unwind);
        }
        self.status = status;
        Ok(result.is_ok())
    }

    /// Give an array its elements, or add them to those that it has.
    pub fn put_array(&mut self, name: &[u8], items: Vec<Item>, append: bool) -> Flow {
        if !self.can_change(name) {
            return Err(self.abort());
        }
        // A reference that is to nothing yet turns into the array.
        if self.is_reference(name) {
            self.warn_about(name, "removing nameref attribute");
            self.variable(name).reference = false;
        }
        let variable = self.variable(name);
        match variable.own {
            None => {}
            Some(Own::Directories) => return self.put_directories(&items, append),
            // The names that are there already stay.
            Some(Own::Aliases | Own::Commands) => return self.put_map(name, items),
            Some(_) => return Ok(()),
        }
        variable.make_array(false);
        variable.bare = false;
        if !append {
            variable.value = match variable.value {
                Value::Map(_) => Value::Map(Map::default()),
                _ => Value::List(BTreeMap::new()),
            };
        }
        let is_map = matches!(variable.value, Value::Map(_));
        let plain = !variable.integer && variable.letters.is_none();
        if is_map {
            return self.put_map(name, items);
        }
        let mut next = match &variable.value {
            Value::List(list) => list.last_key_value().map_or(0, |(last, _)| last + 1),
            _ => 0,
        };
        if plain && items.iter().all(|item| item.subscript.is_none()) {
            if let Value::List(list) = &mut variable.value {
                list.extend((next..).zip(items.into_iter().map(|item| item.value)));
            }
            self.notice(name);
            return Ok(());
        }
        for item in items {
            if let Some(subscript) = &item.subscript {
                if self.bash && subscript.is_empty() {
                    let subject = [b"[]=", &item.value[..]].concat();
                    self.error_about(&subject, BAD_SUBSCRIPT);
                    continue;
                }
                match self.key(name, subscript)? {
                    Key::Index(index) => next = index,
                    Key::Name(_) => {}
                }
            }
            let place = Place {
                name: name.to_vec(),
                key: Some(Key::Index(next)),
            };
            self.put(&place, item.value, item.append)?;
            next = next.saturating_add(1);
        }
        Ok(())
    }

    fn put_map(&mut self, name: &[u8], items: Vec<Item>) -> Flow {
        let place = |shell: &mut Self, key: Bytes, value, append| {
            let key = Some(Key::Name(key));
            let name = name.to_vec();
            shell.put(&Place { name, key }, value, append)
        };
        // Without subscripts, each key comes before its value.
        if items.first().is_some_and(|item| item.subscript.is_none()) {
            let mut words = items.into_iter();
            while let Some(key) = words.next() {
                if key.value.is_empty() {
                    self.error_about(&[name, b"[]"].concat(), BAD_SUBSCRIPT);
                    return Err(self.abort());
                }
                let value = words.next().map(|item| item.value).unwrap_or_default();
                place(self, key.value, value, false)?;
            }
            return Ok(());
        }
        for item in items {
            match item.subscript {
                Some(key) if key.is_empty() => {
                    self.error_about(&[name, b"[]"].concat(), BAD_SUBSCRIPT);
                    return Err(self.abort());
                }
                Some(key) => place(self, key, item.value, item.append)?,
                None => {
                    let subject = [name, b": ", &item.value[..]].concat();
                    self.error_about(&subject, NEEDS_SUBSCRIPT);
                }
            }
        }
        Ok(())
    }

    /// Remove an element. The shell's own variables keep theirs.
    pub fn remove_element(&mut self, place: &Place) {
        let Some(variable) = self.variables.get_mut(&place.name) else {
            return;
        };
        match (&mut variable.value, &place.key) {
            (Value::List(list), Some(Key::Index(index))) => drop(list.remove(index)),
            (Value::Map(map), Some(Key::Name(key))) => drop(map.entries.remove(key)),
            _ => {}
        }
        self.notice(&place.name);
    }

    /// The exported variables as environment entries.
    pub fn environment(&self) -> Vec<CString> {
        let exported = self.exported().into_iter();
        let exported =
            exported.filter_map(|(name, value)| CString::new([name, b"=", &value].concat()).ok());
        let functions = self.functions.iter().filter(|(_, f)| f.export);
        let functions = functions.filter_map(|(name, function)| {
            let body = self.function_body(function)?;
            let name = [b"BASH_FUNC_", &name[..], b"%%=() "].concat();
            CString::new([name, body].concat()).ok()
        });
        let foreign = self.foreign.iter().cloned();
        let mut entries: Vec<_> = exported.chain(functions).chain(foreign).collect();
        entries.sort_unstable();
        entries
    }
}
