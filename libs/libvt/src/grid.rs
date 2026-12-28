//! The cells of a screen. A screen that scrolls moves on in a longer piece of memory, so not every
//! row that leaves it costs a copy of all the others.
use super::Cell;
use alloc::{vec, vec::Vec};
use core::ops::{Deref, DerefMut};

pub struct Grid {
    memory: Vec<Cell>,
    start: usize,
    len: usize,
}

impl Grid {
    pub fn new(len: usize, blank: Cell) -> Self { vec![blank; len].into() }

    /// Let the first `count` cells go, and have as many of these at the end. `count` is less than all.
    pub fn advance(&mut self, count: usize, blank: Cell) {
        let end = self.start + self.len;
        if end + count <= self.memory.len() {
            self.start += count;
            self.memory[end..end + count].fill(blank);
            return;
        }
        // Room for as many rows as the screen has, so that each of them pays for one row here.
        let mut memory = Vec::with_capacity(self.len * 2);
        memory.extend_from_slice(&self[count..]);
        memory.resize(self.len * 2, blank);
        (self.memory, self.start) = (memory, 0);
    }
}

impl From<Vec<Cell>> for Grid {
    fn from(memory: Vec<Cell>) -> Self {
        let len = memory.len();
        Self { memory, start: 0, len }
    }
}

impl Deref for Grid {
    type Target = [Cell];
    fn deref(&self) -> &[Cell] { &self.memory[self.start..self.start + self.len] }
}

impl DerefMut for Grid {
    fn deref_mut(&mut self) -> &mut [Cell] { &mut self.memory[self.start..self.start + self.len] }
}
