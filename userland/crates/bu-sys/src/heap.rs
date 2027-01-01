//! A memory allocator for programs whose threads all compute at once.
//!
//! The allocator of musl has one lock for all threads. When several of them ask it for many
//! small blocks, they spend most of their time on that lock. Here, a thread that calls [`keep`]
//! puts the small blocks that it frees aside, and takes them again without the lock. All other
//! blocks and threads go to the system's allocator.
//!
//! A program that wants this names [`Heap`] as its `#[global_allocator]`.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr;

/// The sizes of small blocks are the multiples of this, which is their alignment too.
pub(crate) const STEP: usize = 16;
/// How many such sizes there are.
pub(crate) const SIZES: usize = 64;
/// Above them there are four sizes for each power of two, up to 2^LARGEST.
const LARGEST: usize = 19;
const ALL: usize = SIZES + 4 * (LARGEST - 10);
/// The most bytes that a thread puts aside, in small blocks and in larger ones. The system
/// takes the pages of a large block back, and clears them for the next one.
const MOST: [usize; 2] = [256 << 10, 2 << 20];

/// The blocks that a thread has put aside. This has no destructor, which an allocator may not
/// have: [`Keeper`] empties the lists instead.
struct Lists {
    on: Cell<bool>,
    bytes: [Cell<usize>; 2],
    /// The first block of each size, which begins with the address of the next one.
    first: [Cell<*mut u8>; ALL],
}
thread_local! {
    static LISTS: Lists = const {
        Lists {
            on: Cell::new(false),
            bytes: [const { Cell::new(0) }; 2],
            first: [const { Cell::new(ptr::null_mut()) }; ALL],
        }
    };
}
/// Which of the bounds goes for a size.
const SMALL: usize = 0;
const LARGE: usize = 1;
impl Lists {
    #[inline(always)]
    fn take<const BOUND: usize>(&self, size: usize) -> Option<*mut u8> {
        let first = &self.first[size];
        let block = first.get();
        if block.is_null() {
            return None;
        }
        // SAFETY: the block is on the list, so `put` wrote the next address to its start, and no
        // one else has used it since then. It is aligned to STEP, which is enough for a pointer.
        first.set(unsafe { block.cast::<*mut u8>().read() });
        let bytes = &self.bytes[BOUND];
        bytes.set(bytes.get() - sized::<BOUND>(size).size());
        Some(block)
    }
    /// Return all blocks from the size FROM on to the system.
    fn give_back(&self, from: usize) {
        for size in from..SIZES {
            while let Some(block) = self.take::<SMALL>(size) {
                // SAFETY: `put` took the block only with this layout, and `take` gave it up.
                unsafe { System.dealloc(block, sized::<SMALL>(size)) };
            }
        }
        for size in SIZES..ALL {
            while let Some(block) = self.take::<LARGE>(size) {
                // SAFETY: as above.
                unsafe { System.dealloc(block, sized::<LARGE>(size)) };
            }
        }
    }
    /// Put a block aside, or tell that there is no room for it.
    ///
    /// # Safety
    ///
    /// The block is from the system's allocator with the layout of this size, and the caller
    /// gives it up.
    #[inline(always)]
    unsafe fn put<const BOUND: usize, const ON: bool>(&self, block: *mut u8, size: usize) -> bool {
        let kept = &self.bytes[BOUND];
        let mut bytes = kept.get() + sized::<BOUND>(size).size();
        if BOUND == LARGE && bytes > MOST[LARGE] {
            // The few that fit must not be of sizes that are no longer asked for.
            self.give_back(SIZES);
            bytes = sized::<BOUND>(size).size();
        }
        if !(ON || self.on.get()) || bytes > MOST[BOUND] {
            return false;
        }
        let first = &self.first[size];
        // SAFETY: the block has at least STEP bytes with that alignment, enough for a pointer,
        // and belongs to this function now.
        unsafe { block.cast::<*mut u8>().write(first.get()) };
        first.set(block);
        kept.set(bytes);
        true
    }
}
/// The number of a small size.
pub(crate) fn small(asked: Layout) -> Option<usize> {
    let fits = asked.align() <= STEP && (1..=SIZES * STEP).contains(&asked.size());
    fits.then(|| (asked.size() - 1) / STEP)
}
/// What the system's allocator hears for a small size.
pub(crate) const fn layout(size: usize) -> Layout {
    match Layout::from_size_align((size + 1) * STEP, STEP) {
        Ok(layout) => layout,
        Err(_) => unreachable!(),
    }
}

/// The number of a size above the small ones, and what the system's allocator hears for it.
fn large(asked: Layout) -> Option<usize> {
    if asked.align() > STEP || !(SIZES * STEP..=1 << LARGEST).contains(&asked.size()) {
        return None;
    }
    let last = asked.size() - 1;
    let log = last.ilog2() as usize;
    Some(SIZES + 4 * (log - 10) + (last >> (log - 2)) % 4)
}
#[inline(always)]
fn sized<const BOUND: usize>(number: usize) -> Layout {
    if BOUND == SMALL {
        return layout(number);
    }
    let above = number - SIZES;
    let quarters = 5 + above % 4;
    // All sizes are multiples of 256.
    layout((quarters << (above / 4 + 8)) / STEP - 1)
}

