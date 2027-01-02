//! The values of the script language: Vim's reference manual, eval.txt, variables.
use super::{
    cycles,
    functions::{Body, Function},
    jobs::{Channel, Job},
    vim9, Result,
};
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
    rc::{Rc, Weak},
};

pub(crate) const FLOAT_NUMBER: &str = "E805: Using a Float as a Number";
pub(crate) const FLOAT_REST: &str = "E804: Cannot use '%' with Float";
pub(crate) const LIST_NUMBER: &str = "E745: Using a List as a Number";
const LIST_TEXT: &str = "E730: Using a List as a String";
const DICT_NUMBER: &str = "E728: Using a Dictionary as a Number";
const DICT_TEXT: &str = "E731: Using a Dictionary as a String";
const FUNCTION_NUMBER: &str = "E703: Using a Funcref as a Number";
const FUNCTION_TEXT: &str = "E729: Using a Funcref as a String";
const LIST_FLOAT: &str = "E893: Using a List as a Float";
const DICT_FLOAT: &str = "E894: Using a Dictionary as a Float";
const FUNCTION_FLOAT: &str = "E891: Using a Funcref as a Float";
const TEXT_FLOAT: &str = "E892: Using a String as a Float";
const BOOLEAN_FLOAT: &str = "E362: Using a boolean value as a Float";
const SPECIAL_FLOAT: &str = "E907: Using a special value as a Float";
const ONLY_LISTS: &str = "E691: Can only compare List with List";
const NO_LISTS: &str = "E692: Invalid operation for List";
const ONLY_DICTS: &str = "E735: Can only compare Dictionary with Dictionary";
const NO_DICTS: &str = "E736: Invalid operation for Dictionary";
const NO_FUNCTIONS: &str = "E694: Invalid operation for Funcrefs";
pub(crate) const BLOB_NUMBER: &str = "E974: Using a Blob as a Number";
pub(crate) const BLOB_TEXT: &str = "E976: Using a Blob as a String";
const JOB_NUMBER: &str = "E910: Using a Job as a Number";
const JOB_FLOAT: &str = "E911: Using a Job as a Float";
const CHANNEL_NUMBER: &str = "E913: Using a Channel as a Number";
const CHANNEL_FLOAT: &str = "E914: Using a Channel as a Float";
const BLOB_FLOAT: &str = "E975: Using a Blob as a Float";
const ONLY_BLOBS: &str = "E977: Can only compare Blob with Blob";
pub(crate) const NO_BLOBS: &str = "E978: Invalid operation for Blob";
const ALIAS: &str = "E1403: Type alias cannot be used as a value";
const DEEP: &str = "E724: Variable nested too deep for displaying";
const DEEP_COPY: &str = "E698: Variable nested too deep for making a copy";
pub(crate) const FIXED: &str = "E741: Value is locked:";
pub(crate) const CONSTANT: &str = "E742: Cannot change value";
pub(crate) const TOO_LARGE: &str = "E1510: Value too large";
/// How deep values are that are copied or shown.
const DEPTH: usize = 100;
/// How deep those are that are compared, or that JSON has.
pub(crate) const MOST_NESTED: usize = 1000;
/// The most bytes that the text of values has.
const MOST_BYTES: usize = 1 << 30;
/// The most items that a list gets at once.
const MOST_ITEMS: usize = 50_000_000;

thread_local! {
    /// Whether the commands that run now are of Vim9 script.
    static PLAIN: Cell<bool> = const { Cell::new(false) };
    /// The value that is not what was wanted, for the message.
    static WRONG: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}
