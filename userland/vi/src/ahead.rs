//! Keys that something typed and that are still to be used: the rest of a mapping, of a register,
//! or of :normal. What a function asks for with getchar() and input() comes from there first.
use crate::typing::{decode_all, encode};
use bu_lines::{Coming, KeysAhead};
use bu_screen::Key;
use std::{cell::RefCell, collections::VecDeque};

/// What there is after the last of some keys.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum End {
    /// The keys that were there before.
    Others,
    /// Nothing: :normal ends as if by Escape.
    Escape,
    /// What the user types: inputsave().
    User,
}

#[derive(Default)]
pub(crate) struct Ahead(RefCell<Vec<(VecDeque<Key>, End)>>);

impl Ahead {
    /// Put keys in front of all others. Returns the name of these.
    pub(crate) fn open(&self, keys: Vec<Key>, end: End) -> usize {
        let mut all = self.0.borrow_mut();
        all.push((keys.into(), end));
        all.len() - 1
    }
    /// The next one of these keys.
    pub(crate) fn next(&self, name: usize) -> Option<Key> {
        let mut all = self.0.borrow_mut();
        all.truncate(name + 1);
        all.get_mut(name)?.0.pop_front()
    }
    /// Forget what is left of these keys.
    pub(crate) fn close(&self, name: usize) {
        self.0.borrow_mut().truncate(name);
    }
}

impl KeysAhead for Ahead {
    fn take(&self) -> Coming {
        for (keys, end) in self.0.borrow_mut().iter_mut().rev() {
            if let Some(key) = keys.pop_front() {
                let mut bytes = Vec::new();
                encode(&key, &mut bytes);
                return Coming::Key(bytes);
            }
            match end {
                End::Others => (),
                End::Escape => return Coming::End,
                End::User => return Coming::User,
            }
        }
        Coming::Nothing
    }
    fn split(&self, keys: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut parts = [Vec::new(), Vec::new()];
        for (i, key) in decode_all(keys).iter().enumerate() {
            encode(key, &mut parts[i.min(1)]);
        }
        let [first, rest] = parts;
        (first, rest)
    }
    fn hold(&self, on: bool) {
        let mut all = self.0.borrow_mut();
        if on {
            all.push((VecDeque::new(), End::User));
        } else if all.last().is_some_and(|last| last.1 == End::User) {
            all.pop();
        }
    }
}