/// While this lives, its thread puts small blocks aside.
pub struct Keeper(PhantomData<*const ()>);
/// Let this thread put small blocks aside from here on.
pub fn keep() -> Keeper {
    LISTS.with(|lists| lists.on.set(true));
    Keeper(PhantomData)
}
impl Drop for Keeper {
    fn drop(&mut self) {
        LISTS.with(|lists| {
            lists.on.set(false);
            lists.give_back(0);
        });
    }
}

/// Get a block that is not small: one that was put aside, or one of the system's.
///
/// # Safety
///
/// The size is not 0.
unsafe fn alloc_large(asked: Layout) -> *mut u8 {
    let Some(size) = large(asked) else {
        // SAFETY: the caller keeps the rule of this very function.
        return unsafe { System.alloc(asked) };
    };
    let kept = LISTS.with(|lists| lists.take::<LARGE>(size));
    // SAFETY: the layout of a size is not empty.
    kept.unwrap_or_else(|| unsafe { System.alloc(sized::<LARGE>(size)) })
}
/// Put such a block aside, without a [`keep`] only if ON, or return it to the system.
///
/// # Safety
///
/// The block is from `alloc_large` with this layout, and the caller gives it up.
unsafe fn dealloc_large<const ON: bool>(block: *mut u8, asked: Layout) {
    let Some(size) = large(asked) else {
        // SAFETY: a block without a size came from the system with the same layout.
        return unsafe { System.dealloc(block, asked) };
    };
    // SAFETY: `alloc_large` got the block with the layout of its size, and the caller gives it up.
    if !LISTS.with(|lists| unsafe { lists.put::<LARGE, ON>(block, size) }) {
        // SAFETY: as above, and `put` did not take it.
        unsafe { System.dealloc(block, sized::<LARGE>(size)) };
    }
}

/// The blocks that are not small, for an allocator that has small ones of its own. Each thread
/// puts them aside, up to the same bound, and what it has when it ends is lost.
pub(crate) struct Large;
// SAFETY: as for `Heap`, whose large blocks these are.
unsafe impl GlobalAlloc for Large {
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { alloc_large(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        let kept = large(asked).and_then(|size| LISTS.with(|lists| lists.take::<LARGE>(size)));
        match (kept, large(asked)) {
            (Some(block), _) => {
                // SAFETY: the block has at least the size that the caller asked for.
                unsafe { block.write_bytes(0, asked.size()) };
                block
            }
            // SAFETY: the layout of a size is not empty. The system may know that it is clear.
            (None, Some(size)) => unsafe { System.alloc_zeroed(sized::<LARGE>(size)) },
            // SAFETY: the caller keeps the rules of this very function.
            (None, None) => unsafe { System.alloc_zeroed(asked) },
        }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { dealloc_large::<true>(block, asked) }
    }
    /// # Safety
    ///
    /// As in the trait. Neither size is a small one.
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises that this is a valid layout.
        let new = unsafe { Layout::from_size_align_unchecked(size, asked.align()) };
        match (large(asked), large(new)) {
            // SAFETY: a block without a size came from the system with the same layout.
            (None, None) => unsafe { System.realloc(block, asked, size) },
            (Some(old), Some(new)) if old == new => block,
            _ => {
                // SAFETY: the caller keeps the rules for the new size.
                let other = unsafe { alloc_large(new) };
                if !other.is_null() {
                    // SAFETY: both blocks have that many bytes, and the new one is another one.
                    // The caller gives the old one up.
                    unsafe {
                        ptr::copy_nonoverlapping(block, other, asked.size().min(size));
                        dealloc_large::<true>(block, asked);
                    }
                }
                other
            }
        }
    }
}

