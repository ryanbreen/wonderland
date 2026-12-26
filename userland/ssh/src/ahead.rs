//! What a user types while the connection waits for new keys. Nothing goes out in that time, and
//! the server can be gone for good, so that the keys that end the connection have to work.
use crate::{
    escape::{Escape, Step},
    forward::readable,
};
use bu_sys::{
    handlers::caught,
    signal::{SIGHUP, SIGINT, SIGQUIT, SIGTERM},
};
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::Read,
    os::fd::AsFd,
};

/// The signals that end the session, or the forwarding without one.
pub const ENDS: [i32; 4] = [SIGINT, SIGTERM, SIGHUP, SIGQUIT];
/// How much is read ahead. The terminal keeps what comes after it.
const MOST: usize = 64 << 10;

#[derive(Default)]
pub struct Ahead {
    /// The terminal of a session that has one.
    pub terminal: RefCell<Option<File>>,
    /// Whether the user types to the session now.
    on: Cell<bool>,
    keys: RefCell<Vec<u8>>,
    /// How far the user was with an escape before these keys.
    escape: RefCell<Option<Escape>>,
    left: Cell<bool>,
    /// How many signals came before.
    seen: Cell<[u32; 4]>,
}
impl Ahead {
    /// Say how it stands before something waits.
    pub fn begin(&self, on: bool, escape: &Escape, seen: [u32; 4]) {
        self.on.set(on);
        *self.escape.borrow_mut() = Some(escape.clone());
        self.seen.set(seen);
    }
    /// Whether the user wants to go, by a signal or by an escape.
    pub fn enough(&self) -> bool {
        if ENDS.map(caught) != self.seen.get() {
            return true;
        }
        let terminal = self.terminal.borrow();
        let Some(mut terminal) = terminal.as_ref().filter(|_| self.on.get()) else {
            return false;
        };
        let mut keys = self.keys.borrow_mut();
        let before = keys.len();
        let mut piece = [0; 1024];
        while keys.len() < MOST && readable(terminal.as_fd()) {
            match terminal.read(&mut piece) {
                Ok(size) if size > 0 => keys.extend(&piece[..size]),
                // Whoever reads after the wait finds out too.
                _ => break,
            }
        }
        if keys.len() > before {
            let escape = self.escape.borrow().clone();
            let steps = escape.map(|mut escape| escape.read(&keys));
            self.left
                .set(steps.is_some_and(|steps| steps.contains(&Step::Do(b'.'))));
        }
        self.left.get()
    }
    /// Whether the escape was what ended the wait.
    pub fn left(&self) -> bool {
        self.left.get()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.borrow().is_empty()
    }
    /// Take the first keys, as a read does it.
    pub fn take(&self, bytes: &mut [u8]) -> usize {
        let mut keys = self.keys.borrow_mut();
        let size = keys.len().min(bytes.len());
        bytes[..size].copy_from_slice(&keys[..size]);
        keys.drain(..size);
        size
    }
}
