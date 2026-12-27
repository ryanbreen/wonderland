//! Bytes that are not saved yet, by their position in the file.
use std::collections::BTreeMap;

const PAGE: usize = 4096;
struct Page {
    /// A bit for each byte that is new.
    set: [u64; PAGE / 64],
    new: [u8; PAGE],
}
/// A page for each part of the file with a new byte, so that a large region that is
/// filled takes little more memory than its bytes.
#[derive(Default)]
pub(super) struct Changes {
    pages: BTreeMap<u64, Box<Page>>,
    count: usize,
}
fn place(at: u64) -> (u64, usize) {
    (at / PAGE as u64, (at % PAGE as u64) as usize)
}
impl Changes {
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub(super) fn len(&self) -> usize {
        self.count
    }
    pub(super) fn contains(&self, at: u64) -> bool {
        let (page, i) = place(at);
        let page = self.pages.get(&page);
        page.is_some_and(|page| page.set[i / 64] >> (i % 64) & 1 != 0)
    }
    pub(super) fn insert(&mut self, at: u64, b: u8) {
        self.put(at, &[b], &[])
    }
    /// Take these bytes from here on, and drop the change where one is as in the file. The file
    /// can end before they do.
    pub(super) fn put(&mut self, mut at: u64, mut new: &[u8], mut file: &[u8]) {
        while !new.is_empty() {
            let (page, i) = place(at);
            let some = new.len().min(PAGE - i);
            let page = self.pages.entry(page).or_insert_with(|| {
                Box::new(Page {
                    set: [0; PAGE / 64],
                    new: [0; PAGE],
                })
            });
            for (k, &b) in new[..some].iter().enumerate() {
                let (word, bit) = ((i + k) / 64, 1 << ((i + k) % 64));
                let was = page.set[word] & bit != 0;
                let is = file.get(k) != Some(&b);
                page.new[i + k] = b;
                if is {
                    page.set[word] |= bit
                } else {
                    page.set[word] &= !bit
                }
                self.count = self.count + usize::from(is) - usize::from(was);
            }
            at += some as u64;
            new = &new[some..];
            file = file.get(some..).unwrap_or_default();
        }
    }
    pub(super) fn remove(&mut self, at: u64) {
        let (page, i) = place(at);
        if self.contains(at) {
            self.count -= 1;
            self.pages.get_mut(&page).unwrap().set[i / 64] &= !(1 << (i % 64));
        }
    }
    pub(super) fn clear(&mut self) {
        *self = Self::default()
    }
    /// Drop the changes from here on.
    pub(super) fn cut(&mut self, at: u64) {
        let (page, _) = place(at);
        let gone: Vec<u64> = self
            .range(at, (page + 1) * PAGE as u64)
            .map(|c| c.0)
            .collect();
        for at in gone {
            self.remove(at)
        }
        let later = self.pages.split_off(&(page + 1));
        let bits = later.values().flat_map(|page| page.set);
        self.count -= bits.map(|word| word.count_ones() as usize).sum::<usize>();
    }
    /// The changes from one position up to another, in order.
    pub(super) fn range(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, u8)> + '_ {
        let last = to.saturating_sub(1).max(from) / PAGE as u64;
        let pages = self.pages.range(from / PAGE as u64..=last);
        pages
            .flat_map(|(&n, page)| {
                let words = page.set.iter().enumerate().filter(|(_, &word)| word != 0);
                words.flat_map(move |(w, &word)| {
                    let bits = (0..64).filter(move |bit| word >> bit & 1 != 0);
                    bits.map(move |bit| {
                        let i = w * 64 + bit;
                        (n * PAGE as u64 + i as u64, page.new[i])
                    })
                })
            })
            .filter(move |&(at, _)| (from..to).contains(&at))
    }
}