/// The allocator.
pub struct Heap;
// SAFETY: every block is one of the system's allocator. A small one always has the layout of
// its size, whichever thread asks for it or frees it, and one that was put aside is given out
// once. Nothing here unwinds, as the numbers of the sizes are below ALL.
unsafe impl GlobalAlloc for Heap {
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        // Most blocks are small, and their way through here has to be short.
        if let Some(size) = small(asked) {
            let kept = LISTS.with(|lists| lists.take::<SMALL>(size));
            // SAFETY: the layout of a size is not empty.
            return kept.unwrap_or_else(|| unsafe { System.alloc(sized::<SMALL>(size)) });
        }
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { alloc_large(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        if small(asked).or_else(|| large(asked)).is_none() {
            // SAFETY: the caller keeps the rules of this very function.
            return unsafe { System.alloc_zeroed(asked) };
        }
        // SAFETY: as above.
        let block = unsafe { self.alloc(asked) };
        if !block.is_null() {
            // SAFETY: the block is new, and has at least the size that the caller asked for.
            unsafe { block.write_bytes(0, asked.size()) };
        }
        block
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        if let Some(size) = small(asked) {
            // SAFETY: `alloc` got the block with the layout of its size, and the caller gives it
            // up.
            if !LISTS.with(|lists| unsafe { lists.put::<SMALL, false>(block, size) }) {
                // SAFETY: as above, and `put` did not take it.
                unsafe { System.dealloc(block, sized::<SMALL>(size)) };
            }
            return;
        }
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { dealloc_large::<false>(block, asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises that this is a valid layout.
        let new = unsafe { Layout::from_size_align_unchecked(size, asked.align()) };
        let number = |asked| small(asked).or_else(|| large(asked));
        match (number(asked), number(new)) {
            // SAFETY: a large block came from the system with the same layout.
            (None, None) => unsafe { System.realloc(block, asked, size) },
            (Some(old), Some(new)) if old == new => block,
            _ => {
                // SAFETY: the caller keeps the rules for the new size.
                let other = unsafe { self.alloc(new) };
                if !other.is_null() {
                    let count = asked.size().min(size);
                    // SAFETY: both blocks have that many bytes, and the new one is another one.
                    // The caller gives the old one up.
                    unsafe {
                        ptr::copy_nonoverlapping(block, other, count);
                        self.dealloc(block, asked);
                    }
                }
                other
            }
        }
    }
}

/// Each block of these sizes keeps what is written to it, through every way to change its size,
/// and whichever thread frees it.
#[test]
fn blocks_stay_apart() {
    let fill = |block: *mut u8, size: usize, byte: u8| {
        assert_eq!(block.align_offset(STEP), 0);
        // SAFETY: the block has this size.
        unsafe { block.write_bytes(byte, size) };
    };
    let whole = |block: *mut u8, size: usize, byte: u8| {
        // SAFETY: the block has this size, and `fill` or `alloc_zeroed` wrote all of it.
        let bytes = unsafe { std::slice::from_raw_parts(block, size) };
        assert!(bytes.iter().all(|b| *b == byte), "{size}");
    };
    let sizes = [
        1, 8, 15, 16, 17, 32, 1000, 1023, 1024, 1025, 1280, 1281, 5000, 65_536, 65_537, 90_000,
    ];
    let of = |size: usize| Layout::from_size_align(size, 8).unwrap();
    for size in
        (1..=ALL * STEP).chain([5120, 5121, 57_344, 57_345, 65_536, 65_537, 458_752, 524_288])
    {
        let known = |size| match small(of(size)) {
            Some(size) => sized::<SMALL>(size).size(),
            None => sized::<LARGE>(large(of(size)).unwrap()).size(),
        };
        let found = known(size);
        assert!((size..=size + size / 4 + STEP).contains(&found), "{size}");
        assert_eq!(known(found), found);
    }
    // Miri runs this too, some thousand times slower.
    let (count, rounds) = if cfg!(miri) { (44, 2) } else { (200, 50) };
    let work = || {
        let _keeper = keep();
        for round in 0..rounds {
            let mut all = Vec::new();
            for (at, size) in sizes.into_iter().cycle().take(count).enumerate() {
                let byte = at as u8;
                // SAFETY: no size is 0.
                let block = unsafe { Heap.alloc(of(size)) };
                fill(block, size, byte);
                all.push((block, size, byte));
            }
            for (at, (block, size, byte)) in all.iter_mut().enumerate() {
                let new = sizes[(at + round) % sizes.len()];
                // SAFETY: the block has this layout, and the new size is not 0.
                *block = unsafe { Heap.realloc(*block, of(*size), new) };
                whole(*block, new.min(*size), *byte);
                fill(*block, new, *byte);
                *size = new;
            }
            for (block, size, byte) in all {
                whole(block, size, byte);
                // SAFETY: the block has this layout, and nothing uses it any more.
                unsafe { Heap.dealloc(block, of(size)) };
                // SAFETY: no size is 0.
                let block = unsafe { Heap.alloc_zeroed(of(size)) };
                whole(block, size, 0);
                // SAFETY: as before.
                unsafe { Heap.dealloc(block, of(size)) };
            }
            for (large, most) in MOST.into_iter().enumerate() {
                let kept = LISTS.with(|lists| lists.bytes[large].get());
                assert!((1..=most).contains(&kept), "{kept}");
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(work);
        }
    });
    work();
    // Without a keeper, this thread has nothing aside, and puts nothing there.
    // SAFETY: the size is not 0.
    let block = unsafe { Heap.alloc(of(8)) };
    // SAFETY: the block has this layout, and nothing uses it any more.
    unsafe { Heap.dealloc(block, of(8)) };
    LISTS.with(|lists| {
        assert!(lists.bytes.iter().all(|bytes| bytes.get() == 0));
        assert!(lists.first.iter().all(|first| first.get().is_null()));
    });
}
