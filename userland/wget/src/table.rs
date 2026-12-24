//! A table whose order shows in what the original writes.

/// Values by name, in the order in which the original goes through its own: that
/// of a hash table with linear probing. Many runs with names in many orders show
/// it, in ~/.wget-hsts for hosts and in the log of -k for pages.
pub(super) struct Table<V> {
    slots: Vec<Option<(Vec<u8>, V)>>,
    count: usize,
}
impl<V> Default for Table<V> {
    fn default() -> Self {
        Self::sized(13)
    }
}
impl<V> Table<V> {
    pub fn sized(size: usize) -> Self {
        Self {
            slots: (0..size).map(|_| None).collect(),
            count: 0,
        }
    }
    /// Where a name is, or where there is room for it. What follows a zero byte
    /// tells two names apart, and has no say in where they go.
    fn slot(&self, name: &[u8]) -> usize {
        let hash = |sum: u32, b: &u8| sum.wrapping_mul(31).wrapping_add((*b).into());
        let first = name.iter().take_while(|b| **b != 0);
        let mut at = first.fold(0, hash) as usize % self.slots.len();
        while matches!(&self.slots[at], Some((own, _)) if own != name) {
            at = (at + 1) % self.slots.len();
        }
        at
    }
    pub fn get(&self, name: &[u8]) -> Option<&V> {
        self.slots[self.slot(name)].as_ref().map(|(_, value)| value)
    }
    pub fn get_mut(&mut self, name: &[u8]) -> Option<&mut V> {
        let at = self.slot(name);
        self.slots[at].as_mut().map(|(_, value)| value)
    }
    pub fn insert(&mut self, name: Vec<u8>, value: V) {
        let mut at = self.slot(&name);
        if self.slots[at].is_none() {
            let size = self.slots.len();
            if (self.count + 1) * 4 > size * 3 {
                let size = match size {
                    13 => 29,
                    29 => 59,
                    59 => 149,
                    149 => 347,
                    347 => 787,
                    787 => 1777,
                    size => size * 2 + 1,
                };
                self.rebuild(size, |_, _| true);
                at = self.slot(&name);
            }
            self.count += 1;
        }
        self.slots[at] = Some((name, value));
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn size(&self) -> usize {
        self.slots.len()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &V)> {
        let filled = self.slots.iter().flatten();
        filled.map(|(name, value)| (&name[..], value))
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.slots.iter_mut().flatten().map(|(_, value)| value)
    }
    /// Keep the values that `keep` wants, in a table of this size.
    pub fn rebuild(&mut self, size: usize, keep: impl Fn(&[u8], &V) -> bool) {
        for (name, value) in std::mem::replace(self, Self::sized(size))
            .slots
            .into_iter()
            .flatten()
        {
            if keep(&name, &value) {
                self.insert(name, value);
            }
        }
    }
}
