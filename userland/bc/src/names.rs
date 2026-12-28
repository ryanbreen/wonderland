//! The names of a program as numbers, and what the variables of each name hold.
use crate::{Array, Map, N};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Name(u32);
impl Name {
    pub const IBASE: Self = Self(0);
    pub const OBASE: Self = Self(1);
    pub const SCALE: Self = Self(2);
    pub const LAST: Self = Self(3);
    pub const LENGTH: Self = Self(4);
    pub const SQRT: Self = Self(5);
    pub const READ: Self = Self(6);
    pub const RANDOM: Self = Self(7);
    /// Whether this is a setting, and no variable.
    pub fn setting(self) -> bool {
        self.0 <= Self::SCALE.0
    }
    /// Whether every program has a function of this name.
    pub fn built_in(self) -> bool {
        (Self::LENGTH.0..=Self::RANDOM.0).contains(&self.0) || self == Self::SCALE
    }
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

pub struct Names {
    numbers: Map<Rc<str>, Name>,
    texts: Vec<Rc<str>>,
}
impl Default for Names {
    fn default() -> Self {
        let mut names = Self {
            numbers: Map::default(),
            texts: vec![],
        };
        for text in [
            "ibase", "obase", "scale", "last", "length", "sqrt", "read", "random",
        ] {
            names.number(text);
        }
        names
    }
}
impl Names {
    pub fn number(&mut self, text: &str) -> Name {
        if let Some(name) = self.numbers.get(text) {
            return *name;
        }
        let name = Name(self.texts.len() as u32);
        let text: Rc<str> = text.into();
        self.texts.push(text.clone());
        self.numbers.insert(text, name);
        name
    }
    pub fn text(&self, name: Name) -> &Rc<str> {
        &self.texts[name.index()]
    }
}

/// For each name, the global variable, and above it those of the functions that run.
pub struct Variables<T>(Vec<Vec<T>>);
impl<T> Default for Variables<T> {
    fn default() -> Self {
        Self(vec![])
    }
}
impl<T: Default> Variables<T> {
    fn all(&mut self, name: Name) -> &mut Vec<T> {
        if self.0.len() <= name.index() {
            self.0.resize_with(name.index() + 1, Vec::new);
        }
        let all = &mut self.0[name.index()];
        if all.is_empty() {
            all.push(T::default());
        }
        all
    }
    /// The variable that a function sees, unless nothing was ever in it.
    pub fn get(&self, name: Name) -> Option<&T> {
        self.0.get(name.index())?.last()
    }
    /// How many variables of this name lie under the one that a function sees.
    pub fn depth(&self, name: Name) -> usize {
        let all = self.0.get(name.index());
        all.map_or(0, |all| all.len().saturating_sub(1))
    }
    pub fn at(&mut self, name: Name, depth: usize) -> &mut T {
        &mut self.all(name)[depth]
    }
    /// A function begins, or ends.
    pub fn push(&mut self, name: Name, value: T) {
        self.all(name).push(value);
    }
    pub fn pop(&mut self, name: Name) {
        self.all(name).pop();
    }
}
/// The variables and the arrays of a program.
#[derive(Default)]
pub struct Memory {
    pub vars: Variables<N>,
    pub arrays: Variables<Array>,
}