pub(crate) fn say_plainly(on: bool) {
    PLAIN.set(on);
}
pub(crate) fn is_plain() -> bool {
    PLAIN.get()
}
/// The errors of Vim9 script that show the value.
const TEXT_IS_NO_NUMBER: &str = "E1030: Using a String as a Number:";
const TEXT_IS_NO_TRUTH: &str = "E1135: Using a String as a Bool:";
const NUMBER_IS_NO_TRUTH: &str = "E1023: Using a Number as a Bool:";
pub(crate) const NO_LINE: &str = "E1209: Invalid value for a line number:";
/// An error that shows a value.
pub(crate) fn wrong<T>(error: &'static str, text: &[u8]) -> Result<T> {
    WRONG.set(text.to_vec());
    Err(error)
}
/// What such an error shows after its text.
pub(crate) fn wrong_value(error: &str) -> Option<Vec<u8>> {
    match error {
        NUMBER_IS_NO_TRUTH => Some(WRONG.take()),
        TEXT_IS_NO_NUMBER | TEXT_IS_NO_TRUTH | NO_LINE => {
            Some([b"\"", &WRONG.take()[..], b"\""].concat())
        }
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Value {
    Number(i64),
    Float(f64),
    Text(Vec<u8>),
    List(Rc<List>),
    Dict(Rc<Dict>),
    Function(Rc<Callee>),
    Special(Special),
    Blob(Rc<Blob>),
    /// A program that was started, and a channel: None is no program and no channel.
    Job(Option<Rc<Job>>),
    Channel(Option<Rc<Channel>>),
    /// What Vim9 script has besides: an object, a class, and a name for a type.
    Object(Option<Rc<vim9::Object>>),
    Class(Option<Rc<vim9::Class>>),
    Alias(Rc<vim9::Alias>),
}
use Value::{Float, Number, Text};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Special {
    False,
    True,
    None,
    Null,
}

/// The items of a list or of a dictionary, which all that have it share.
#[derive(Debug, Default)]
pub(crate) struct Shared<T: Default + Items> {
    pub items: RefCell<T>,
    /// Whether :lockvar or :const keeps items from coming and going, and from changing.
    pub locked: Cell<bool>,
    pub fixed: Cell<bool>,
    /// The items for which `fixed` is the other way round, because they were locked or unlocked
    /// one by one. That of a list has its place for a key, with the highest byte first.
    kept: RefCell<Option<Box<BTreeSet<Vec<u8>>>>>,
    /// Whether reduce() goes through the items, so that none can come or go.
    held: Cell<bool>,
    /// Whether `locked` is only for as long as a function goes through the items.
    busy: Cell<bool>,
    /// Whether sort() or uniq() compares the items, so that nothing about them changes.
    still: Cell<bool>,
    /// Whether `cycles` looks after it.
    known: Cell<bool>,
    /// Which item each :for that goes through a list has next, if there is one.
    nexts: RefCell<Vec<Weak<Cell<Option<usize>>>>>,
    /// The type that Vim9 script declared the items with, and whether it is a null there.
    item: RefCell<Option<Rc<vim9::Type>>>,
    null: Cell<bool>,
}
/// What a command or a function is about to do to a list, a dictionary, or a blob.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Change<'a> {
    /// The item at a place, or with a key, gets another value.
    At(usize),
    Key(&'a [u8]),
    /// Items come, go, or change their places.
    Items,
    /// Items come after the last one while others change.
    Growth,
}
pub(crate) type List = Shared<Vec<Value>>;
pub(crate) type Dict = Shared<BTreeMap<Vec<u8>, Value>>;
pub(crate) type Blob = Shared<Vec<u8>>;

pub(crate) trait Items: Default + Sized {
    fn give(&mut self, to: &mut Vec<Value>);
    /// One that can be a part of what it holds.
    fn known(_: &Rc<Shared<Self>>) -> Option<cycles::Known> {
        None
    }
}
impl Items for Vec<Value> {
    fn give(&mut self, to: &mut Vec<Value>) {
        to.append(self);
    }
    fn known(list: &Rc<List>) -> Option<cycles::Known> {
        Some(cycles::Known::List(Rc::downgrade(list)))
    }
}
impl Items for BTreeMap<Vec<u8>, Value> {
    fn give(&mut self, to: &mut Vec<Value>) {
        to.extend(std::mem::take(self).into_values());
    }
    fn known(dict: &Rc<Dict>) -> Option<cycles::Known> {
        Some(cycles::Known::Dict(Rc::downgrade(dict)))
    }
}
impl Items for Vec<u8> {
    fn give(&mut self, _: &mut Vec<Value>) {}
}
impl List {
    /// A place for a :for, which follows its item when others come or go. Vim's reference manual,
    /// :for: the current item can be removed without effect.
    pub fn follow(&self) -> Rc<Cell<Option<usize>>> {
        let next = Rc::new(Cell::new(Some(0)));
        let mut nexts = self.nexts.borrow_mut();
        nexts.retain(|next| next.strong_count() > 0);
        nexts.push(Rc::downgrade(&next));
        next
    }
    /// Whether the item at a place stays as it is.
    pub fn fixes_at(&self, at: usize) -> bool {
        self.fixes_place(at)
    }
    /// The items have the places of others. `from` has the old place of each, or None for one
    /// that was not there. A lock and the next item of a :for go with an item.
    pub fn reordered(&self, from: &[Option<usize>]) {
        if let Some(kept) = self.kept.borrow_mut().as_mut() {
            let old = std::mem::take(&mut **kept);
            let new = from.iter().enumerate().filter_map(|(at, from)| {
                let same = from.is_some_and(|from| old.contains(&list_key(from)));
                same.then(|| list_key(at))
            });
            **kept = new.collect();
        }
        for next in self.nexts.borrow().iter().filter_map(Weak::upgrade) {
            let Some(at) = next.get() else { continue };
            // The one after it has the turn of one that went away.
            let place =
                |wanted: &dyn Fn(usize) -> bool| from.iter().position(|f| f.is_some_and(wanted));
            let now = place(&|from| from == at).or_else(|| place(&|from| from > at));
            next.set(Some(now.unwrap_or(from.len())));
        }
    }
    /// Some items at a place gave way to others.
    pub fn moved(&self, at: usize, gone: usize, new: usize) {
        if let Some(kept) = self.kept.borrow_mut().as_mut() {
            let places = std::mem::take(&mut **kept).into_iter();
            let places = places.map(|key| place_in(&key));
            let left = places.filter(|&place| place < at || place >= at + gone);
            let moved = left.map(|place| {
                if place < at {
                    place
                } else {
                    place - gone + new
                }
            });
            **kept = moved.map(list_key).collect();
        }
        for next in self.nexts.borrow().iter().filter_map(Weak::upgrade) {
            next.set(next.get().map(|next| match next {
                next if next >= at + gone => next - gone + new,
                next => next.min(at),
            }));
        }
    }
}
/// What stands for a place of a list where one item of it is locked.
pub(crate) fn list_key(at: usize) -> Vec<u8> {
    at.to_be_bytes().to_vec()
}
fn place_in(key: &[u8]) -> usize {
    key.iter().fold(0, |n, b| n << 8 | usize::from(*b))
}
/// One value can be in another a million deep, which goes away without a call for each: a list
/// or a dictionary here, a function below, and an object as if its variables were a list.
impl<T: Default + Items> Drop for Shared<T> {
    fn drop(&mut self) {
        let mut left = Vec::new();
        self.items.get_mut().give(&mut left);
        let_go(left);
    }
}
impl Drop for Callee {
    fn drop(&mut self) {
        let last = self
            .function
            .as_ref()
            .is_some_and(|own| Rc::strong_count(own) == 1);
        if last || !self.given.is_empty() || self.own.is_some() {
            let mut left = Vec::new();
            self.give(&mut left);
            let_go(left);
        }
    }
}
impl Callee {
    /// The same function with the dictionary that it was found in.
    pub fn found_in(&self, own: Rc<Dict>, boxed: bool) -> Self {
        let mut callee = self.clone();
        (callee.own, callee.loose) = (Some(own), true);
        callee.boxed |= boxed;
        callee
    }
    /// Hand over what only this one holds.
    fn give(&mut self, to: &mut Vec<Value>) {
        to.append(&mut self.given);
        to.extend(self.own.take().map(Value::Dict));
        let Some(function) = self.function.take().and_then(Rc::into_inner) else {
            return;
        };
        if let Body::Nine(closure) = function.body {
            vim9::end_closure(closure, to);
        }
        let mut around = function.outer.and_then(Rc::into_inner);
        while let Some(frame) = around {
            around = frame.end(to);
        }
    }
}
/// Let go of values, and of all that only they hold, one after the other.
fn let_go(mut left: Vec<Value>) {
    while let Some(value) = left.pop() {
        match value {
            Value::List(list) => {
                if let Some(mut list) = Rc::into_inner(list) {
                    list.items.get_mut().give(&mut left);
                }
            }
            Value::Dict(dict) => {
                if let Some(mut dict) = Rc::into_inner(dict) {
                    dict.items.get_mut().give(&mut left);
                }
            }
            Value::Function(callee) => {
                if let Some(mut callee) = Rc::into_inner(callee) {
                    callee.give(&mut left);
                }
            }
            Value::Object(Some(object)) => {
                if let Some(object) = Rc::into_inner(object) {
                    left.append(&mut object.fields.take());
                }
            }
            _ => {}
        }
    }
}
impl<T: Default + Items> Shared<T> {
    /// The type of the items, if a script declared it.
    pub fn item(&self) -> Option<Rc<vim9::Type>> {
        self.item.borrow().clone()
    }
    /// Say what the items are, and find out if that is new. That they can be anything says
    /// nothing.
    pub fn declare(&self, item: &Rc<vim9::Type>) -> bool {
        let mut own = self.item.borrow_mut();
        let free = own.as_ref().is_none_or(|own| own.is_open());
        let new = free && !(own.is_some() && item.is_open());
        let new = new && !matches!(**item, vim9::Type::Unknown);
        if new {
            *own = Some(item.clone());
        }
        new
    }
    /// The type of the items and that of the first of some new ones that can't be one. Whatever
    /// puts a value into a list or a dictionary asks this before it does, unless the compiler
    /// knows the answer.
    pub fn refuses<'v>(
        &self,
        new: impl IntoIterator<Item = &'v Value>,
    ) -> Option<(Rc<vim9::Type>, vim9::Type)> {
        let item = self.item.borrow();
        let item = item.as_ref().filter(|item| !item.is_open())?;
        let wrong = new.into_iter().find(|value| !item.admits(value))?;
        Some((item.clone(), vim9::Type::of(wrong)))
    }
    /// The items can be of any type again.
    pub fn free(&self) {
        *self.item.borrow_mut() = None;
    }
    pub fn is_null(&self) -> bool {
        self.null.get()
    }
    fn no_items() -> Rc<Self> {
        let none = Self::new(T::default());
        none.null.set(true);
        none
    }
    pub fn new(items: T) -> Rc<Self> {
        Rc::new(Self {
            items: RefCell::new(items),
            locked: Cell::new(false),
            fixed: Cell::new(false),
            kept: RefCell::default(),
            held: Cell::new(false),
            busy: Cell::new(false),
            still: Cell::new(false),
            known: Cell::new(false),
            nexts: RefCell::default(),
            item: RefCell::default(),
            null: Cell::new(false),
        })
    }
    /// The one place that says whether something may change. Whatever writes to a list, a
    /// dictionary, a blob, or a variable asks here before it does.
    pub fn allows(&self, change: Change) -> Result<()> {
        // For reduce() only the items stay, and their values can change. Measured.
        match (self.held.get(), change) {
            _ if self.still.get() => Err(FIXED),
            (true, Change::Items | Change::Growth) => Err(CONSTANT),
            (_, Change::Items) if self.locked.get() => Err(FIXED),
            // Measured: items come so to a list that :lockvar keeps, but not while a function
            // of a script runs for each. Vim lets them come then, and can go on for ever.
            (_, Change::Growth) if self.busy.get() && self.locked.get() => Err(FIXED),
            (_, Change::At(at)) if self.fixes_place(at) => Err(FIXED),
            (_, Change::Key(key)) if self.fixes(key) => Err(FIXED),
            _ => Ok(()),
        }
    }
    /// Hand over all the items, for `cycles`. Returns how many lists or dictionaries it took
    /// them from: none if something looks at them now.
    pub fn empty(&self, to: &mut Vec<Value>) -> usize {
        let Ok(mut items) = self.items.try_borrow_mut() else {
            return 0;
        };
        std::mem::take(&mut *items).give(to);
        1
    }
    fn fixes_place(&self, at: usize) -> bool {
        let same = self.kept.borrow().is_none();
        match same {
            true => self.fixed.get(),
            false => self.fixes(&list_key(at)),
        }
    }
    /// Some values become items. One that holds others can hold this one too, which only
    /// `cycles` finds then.
    pub fn takes<'v>(self: &Rc<Self>, new: impl IntoIterator<Item = &'v Value>) {
        if self.known.get() || !new.into_iter().any(Value::holds) {
            return;
        }
        self.known.set(true);
        T::known(self).into_iter().for_each(cycles::know);
    }
    /// Whether an item stays as it is.
    pub fn fixes(&self, key: &[u8]) -> bool {
        let other = self.kept.borrow();
        self.fixed.get() ^ other.as_ref().is_some_and(|kept| kept.contains(key))
    }
    /// Lock or unlock one item.
    pub fn fix(&self, key: &[u8], on: bool) {
        if self.fixes(key) == on {
            return;
        }
        let mut kept = self.kept.borrow_mut();
        let kept = kept.get_or_insert_default();
        if !kept.remove(key) {
            kept.insert(key.to_vec());
        }
    }
    /// Forget the lock of an item that goes away.
    pub fn loosen(&self, key: &[u8]) {
        if let Some(kept) = &mut *self.kept.borrow_mut() {
            kept.remove(key);
        }
    }
    fn fix_all(&self, on: bool) {
        self.fixed.set(on);
        self.kept.take();
    }
}

