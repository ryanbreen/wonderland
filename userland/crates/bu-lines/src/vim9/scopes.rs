//! The names of a script: Vim's reference manual, vim9.txt, vim9-scopes and vim9-import.
use super::{
    classes::Class,
    code::{Def, Slot},
    types::{Alias, Type},
};
use crate::value::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

/// Whether and how a variable stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Hold {
    #[default]
    Free,
    /// Only the variable, for :final.
    Name,
    /// The value too, for :const.
    Value,
}

/// A variable of a script, or of a block in it.
#[derive(Debug)]
pub(crate) struct Var {
    pub slot: Slot,
    pub kind: RefCell<Type>,
    pub hold: Cell<Hold>,
    pub exported: Cell<bool>,
}
impl Var {
    pub fn new(slot: Slot, kind: Type, hold: Hold) -> Rc<Self> {
        Rc::new(Self {
            slot,
            kind: RefCell::new(kind),
            hold: Cell::new(hold),
            exported: Cell::new(false),
        })
    }
    pub fn value(&self) -> Value {
        self.slot.borrow().clone()
    }
}

/// Another script whose names a script uses.
#[derive(Debug)]
pub(crate) struct Import {
    /// The number of the script, or 0 for one of autoload that nothing has needed yet.
    pub script: Cell<usize>,
    pub file: Vec<u8>,
    /// What stands in front of its names, with a # at the end, if it is one of autoload.
    pub prefix: Option<Vec<u8>>,
    /// Whether only the making of a function has read it, and nothing that ran.
    pub early: Cell<bool>,
}

#[derive(Clone, Debug)]
pub(crate) enum Entry {
    Var(Rc<Var>),
    Function(Rc<Def>),
    Import(Rc<Import>),
    Class(Rc<Class>, bool),
    /// A type alias, and whether other scripts see it.
    Alias(Rc<Alias>, bool),
}

/// The names of a script or of a block in it, and the block around that.
#[derive(Debug, Default)]
pub(crate) struct Scope {
    pub around: Option<Rc<Scope>>,
    pub script: usize,
    /// Whether the file is one of Vim9 script. One of the older language can have functions
    /// of the new one.
    pub new: bool,
    pub names: RefCell<HashMap<Vec<u8>, Entry>>,
    /// Whether an error ended the file.
    pub wrong: Cell<bool>,
    /// What stands in front of the names that others use, if the file is one of autoload.
    pub prefix: RefCell<Option<Vec<u8>>>,
    /// The variables that it had when it was read the last time, for the functions that have
    /// them.
    pub before: RefCell<HashMap<Vec<u8>, Slot>>,
}
impl Scope {
    pub fn within(around: &Rc<Scope>) -> Rc<Self> {
        Rc::new(Self {
            around: Some(around.clone()),
            script: around.script,
            new: around.new,
            ..Self::default()
        })
    }
    pub fn find(&self, name: &[u8]) -> Option<Entry> {
        let mut scope = Some(self);
        while let Some(here) = scope {
            if let Some(entry) = here.names.borrow().get(name) {
                return Some(entry.clone());
            }
            scope = here.around.as_deref();
        }
        None
    }
    /// Whether a place has a value that :const keeps as it is, here or around.
    pub fn keeps(&self, slot: &Slot) -> bool {
        let one = |entry: &Entry| match entry {
            Entry::Var(var) => Rc::ptr_eq(&var.slot, slot) && matches!(var.hold.get(), Hold::Value),
            _ => false,
        };
        self.names.borrow().values().any(one)
            || self
                .around
                .as_ref()
                .is_some_and(|around| around.keeps(slot))
    }
    pub fn add(&self, name: &[u8], entry: Entry) {
        self.names.borrow_mut().insert(name.to_vec(), entry);
    }
    /// A place for a new variable: the one that it had before the script was read again.
    pub fn slot(&self, name: &[u8], value: Value) -> Slot {
        match self.before.borrow_mut().remove(name) {
            Some(slot) => {
                let old = slot.replace(value);
                drop(old);
                slot
            }
            None => Rc::new(RefCell::new(value)),
        }
    }
    /// Forget all names, because the script is read again.
    pub fn clear(&self) {
        let names = std::mem::take(&mut *self.names.borrow_mut());
        let mut before = self.before.borrow_mut();
        for (name, entry) in names {
            if let Entry::Var(var) = entry {
                before.insert(name, var.slot.clone());
            }
        }
    }
}
