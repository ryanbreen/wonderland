//! Objects, whose names stay in the order in which they came.
use crate::value::{Text, Value};
use std::cmp::Ordering;
use std::hash::{BuildHasher, Hasher, RandomState};

/// Objects of up to this many names need no index: looking at each name is quicker.
const FEW: usize = 8;

#[derive(Clone, Default)]
pub struct Object {
    entries: Vec<(Text, Value)>,
    index: Option<Box<Index>>,
}

/// Where each name is, as an open hash table of places plus one. Zero is free.
#[derive(Clone)]
struct Index {
    places: Vec<u32>,
    seed: u64,
}
impl Index {
    fn hash(&self, name: &[u8]) -> usize {
        // Two multiplications for each 8 bytes. The seed is another one in each run, so nobody
        // can choose names that all get the same place.
        let mut hash = self.seed ^ name.len() as u64;
        for chunk in name.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            let mixed = u128::from(hash ^ u64::from_le_bytes(word)) * 0x9e37_79b9_7f4a_7c15;
            hash = (mixed as u64) ^ (mixed >> 64) as u64;
        }
        (hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize
    }
    /// The first free slot for a name, or the one that MATCHES accepts, with its place.
    fn find(&self, name: &[u8], matches: impl Fn(usize) -> bool) -> (usize, Option<usize>) {
        let mask = self.places.len() - 1;
        let mut slot = self.hash(name) & mask;
        loop {
            match self.places[slot] {
                0 => return (slot, None),
                place if matches(place as usize - 1) => return (slot, Some(place as usize - 1)),
                _ => slot = (slot + 1) & mask,
            }
        }
    }
    fn of(entries: &[(Text, Value)], seed: u64) -> Box<Self> {
        // At most half of the slots are taken.
        let size = (entries.len() * 4).next_power_of_two();
        let mut index = Box::new(Self { places: vec![0; size], seed });
        for (place, (name, _)) in entries.iter().enumerate() {
            let (slot, _) = index.find(name.as_bytes(), |_| false);
            index.places[slot] = place as u32 + 1;
        }
        index
    }
}

impl Object {
    pub fn with_capacity(count: usize) -> Self {
        Self { entries: Vec::with_capacity(count), index: None }
    }
    #[inline]
    fn place(&self, name: &[u8]) -> Option<usize> {
        let is = |place: usize| self.entries[place].0.as_bytes() == name;
        match &self.index {
            Some(index) => index.find(name, is).1,
            None => (0..self.entries.len()).find(|&place| is(place)),
        }
    }
    #[inline]
    pub fn get(&self, name: &[u8]) -> Option<&Value> {
        self.place(name).map(|place| &self.entries[place].1)
    }
    pub fn get_mut(&mut self, name: &[u8]) -> Option<&mut Value> {
        self.place(name).map(|place| &mut self.entries[place].1)
    }
    /// The value of a name, which is null if it is new.
    pub fn entry(&mut self, name: &Text) -> &mut Value {
        let place = match self.place(name.as_bytes()) {
            Some(place) => place,
            None => self.add(name.clone(), Value::Null),
        };
        &mut self.entries[place].1
    }
    #[inline]
    pub fn insert(&mut self, name: Text, value: Value) {
        match self.place(name.as_bytes()) {
            Some(place) => self.entries[place].1 = value,
            None => {
                self.add(name, value);
            }
        }
    }
    fn add(&mut self, name: Text, value: Value) -> usize {
        let place = self.entries.len();
        self.entries.push((name, value));
        match &mut self.index {
            Some(index) if index.places.len() >= self.entries.len() * 2 => {
                let (slot, _) = index.find(self.entries[place].0.as_bytes(), |_| false);
                index.places[slot] = place as u32 + 1;
            }
            Some(index) => self.index = Some(Index::of(&self.entries, index.seed)),
            None if place >= FEW => {
                let seed = RandomState::new().build_hasher().finish();
                self.index = Some(Index::of(&self.entries, seed));
            }
            None => {}
        }
        place
    }
    /// Take the names away for which KEEP says no.
    pub fn retain(&mut self, mut keep: impl FnMut(&[u8]) -> bool) {
        let count = self.entries.len();
        self.entries.retain(|(name, _)| keep(name.as_bytes()));
        if self.entries.len() < count {
            if let Some(index) = &self.index {
                self.index = Some(Index::of(&self.entries, index.seed));
            }
        }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, (Text, Value)> {
        self.entries.iter()
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&Text, &mut Value)> {
        self.entries.iter_mut().map(|(name, value)| (&*name, value))
    }
    pub fn into_entries(self) -> Vec<(Text, Value)> {
        self.entries
    }
    /// The names and values, by the bytes of the names.
    pub fn sorted(&self) -> Vec<&(Text, Value)> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        entries
    }
    /// By the lists of names first, and then by the values, name by name.
    pub fn order(&self, other: &Self, values: impl Fn(&Value, &Value) -> Ordering) -> Ordering {
        let (a, b) = (self.sorted(), other.sorted());
        let names = a.iter().map(|entry| entry.0.as_bytes());
        names.cmp(b.iter().map(|entry| entry.0.as_bytes())).then_with(|| {
            let orders = a.iter().zip(&b).map(|(a, b)| values(&a.1, &b.1));
            orders.into_iter().find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
        })
    }
}
impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self.iter().all(|(name, value)| other.get(name.as_bytes()) == Some(value))
    }
}