/// Keeps items from coming and going while a function of a script runs for each of them.
/// Measured: for filter(), map(), and the like they are locked, which :unlockvar ends.
pub(crate) struct Held<'a>(&'a Cell<bool>, bool, &'a Cell<bool>, bool);
impl<'a> Held<'a> {
    pub fn new<T: Default + Items>(shared: &'a Shared<T>, whole: bool) -> Self {
        let cell = if whole { &shared.held } else { &shared.locked };
        let before = cell.replace(true);
        let busy = shared.busy.get();
        shared.busy.set(busy || !whole && !before);
        Self(cell, before, &shared.busy, busy)
    }
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
        self.2.set(self.3);
    }
}

/// Keeps all about the items as it is while sort() or uniq() compares them, whatever
/// :unlockvar says meanwhile.
pub(crate) struct Still<'a>(&'a Cell<bool>);
impl<'a> Still<'a> {
    pub fn new(list: &'a List) -> Self {
        list.still.set(true);
        Self(&list.still)
    }
}
impl Drop for Still<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// What a variable holds that can be called: Vim's reference manual, Funcref and Partial.
#[derive(Clone, Debug)]
pub(crate) struct Callee {
    /// Whether a script of the sandbox made it, so that it runs there whoever calls it.
    pub boxed: bool,
    /// The name by which it is found when it is called, or that of one without a name.
    pub name: Vec<u8>,
    pub function: Option<Rc<Function>>,
    /// The first arguments, and the dictionary that is "self".
    pub given: Vec<Value>,
    pub own: Option<Rc<Dict>>,
    /// Whether that is only the dictionary that it was found in. In another one it gets that.
    pub loose: bool,
}

