//! The memory that the pictures of a worker may take, and who waits for some of it.
use crate::reads::Crews;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

/// What one kind of use has: the files that come in, or the pictures that are made and go out.
#[derive(Default)]
pub struct Hall {
    held: u64,
    /// The number that the next one gets, and those that wait, with their connections.
    next: u64,
    waiting: VecDeque<(u64, u64)>,
}
#[derive(Clone, Copy)]
pub enum Use {
    Coming,
    Going,
}
impl Use {
    /// How much there is for all of them together. Files that come in have a share of their own, so
    /// that those that are here never wait for others that are not.
    fn share(self, most: u64) -> u64 {
        match self {
            Self::Coming => most / 4,
            Self::Going => most - most / 4,
        }
    }
}

/// A part of the memory for one picture, or a place among those that wait for some. It ends with
/// whatever has it.
pub struct Place {
    crews: Rc<Crews>,
    is_for: Use,
    size: u64,
    number: Option<u64>,
    token: u64,
    pub is_in: bool,
}
impl Place {
    pub fn new(crews: &Rc<Crews>, token: u64, is_for: Use, size: u64) -> Self {
        Self {
            crews: Rc::clone(crews),
            is_for,
            size,
            number: None,
            token,
            is_in: false,
        }
    }
    fn hall(&self) -> &RefCell<Hall> {
        &self.crews.halls[self.is_for as usize]
    }
    /// Take the memory, if there is enough and nobody was here first. One alone may have all of
    /// it.
    pub fn enter(&mut self, most: u64) -> bool {
        if self.is_in {
            return true;
        }
        let mut hall = self.hall().borrow_mut();
        let first = hall.waiting.front().map(|(number, _)| *number);
        let fits = hall.held == 0 || hall.held.saturating_add(self.size) <= self.is_for.share(most);
        if fits && (first.is_none() || first == self.number) {
            hall.waiting.pop_front();
            hall.held = hall.held.saturating_add(self.size);
            drop(hall);
            (self.is_in, self.number) = (true, None);
            self.call_next();
            return true;
        }
        if self.number.is_none() {
            let number = hall.next;
            hall.next += 1;
            hall.waiting.push_back((number, self.token));
            drop(hall);
            self.number = Some(number);
        }
        false
    }
    /// It takes less from now on.
    pub fn shrink(&mut self, size: u64) {
        if self.is_in && size < self.size {
            self.hall().borrow_mut().held -= self.size - size;
            self.size = size;
            self.call_next();
        }
    }
    /// Have the one that has waited the longest look again.
    fn call_next(&self) {
        let next = self.hall().borrow().waiting.front().copied();
        if let Some((_, token)) = next {
            self.crews.ring(token);
        }
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let mut hall = self.hall().borrow_mut();
        if self.is_in {
            hall.held -= self.size;
        } else {
            hall.waiting.retain(|(own, _)| Some(*own) != self.number);
        }
        drop(hall);
        self.call_next();
    }
}

#[test]
fn one_after_the_other() {
    let crews = Rc::new(Crews::new().unwrap());
    let place = |token, size| Place::new(&crews, token, Use::Going, size);
    let (mut a, mut b, mut c, mut d) = (place(1, 300), place(2, 90), place(3, 60), place(4, 5));
    // Alone, one may have more than the share of all, which is 300 of 400.
    assert!(a.enter(400) && a.enter(400));
    assert!(!b.enter(400) && !c.enter(400) && !d.enter(400));
    assert_eq!(crews.done(), []);
    a.shrink(200);
    assert_eq!(crews.done(), [2]);
    // Nobody goes ahead of one that came first.
    assert!(!d.enter(400) && b.enter(400));
    assert_eq!(crews.done(), [3]);
    assert!(!c.enter(400));
    // The next one does not wait for one that is gone.
    drop(c);
    assert_eq!(crews.done(), [4]);
    assert!(d.enter(400));
    let mut e = Place::new(&crews, 5, Use::Coming, 1000);
    assert!(e.enter(400));
    drop((a, b, d, e));
    assert!(crews.halls.iter().all(|hall| hall.borrow().held == 0));
    assert_eq!(crews.done(), []);
}
