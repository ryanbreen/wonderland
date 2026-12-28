//! What was used lately, up to a number of things: the open files of open_file_cache and of
//! open_log_file_cache.
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
    time::{Duration, Instant},
};

pub struct Recent<T> {
    most: usize,
    /// How long something stays that nobody uses.
    inactive: Duration,
    items: HashMap<Rc<[u8]>, Item<T>>,
    /// The names by their last use, the oldest first.
    order: BTreeMap<u64, Rc<[u8]>>,
    turn: u64,
}
struct Item<T> {
    value: T,
    turn: u64,
    used: Instant,
}

impl<T> Recent<T> {
    pub fn new(most: usize, inactive: Duration) -> Self {
        Self {
            most,
            inactive,
            items: HashMap::new(),
            order: BTreeMap::new(),
            turn: 0,
        }
    }
    /// Take something out, unless its time is over.
    pub fn take(&mut self, name: &[u8], now: Instant) -> Option<T> {
        let item = self.items.remove(name)?;
        self.order.remove(&item.turn);
        (now.duration_since(item.used) <= self.inactive).then_some(item.value)
    }
    /// Put something in as the last that was used, and let go of what is too old or too much.
    pub fn put(&mut self, name: &[u8], value: T, now: Instant) {
        while let Some((&turn, oldest)) = self.order.first_key_value() {
            let is_over = |item: &Item<T>| now.duration_since(item.used) > self.inactive;
            if self.items.len() < self.most && !self.items.get(oldest).is_some_and(is_over) {
                break;
            }
            self.items.remove(oldest);
            self.order.remove(&turn);
        }
        self.turn += 1;
        let (name, turn): (Rc<[u8]>, _) = (name.into(), self.turn);
        self.order.insert(turn, Rc::clone(&name));
        let used = now;
        self.items.insert(name, Item { value, turn, used });
    }
}

#[test]
fn the_oldest_goes_first() {
    let mut recent = Recent::new(2, Duration::from_secs(5));
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    recent.put(b"a", 1, start);
    recent.put(b"b", 2, start);
    let a = recent.take(b"a", after(1)).unwrap();
    recent.put(b"a", a, after(1));
    recent.put(b"c", 3, after(2));
    assert_eq!(recent.take(b"b", after(2)), None);
    assert_eq!(recent.take(b"c", after(7)), Some(3));
    recent.put(b"c", 3, after(7));
    assert_eq!((recent.items.len(), recent.order.len()), (1, 1));
}