impl Special {
    /// Whether it is v:true or v:false.
    pub fn is_truth(self) -> bool {
        matches!(self, Special::True | Special::False)
    }
}
impl From<bool> for Value {
    fn from(on: bool) -> Self {
        Number(on.into())
    }
}
impl Value {
    pub fn no_list() -> Self {
        Value::List(List::no_items())
    }
    pub fn no_dict() -> Self {
        Value::Dict(Dict::no_items())
    }
    pub fn no_blob() -> Self {
        Value::Blob(Blob::no_items())
    }
    /// Whether it is one of the nulls of Vim9 script. One that got items is none any more.
    pub fn is_null(&self) -> bool {
        match self {
            Value::List(list) => list.is_null() && list.items.borrow().is_empty(),
            Value::Dict(dict) => dict.is_null() && dict.items.borrow().is_empty(),
            Value::Blob(bytes) => bytes.is_null() && bytes.items.borrow().is_empty(),
            Value::Function(callee) => callee.name.is_empty(),
            Value::Special(special) => !special.is_truth(),
            Value::Object(object) => object.is_none(),
            Value::Class(class) => class.is_none(),
            Value::Job(job) => job.is_none(),
            Value::Channel(channel) => channel.is_none(),
            _ => false,
        }
    }
    /// A constant for one more use. What can change is another one each time.
    pub fn fresh(&self) -> Self {
        match self {
            Value::List(list) if list.is_null() => Self::no_list(),
            Value::Dict(dict) if dict.is_null() => Self::no_dict(),
            Value::Blob(bytes) if bytes.is_null() => Self::no_blob(),
            value => value.copy(),
        }
    }
    /// v:true or v:false.
    pub fn from_truth(on: bool) -> Self {
        Value::Special(if on { Special::True } else { Special::False })
    }
}
impl From<usize> for Value {
    fn from(n: usize) -> Self {
        Number(n as i64)
    }
}
impl From<&[u8]> for Value {
    fn from(text: &[u8]) -> Self {
        Text(text.to_vec())
    }
}
impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Self {
        crate::memory::takes(items.len());
        Value::List(Shared::new(items))
    }
}
/// The bytes of a blob, which is another kind of value than a text with the same ones.
pub(crate) fn blob(bytes: Vec<u8>) -> Value {
    Value::Blob(Shared::new(bytes))
}
impl From<BTreeMap<Vec<u8>, Value>> for Value {
    fn from(items: BTreeMap<Vec<u8>, Value>) -> Self {
        Value::Dict(Shared::new(items))
    }
}

/// Fail if a text or a list that a script asks for has more than there is room for.
pub(crate) fn fits(size: usize) -> Result<()> {
    crate::memory::takes(size);
    match size > MOST_BYTES {
        true => Err(TOO_LARGE),
        false => Ok(()),
    }
}
/// The same for the items of a list.
pub(crate) fn fits_items(count: usize) -> Result<()> {
    crate::memory::takes(count);
    match count > MOST_ITEMS {
        true => Err(TOO_LARGE),
        false => Ok(()),
    }
}
/// How many steps scripts take before the editor looks again whether they are still wanted.
const OFTEN: i64 = 1 << 10;
thread_local! {
    /// How many are left until then. All that runs has this one count, so that loops in loops,
    /// functions that call each other, and walks over data can't go on without a look.
    static LEFT: Cell<i64> = const { Cell::new(OFTEN) };
}
/// Count the turn of a loop, a call, or an item of a walk over data. Returns whether it is time
/// for a look.
#[inline(always)]
pub(crate) fn step() -> bool {
    let left = LEFT.get() - 1;
    LEFT.set(left);
    left <= 0 && again()
}
/// Start the count anew.
#[cold]
#[inline(never)]
fn again() -> bool {
    LEFT.set(OFTEN);
    #[cfg(test)]
    LOOKS.set(LOOKS.get() + 1);
    true
}
#[cfg(test)]
thread_local! {
    /// How many times it was time.
    pub(crate) static LOOKS: Cell<usize> = const { Cell::new(0) };
}
/// Count what can't end with an error: the next step looks if this was much.
#[inline(always)]
pub(crate) fn count_step() {
    LEFT.set(LEFT.get() - 1);
}
/// Count an item of a walk over data, and look when it is time.
pub(crate) fn walk_step() -> Result<()> {
    match step() {
        true => still_wanted(),
        false => Ok(()),
    }
}

/// Fail after Ctrl-C. Whatever goes over the items of a value asks this, because a script can
/// make one that has no end.
pub(crate) fn still_wanted() -> Result<()> {
    match crate::interrupted() {
        true => Err("Interrupted"),
        false if crate::memory::is_full() => Err(crate::memory::FULL),
        false => Ok(()),
    }
}

/// The same for a text that something writes piece by piece, before `more` bytes of it.
pub(crate) fn room(out: &[u8], more: usize) -> Result<()> {
    fits(out.len().saturating_add(more))?;
    still_wanted()
}
/// How many bytes or items something writes before it asks again.
pub(crate) const PIECE: usize = 4096;

/// The place that a number of a script means among so many items: one below 0 counts from the
/// end, and can come before the first.
pub(crate) fn counted(n: i64, length: usize) -> i64 {
    match n < 0 {
        true => n.saturating_add(length as i64),
        false => n,
    }
}
/// The items from one place up to another one with it, as far as there are any: Vim's reference
/// manual, expr-[:].
pub(crate) fn between(from: i64, to: i64, length: usize) -> Range<usize> {
    let limit = |n: i64| n.clamp(0, length as i64) as usize;
    let start = limit(counted(from, length));
    start..limit(counted(to, length).saturating_add(1)).max(start)
}

/// The number that a text starts with, or 0.
pub(crate) fn number_of(text: &[u8]) -> i64 {
    let (sign, digits) = match text.strip_prefix(b"-") {
        Some(digits) => (-1, digits),
        None => (1, text),
    };
    sign * constant(&mut &digits[..]).unwrap_or(0)
}

