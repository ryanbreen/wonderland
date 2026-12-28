//! A table whose slots are the highest bits of a hash.

/// The compiler cannot tell that such a slot is always in the table, and asks each time. In a
/// loop that looks at every byte of a file, that is a tenth of the work.
pub struct Slots<'a> {
    list: &'a mut [u32],
    shift: u32,
}
impl<'a> Slots<'a> {
    /// The length has to be a power of two, from 2 to 2^32.
    #[inline(always)]
    pub fn new(list: &'a mut [u32]) -> Self {
        let log = list.len().trailing_zeros();
        assert!(list.len().is_power_of_two() && (1..=32).contains(&log));
        Self {
            list,
            shift: 64 - log,
        }
    }
    #[inline(always)]
    fn slot(&mut self, hash: u64) -> &mut u32 {
        // SAFETY: `new` made the shift so that 64 bits less it are below the length, which
        // nothing changes.
        unsafe { self.list.get_unchecked_mut((hash >> self.shift) as usize) }
    }
    #[inline(always)]
    pub fn put(&mut self, hash: u64, value: u32) {
        *self.slot(hash) = value;
    }
    /// The eight bits of a hash after those that choose the slot.
    #[inline(always)]
    pub fn mark(&self, hash: u64) -> u32 {
        (hash >> (self.shift - 8)) as u32 & 0xff
    }
    /// Put a value in, and take out what was there.
    #[inline(always)]
    pub fn swap(&mut self, hash: u64, value: u32) -> u32 {
        std::mem::replace(self.slot(hash), value)
    }
}

#[test]
fn every_hash_has_a_slot() {
    for log in [1, 2, 10, 17] {
        let mut list = vec![0; 1 << log];
        let mut slots = Slots::new(&mut list);
        slots.put(u64::MAX, 1);
        assert_eq!(slots.swap(u64::MAX, 2), 1);
        assert_eq!(slots.swap(0, 3), 0);
        assert_eq!((list[0], *list.last().unwrap()), (3, 2));
    }
    for size in [0, 1, 3, 12] {
        let new = || Slots::new(&mut vec![0; size]).shift;
        assert!(std::panic::catch_unwind(new).is_err());
    }
}