impl Value {
    pub fn number(&self) -> Result<i64> {
        Ok(match self {
            Number(n) => *n,
            Float(_) => return Err(FLOAT_NUMBER),
            Text(text) if PLAIN.get() => return wrong(TEXT_IS_NO_NUMBER, text),
            Text(text) => number_of(text),
            Value::Special(special) => (*special == Special::True).into(),
            Value::List(_) => return Err(LIST_NUMBER),
            Value::Dict(_) => return Err(DICT_NUMBER),
            Value::Function(_) => return Err(FUNCTION_NUMBER),
            Value::Blob(_) => return Err(BLOB_NUMBER),
            Value::Job(_) => return Err(JOB_NUMBER),
            Value::Channel(_) => return Err(CHANNEL_NUMBER),
            Value::Object(_) => return Err("E1320: Using an Object as a Number"),
            Value::Class(_) => return Err("E1319: Using a Class as a Number"),
            Value::Alias(_) => return Err(ALIAS),
        })
    }
    /// The number of an item. Measured: a value that is no text is no text first.
    pub(crate) fn index(&self) -> Result<i64> {
        match self {
            Number(_) | Float(_) | Text(_) | Value::Special(_) => self.number(),
            other => other.text().map(|_| 0),
        }
    }
    pub fn text(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Number(n) => n.to_string().into_bytes(),
            Float(x) => shown(*x).into_bytes(),
            Text(text) => text.clone(),
            Value::Special(special) => special.name().into(),
            Value::List(_) => return Err(LIST_TEXT),
            Value::Dict(_) => return Err(DICT_TEXT),
            Value::Function(_) => return Err(FUNCTION_TEXT),
            Value::Blob(_) => return Err(BLOB_TEXT),
            Value::Job(job) => job
                .as_ref()
                .map_or(b"no process".to_vec(), |job| job.text()),
            Value::Channel(channel) => {
                let text = channel.as_ref().map(|channel| channel.text());
                text.unwrap_or(b"channel fail".to_vec())
            }
            Value::Object(_) => return Err("E1324: Using an Object as a String"),
            Value::Class(_) => return Err("E1323: Using a Class as a String"),
            Value::Alias(_) => return Err(ALIAS),
        })
    }
    pub fn float(&self) -> Result<f64> {
        match self {
            Float(x) => Ok(*x),
            Value::List(_) => Err(LIST_FLOAT),
            Value::Dict(_) => Err(DICT_FLOAT),
            Value::Function(_) => Err(FUNCTION_FLOAT),
            Value::Blob(_) => Err(BLOB_FLOAT),
            Value::Job(_) => Err(JOB_FLOAT),
            Value::Channel(_) => Err(CHANNEL_FLOAT),
            Value::Object(_) => Err("E1321: Using an Object as a Float"),
            Value::Class(_) => Err("E1320: Using a Class as a Float"),
            other => Ok(other.number()? as f64),
        }
    }
    /// The number that a comparison with a floating-point number has for it.
    pub fn as_float(&self) -> Result<f64> {
        match self {
            Text(_) => Err(TEXT_FLOAT),
            Value::Special(Special::True | Special::False) => Err(BOOLEAN_FLOAT),
            Value::Special(_) => Err(SPECIAL_FLOAT),
            other => other.float(),
        }
    }
    /// What a message calls a value of this kind.
    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Number(_) => "number",
            Float(_) => "float",
            Text(_) => "string",
            Value::List(_) => "list",
            Value::Dict(_) => "dict",
            Value::Function(_) => "func",
            Value::Blob(_) => "blob",
            Value::Job(_) => "job",
            Value::Channel(_) => "channel",
            Value::Special(Special::True | Special::False) => "bool",
            Value::Special(_) => "special",
            Value::Object(_) => "object",
            Value::Class(class) => match class {
                Some(class) if class.is_enum() => "enum",
                _ => "class",
            },
            Value::Alias(_) => "typealias",
        }
    }
    pub fn is_true(&self) -> Result<bool> {
        if PLAIN.get() {
            return self.truth();
        }
        Ok(self.number()? != 0)
    }
    /// Whether a value is true where Vim9 script wants a truth.
    pub fn truth(&self) -> Result<bool> {
        match self {
            Value::Special(special) => Ok(*special == Special::True),
            Number(n @ (0 | 1)) => Ok(*n == 1),
            Number(n) => wrong(NUMBER_IS_NO_TRUTH, n.to_string().as_bytes()),
            Text(text) => wrong(TEXT_IS_NO_TRUTH, text),
            other => other.number().map(|n| n != 0),
        }
    }
    /// Whether it is more than nothing: Vim's reference manual, falsy-operator.
    pub fn is_something(&self) -> bool {
        match self {
            Number(n) => *n != 0,
            Float(x) => *x != 0.0,
            Text(text) => !text.is_empty(),
            Value::List(list) => !list.items.borrow().is_empty(),
            Value::Dict(dict) => !dict.items.borrow().is_empty(),
            Value::Function(_) => true,
            Value::Special(special) => *special == Special::True,
            Value::Blob(blob) => !blob.items.borrow().is_empty(),
            Value::Job(job) => job.as_ref().is_some_and(|job| job.status() == "run"),
            Value::Channel(channel) => channel
                .as_ref()
                .is_some_and(|channel| channel.status() != "closed"),
            Value::Object(object) => object.is_some(),
            Value::Class(class) => class.is_some(),
            Value::Alias(_) => true,
        }
    }
    /// Whether :lockvar keeps its items from changing.
    pub fn is_locked(&self) -> bool {
        match self {
            Value::List(list) => list.locked.get(),
            Value::Dict(dict) => dict.locked.get(),
            Value::Blob(blob) => blob.locked.get(),
            _ => false,
        }
    }
    /// The number that type() has for it.
    pub fn kind(&self) -> i64 {
        match self {
            Number(_) => 0,
            Text(_) => 1,
            Value::Function(_) => 2,
            Value::List(_) => 3,
            Value::Dict(_) => 4,
            Float(_) => 5,
            Value::Special(Special::True | Special::False) => 6,
            Value::Special(_) => 7,
            Value::Job(_) => 8,
            Value::Channel(_) => 9,
            Value::Blob(_) => 10,
            Value::Class(Some(class)) if class.is_enum() => 15,
            Value::Class(_) => 12,
            Value::Object(Some(object)) if object.class.is_enum() => 16,
            Value::Object(_) => 13,
            Value::Alias(_) => 14,
        }
    }

    /// The sum, the difference, the product, the quotient, or the remainder of two values: a
    /// floating-point number if one of them is.
    pub fn with(&self, sign: u8, other: &Value) -> Result<Value> {
        if let (Value::List(a), Value::List(b), b'+') = (self, other, sign) {
            let (a, b) = (a.items.borrow(), b.items.borrow());
            fits_items(a.len().saturating_add(b.len()))?;
            return Ok(a.iter().chain(b.iter()).cloned().collect::<Vec<_>>().into());
        }
        if let (Value::Blob(a), Value::Blob(b), b'+') = (self, other, sign) {
            let (a, b) = (a.items.borrow(), b.items.borrow());
            fits(a.len().saturating_add(b.len()))?;
            return Ok(blob([&a[..], &b[..]].concat()));
        }
        if let (Float(_), _) | (_, Float(_)) = (self, other) {
            if sign == b'%' {
                return Err(FLOAT_REST);
            }
            if !matches!(other, Float(_)) {
                // Measured: what is no number is named as if there were no point.
                other.number()?;
            }
            if !matches!(self, Float(_)) {
                self.number()?;
            }
            let (a, b) = (self.float()?, other.float()?);
            return Ok(Float(match sign {
                b'+' => a + b,
                b'-' => a - b,
                b'*' => a * b,
                _ => a / b,
            }));
        }
        let (a, b) = (self.number()?, other.number()?);
        // Vim's reference manual, expr-/: a division by 0 has the largest number.
        Ok(Number(match (sign, b) {
            (b'+', _) => a.wrapping_add(b),
            (b'-', _) => a.wrapping_sub(b),
            (b'*', _) => a.wrapping_mul(b),
            (b'/', 0) if a == 0 => i64::MIN,
            (b'/', 0) if a < 0 => -i64::MAX,
            (b'/', 0) => i64::MAX,
            // Measured: the number below 0 that has none above 0 gets the largest one.
            (b'/', -1) => a.saturating_neg(),
            (b'/', _) => a.wrapping_div(b),
            (_, 0) => 0,
            _ => a.wrapping_rem(b),
        }))
    }

    /// Put the items of another list, or the bytes of another blob, after those that are there.
    /// Whoever else has the list sees that. None if these are not two of a kind.
    pub fn may_grow(&self, more: &Value) -> Option<Result<()>> {
        Some(match (self, more) {
            (Value::List(list), Value::List(more)) => list.allows(Change::Items).and_then(|()| {
                let more = more.items.borrow();
                fits_items(list.items.borrow().len().saturating_add(more.len()))?;
                crate::texts::accepts(&**list, more.iter())
            }),
            (Value::Blob(bytes), Value::Blob(more)) => bytes.allows(Change::Items).and_then(|()| {
                let count = more.items.borrow().len();
                fits(bytes.items.borrow().len().saturating_add(count))
            }),
            _ => return None,
        })
    }
    pub fn grow(self, more: &Value) -> Result<Value> {
        self.may_grow(more).unwrap_or(Ok(()))?;
        match (&self, more) {
            (Value::List(list), Value::List(more)) => {
                let new = more.items.borrow().clone();
                list.takes(&new);
                list.items.borrow_mut().extend(new);
            }
            (Value::Blob(bytes), Value::Blob(more)) => {
                let new = more.items.borrow().clone();
                bytes.items.borrow_mut().extend(new);
            }
            _ => {}
        }
        Ok(self)
    }

    /// Whether two values are the same one, or for those that nobody shares, equal.
    pub fn is(&self, other: &Value, any_case: bool) -> Result<bool> {
        Ok(match (self, other) {
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
            (Value::Dict(a), Value::Dict(b)) => Rc::ptr_eq(a, b),
            (Value::Blob(a), Value::Blob(b)) => Rc::ptr_eq(a, b),
            (Value::Object(Some(a)), Value::Object(Some(b))) => Rc::ptr_eq(a, b),
            _ => self.kind() == other.kind() && self.equals(other, any_case)?,
        })
    }
    /// Whether two values are equal, for == and for items: those of two kinds are not.
    fn equals(&self, other: &Value, any_case: bool) -> Result<bool> {
        self.equal(other, any_case, 0, &mut HashSet::new())
    }
    /// Each pair of lists or dictionaries is compared once, though it can be in many others,
    /// or in itself: `seen` has those that are done or on the way.
    fn equal(
        &self,
        other: &Value,
        any_case: bool,
        depth: usize,
        seen: &mut HashSet<[*const (); 2]>,
    ) -> Result<bool> {
        if depth > MOST_NESTED {
            // Measured: what is deeper than that counts as equal.
            return Ok(true);
        }
        if let (Some(a), Some(b)) = (self.place(), other.place()) {
            if a == b || !seen.insert([a, b]) {
                return Ok(true);
            }
            still_wanted()?;
        }
        Ok(match (self, other) {
            (Value::List(a), Value::List(b)) => {
                let (a, b) = (a.items.borrow(), b.items.borrow());
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (a, b) in a.iter().zip(b.iter()) {
                    if a.kind() != b.kind() || !a.equal(b, any_case, depth + 1, seen)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Value::Dict(a), Value::Dict(b)) => {
                let (a, b) = (a.items.borrow(), b.items.borrow());
                if a.len() != b.len() {
                    return Ok(false);
                }
                for ((key, a), (other, b)) in a.iter().zip(b.iter()) {
                    let same = key == other && a.kind() == b.kind();
                    if !same || !a.equal(b, any_case, depth + 1, seen)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Value::Function(a), Value::Function(b)) => {
                let own = match (&a.own, &b.own) {
                    (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                };
                a.name == b.name && a.given.len() == b.given.len() && own
            }
            (Value::Blob(a), Value::Blob(b)) => *a.items.borrow() == *b.items.borrow(),
            (Value::Job(a), Value::Job(b)) => {
                a.as_ref().map(Rc::as_ptr) == b.as_ref().map(Rc::as_ptr)
            }
            (Value::Channel(a), Value::Channel(b)) => {
                a.as_ref().map(Rc::as_ptr) == b.as_ref().map(Rc::as_ptr)
            }
            (Value::Object(Some(a)), Value::Object(Some(b))) => {
                let (one, two) = (a.fields.borrow(), b.fields.borrow());
                if !Rc::ptr_eq(&a.class, &b.class) || a.class.is_enum() && !Rc::ptr_eq(a, b) {
                    return Ok(false);
                }
                for (a, b) in one.iter().zip(two.iter()) {
                    if a.kind() != b.kind() || !a.equal(b, any_case, depth + 1, seen)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Value::Object(a), Value::Object(b)) => a.is_none() && b.is_none(),
            (Value::Class(a), Value::Class(b)) => match (a, b) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            },
            (a, b) => a.compare(b"==", b, any_case)?,
        })
    }
    /// What a comparison with a sign of eval.txt, expr4, says, but for the ones with patterns.
    pub fn compare(&self, sign: &[u8], other: &Value, any_case: bool) -> Result<bool> {
        let equal = matches!(sign, b"==" | b"!=");
        let null = |value: &Value| matches!(value, Value::Special(Special::Null));
        if equal && null(self) != null(other) {
            // Measured: a number that is 0 equals v:null, and nothing else does.
            let other = if null(self) { other } else { self };
            let same = match other {
                Number(n) => *n == 0,
                Float(x) => *x == 0.0,
                _ => false,
            };
            return Ok(same == (sign == b"=="));
        }
        let order = match (self, other) {
            (Value::Object(_) | Value::Class(_), _) | (_, Value::Object(_) | Value::Class(_)) => {
                if !equal {
                    let class = matches!(self, Value::Class(_));
                    return Err(match class {
                        true => "E1426: Invalid operation for Class",
                        false => "E1425: Invalid operation for Object",
                    });
                }
                let same = self.kind() == other.kind() && self.equals(other, any_case)?;
                return Ok(same == (sign == b"=="));
            }
            (Value::Blob(_), _) | (_, Value::Blob(_)) => {
                return match self.kind() == other.kind() {
                    false => Err(ONLY_BLOBS),
                    true if !equal => Err(NO_BLOBS),
                    true => Ok(self.equals(other, any_case)? == (sign == b"==")),
                };
            }
            (Value::List(_), _) | (_, Value::List(_)) => {
                return match self.kind() == other.kind() {
                    false => Err(ONLY_LISTS),
                    true if !equal => Err(NO_LISTS),
                    true => Ok(self.equals(other, any_case)? == (sign == b"==")),
                };
            }
            (Value::Dict(_), _) | (_, Value::Dict(_)) => {
                return match self.kind() == other.kind() {
                    false => Err(ONLY_DICTS),
                    true if !equal => Err(NO_DICTS),
                    true => Ok(self.equals(other, any_case)? == (sign == b"==")),
                };
            }
            (Value::Function(_), _) | (_, Value::Function(_)) => {
                let same = self.kind() == other.kind();
                return match equal {
                    false => Err(NO_FUNCTIONS),
                    true => Ok((same && self.equals(other, any_case)?) == (sign == b"==")),
                };
            }
            (Value::Job(_), Value::Job(_)) | (Value::Channel(_), Value::Channel(_)) if equal => {
                return Ok(self.equals(other, any_case)? == (sign == b"=="));
            }
            (Text(a), Text(b)) if any_case => folded(a).cmp(&folded(b)),
            (Text(a), Text(b)) => a.cmp(b),
            (Value::Special(a), Value::Special(b)) => a.name().cmp(b.name()),
            (Value::Special(_), Text(_)) | (Text(_), Value::Special(_)) => {
                let (a, b) = (Text(self.text()?), Text(other.text()?));
                return a.compare(sign, &b, any_case);
            }
            (Float(_), _) | (_, Float(_)) => {
                let order = self.as_float()?.partial_cmp(&other.as_float()?);
                // What is not a number is only different.
                return Ok(order.map_or(sign == b"!=", |order| holds(sign, order)));
            }
            _ => self.number()?.cmp(&other.number()?),
        };
        Ok(holds(sign, order))
    }

    /// Whether other values can be in it, or in what it calls.
    pub fn holds(&self) -> bool {
        matches!(
            self,
            Value::List(_) | Value::Dict(_) | Value::Function(_) | Value::Object(Some(_))
        )
    }
    /// Another value with the same items.
    pub fn copy(&self) -> Value {
        match self {
            Value::List(list) => list.items.borrow().clone().into(),
            Value::Dict(dict) => dict.items.borrow().clone().into(),
            Value::Blob(bytes) => blob(bytes.items.borrow().clone()),
            other => other.clone(),
        }
    }
    /// Another value with copies of all that are in it. With `apart`, one that is in two places
    /// is two in the copy: Vim's reference manual, deepcopy(), noref.
    pub fn deep_copy(&self, apart: bool) -> Result<Value> {
        self.copied(0, &mut (!apart).then(HashMap::new))
    }
    /// `done` has the copies that are there already, by what they are of. Measured: a list that
    /// is in two places, or in itself, is one list in the copy too.
    fn copied(&self, depth: usize, done: &mut Option<HashMap<*const (), Value>>) -> Result<Value> {
        if depth > DEPTH {
            return Err(DEEP_COPY);
        }
        let Some(here) = self.place() else {
            return Ok(self.clone());
        };
        if let Some(copy) = done.as_ref().and_then(|done| done.get(&here)) {
            return Ok(copy.clone());
        }
        still_wanted()?;
        let mut keep = |copy: &Value| {
            if let Some(done) = done.as_mut() {
                done.insert(here, copy.clone());
            }
        };
        match self {
            Value::List(list) => {
                let copy = List::new(Vec::new());
                keep(&Value::List(copy.clone()));
                for item in list.items.borrow().iter() {
                    let item = item.copied(depth + 1, done)?;
                    copy.takes([&item]);
                    copy.items.borrow_mut().push(item);
                }
                Ok(Value::List(copy))
            }
            Value::Dict(dict) => {
                let copy = Dict::new(BTreeMap::new());
                keep(&Value::Dict(copy.clone()));
                for (key, item) in dict.items.borrow().iter() {
                    let item = item.copied(depth + 1, done)?;
                    copy.takes([&item]);
                    copy.items.borrow_mut().insert(key.clone(), item);
                }
                Ok(Value::Dict(copy))
            }
            // Measured: one in two places is two in the copy whatever the caller says.
            Value::Blob(bytes) => Ok(blob(bytes.items.borrow().clone())),
            other => Ok(other.clone()),
        }
    }
    /// Which list or dictionary it is, if it is one.
    pub fn place(&self) -> Option<*const ()> {
        match self {
            Value::List(list) => Some(Rc::as_ptr(list).cast()),
            Value::Dict(dict) => Some(Rc::as_ptr(dict).cast()),
            Value::Blob(blob) => Some(Rc::as_ptr(blob).cast()),
            Value::Object(Some(object)) => Some(Rc::as_ptr(object).cast()),
            _ => None,
        }
    }

    /// The text that string() makes, which is an expression with this value.
    pub fn written(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(true, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
    /// The text that :echo shows: a text without its quotation marks.
    pub fn echoed(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(false, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
    /// The text that goes into the buffer. Measured: a list or a dictionary there, which is an
    /// item of a list or the value of a mapping, has the text of string().
    pub fn laid(&self) -> Result<Vec<u8>> {
        match self {
            Value::List(_) | Value::Dict(_) | Value::Blob(_) => self.written(),
            value => value.text(),
        }
    }
    /// The same, with each item of a list on a line of its own.
    pub fn lines_laid(&self) -> Result<Vec<u8>> {
        let Value::List(list) = self else {
            return self.laid();
        };
        let mut all = Vec::new();
        for item in list.items.borrow().iter() {
            let item = item.laid()?;
            room(&all, item.len())?;
            all.extend(item);
            all.push(b'\n');
        }
        Ok(all)
    }
    pub(crate) fn write(
        &self,
        quotes: bool,
        above: &mut Vec<*const ()>,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if above.len() > DEPTH {
            return Err(DEEP);
        }
        if self.place().is_some() {
            // One list can be in another many times, and that in the next, so that the text of
            // a few of them has no end.
            room(out, 0)?;
        }
        match self {
            Text(text) if quotes => quote(text, out)?,
            Value::List(list) => {
                let here = Rc::as_ptr(list).cast();
                if above.contains(&here) {
                    out.extend(b"[...]");
                    return Ok(());
                }
                above.push(here);
                out.push(b'[');
                for (i, item) in list.items.borrow().iter().enumerate() {
                    if i % PIECE == PIECE - 1 {
                        room(out, 0)?;
                    }
                    out.extend(if i > 0 { &b", "[..] } else { b"" });
                    item.write(true, above, out)?;
                }
                out.push(b']');
                above.pop();
            }
            Value::Dict(dict) => {
                let here = Rc::as_ptr(dict).cast();
                if above.contains(&here) {
                    out.extend(b"{...}");
                    return Ok(());
                }
                above.push(here);
                out.push(b'{');
                for (i, (key, item)) in dict.items.borrow().iter().enumerate() {
                    if i % PIECE == PIECE - 1 {
                        room(out, 0)?;
                    }
                    out.extend(if i > 0 { &b", "[..] } else { b"" });
                    quote(key, out)?;
                    out.extend(b": ");
                    item.write(true, above, out)?;
                }
                out.push(b'}');
                above.pop();
            }
            Value::Function(callee) => {
                let named = !callee.name.starts_with(b"<lambda>");
                let bound = !callee.given.is_empty() || callee.own.is_some();
                let whole = quotes || bound || !named;
                if !whole {
                    out.extend(&callee.name);
                    return Ok(());
                }
                out.extend(b"function(");
                // Measured: funcref() names one that every script sees with its scope.
                let global = callee.function.is_some()
                    && callee.name.first().is_some_and(u8::is_ascii_uppercase)
                    && !callee.name.contains(&b'#');
                quote(
                    &[if global { b"g:" } else { &b""[..] }, &callee.name].concat(),
                    out,
                )?;
                if !callee.given.is_empty() {
                    out.extend(b", ");
                    Value::from(callee.given.clone()).write(true, above, out)?;
                }
                if let Some(own) = &callee.own {
                    out.extend(b", ");
                    Value::Dict(own.clone()).write(true, above, out)?;
                }
                out.push(b')');
            }
            Value::Blob(blob) => {
                out.extend(b"0z");
                const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
                let bytes = blob.items.borrow();
                for (n, part) in bytes.chunks(PIECE).enumerate() {
                    room(out, 3 * part.len())?;
                    for (at, b) in part.iter().enumerate() {
                        if at % 4 == 0 && n + at > 0 {
                            out.push(b'.');
                        }
                        let [high, low] = [b >> 4, b & 15].map(|n| DIGITS[usize::from(n)]);
                        out.extend([high, low]);
                    }
                }
            }
            Value::Object(object) => {
                let here = object.as_ref().map(|object| Rc::as_ptr(object).cast());
                if here.is_some_and(|here| above.contains(&here)) {
                    out.extend(b"{...}");
                    return Ok(());
                }
                above.extend(here);
                vim9::write_object(object.as_deref(), quotes, above, out)?;
                above.truncate(above.len() - usize::from(here.is_some()));
            }
            Value::Class(class) => vim9::write_class(class.as_deref(), out),
            Value::Alias(alias) => out.extend(&alias.name),
            other => out.extend(other.text()?),
        }
        Ok(())
    }

    /// Lock what a variable holds, or unlock it, so many levels deep. This goes level by level,
    /// so that each list and dictionary has its turn once, with the most levels below it.
    pub fn lock(&self, on: bool, depth: usize) -> Result<()> {
        let (mut level, mut seen) = (vec![self.clone()], HashSet::new());
        for left in (0..depth).rev() {
            let mut next = Vec::new();
            for value in level {
                if !value.place().is_some_and(|place| seen.insert(place)) {
                    continue;
                }
                still_wanted()?;
                match &value {
                    Value::List(list) => {
                        list.locked.set(on);
                        if left > 0 {
                            list.fix_all(on);
                            next.extend(list.items.borrow().iter().cloned());
                        }
                    }
                    Value::Dict(dict) => {
                        dict.locked.set(on);
                        if left > 0 {
                            dict.fix_all(on);
                            next.extend(dict.items.borrow().values().cloned());
                        }
                    }
                    Value::Blob(blob) => {
                        blob.locked.set(on);
                        blob.fixed.set(on);
                    }
                    _ => {}
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        Ok(())
    }
}

impl Special {
    fn name(self) -> &'static str {
        // Vim9 script has them without v: in all texts.
        if PLAIN.get() {
            return match self {
                Special::False => "false",
                Special::True => "true",
                Special::None => "v:none",
                Special::Null => "null",
            };
        }
        match self {
            Special::False => "v:false",
            Special::True => "v:true",
            Special::None => "v:none",
            Special::Null => "v:null",
        }
    }
}

pub(crate) fn folded(text: &[u8]) -> Vec<u8> {
    match text.is_ascii() {
        true => text.to_ascii_lowercase(),
        false => String::from_utf8_lossy(text).to_lowercase().into(),
    }
}

fn quote(text: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.push(b'\'');
    for part in text.chunks(PIECE) {
        if text.len() > PIECE {
            room(out, part.len())?;
        }
        for &b in part {
            out.push(b);
            if b == b'\'' {
                out.push(b);
            }
        }
    }
    out.push(b'\'');
    Ok(())
}

fn holds(sign: &[u8], order: Ordering) -> bool {
    match sign {
        b"==" => order.is_eq(),
        b"!=" => order.is_ne(),
        b">=" => order.is_ge(),
        b"<=" => order.is_le(),
        b">" => order.is_gt(),
        _ => order.is_lt(),
    }
}

/// A floating-point number with six digits after the point, but no zeros at the end past the
/// first. Vim's reference manual, floating-point-precision, and measured.
fn shown(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string().to_lowercase();
    }
    let short = |text: &str| {
        let text = text.trim_end_matches('0');
        let last = if text.ends_with('.') { "0" } else { "" };
        format!("{text}{last}")
    };
    if x == 0.0 || (0.001..1e7).contains(&x.abs()) {
        return short(&format!("{x:.6}"));
    }
    let text = format!("{x:.6e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    format!("{}e{power}", short(digits))
}

/// How long the floating-point number is that a text starts with, or None if it is none:
/// digits, a point, digits, and perhaps an exponent. Vim's reference manual,
/// floating-point-format, and measured: with a letter or another point after it, it is none.
pub(crate) fn float_length(s: &[u8]) -> Option<usize> {
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let point = digits(0);
    if point == 0 || s.get(point) != Some(&b'.') || digits(point + 1) == 0 {
        return None;
    }
    let mut end = point + 1 + digits(point + 1);
    if let Some(b'e' | b'E') = s.get(end) {
        let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let power = s.get(end + 1 + sign).map_or(0, |_| digits(end + 1 + sign));
        end += usize::from(power > 0) * (1 + sign + power);
    }
    let after = s.get(end);
    after
        .is_none_or(|b| !b.is_ascii_alphabetic() && *b != b'.')
        .then_some(end)
}
pub(crate) fn parsed(s: &[u8]) -> f64 {
    let text = std::str::from_utf8(s).unwrap_or_default();
    text.parse().unwrap_or(0.0)
}

/// A number of a script: decimal, or hexadecimal, octal, and binary with their prefixes.
pub(crate) fn constant(s: &mut &[u8]) -> Option<i64> {
    let (radix, start) = match s {
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, 2),
        [b'0', b'b' | b'B', b'0' | b'1', ..] => (2, 2),
        [b'0', b'o' | b'O', b'0'..=b'7', ..] => (8, 2),
        [b'0', b'0'..=b'7', ..] => (8, 1),
        _ => (10, 0),
    };
    digits(s, radix, start)
}
/// The digits of a number after `start` bytes.
pub(crate) fn digits(s: &mut &[u8], radix: u32, start: usize) -> Option<i64> {
    let digit = |b: &u8| char::from(*b).to_digit(radix);
    let add = |(n, count): (i64, usize), d: u32| {
        let n = n.saturating_mul(radix.into()).saturating_add(d.into());
        (n, count + 1)
    };
    let (n, count) = s[start..].iter().map_while(digit).fold((0, 0), add);
    if count == 0 {
        return None;
    }
    *s = &s[start + count..];
    Some(n)
}
