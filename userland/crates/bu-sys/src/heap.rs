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
/// The most bytes that a thread puts aside.
const MOST: usize = 256 << 10;

/// The blocks that a thread has put aside. This has no destructor, which an allocator may not
/// have: [`Keeper`] empties the lists instead.
struct Lists {
    on: Cell<bool>,
    bytes: Cell<usize>,
    /// The first block of each size, which begins with the address of the next one.
    first: [Cell<*mut u8>; SIZES],
}
thread_local! {
    static LISTS: Lists = const {
        Lists {
            on: Cell::new(false),
            bytes: Cell::new(0),
            first: [const { Cell::new(ptr::null_mut()) }; SIZES],
        }
    };
}
impl Lists {
    fn take(&self, size: usize) -> Option<*mut u8> {
        let first = &self.first[size];
        let block = first.get();
        if block.is_null() {
            return None;
        }
        // SAFETY: [I2] the block is on the list, so `put` wrote the next address to its start, and
        // no one else has used it since then. It is aligned to STEP, which is enough for a pointer.
        first.set(unsafe { block.cast::<*mut u8>().read() });
        self.bytes.set(self.bytes.get() - layout(size).size());
        Some(block)
    }
    /// Put a block aside, or tell that there is no room for it.
    ///
    /// # Safety
    ///
    /// The block is from the system's allocator with the layout of this size, and the caller
    /// gives it up.
    unsafe fn put(&self, block: *mut u8, size: usize) -> bool {
        let bytes = self.bytes.get() + layout(size).size();
        if !self.on.get() || bytes > MOST {
            return false;
        }
        let first = &self.first[size];
        // SAFETY: [caller] the block has at least STEP bytes with that alignment, enough for a
        // pointer, and belongs to this function now.
        unsafe { block.cast::<*mut u8>().write(first.get()) };
        first.set(block);
        self.bytes.set(bytes);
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
            for size in 0..SIZES {
                while let Some(block) = lists.take(size) {
                    // SAFETY: [A46 I2] `put` took the block only with this layout, and `take` gave
                    // it up.
                    unsafe { System.dealloc(block, layout(size)) };
                }
            }
        });
    }
}

/// The allocator.
pub struct Heap;
// SAFETY: [A46 I2] a small block always has the layout of its size, so `small` finds its list
// again. Nothing here unwinds, as each number of a size is below SIZES.
unsafe impl GlobalAlloc for Heap {
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        let Some(size) = small(asked) else {
            // SAFETY: [caller A46] the caller keeps the rules of this very function.
            return unsafe { System.alloc(asked) };
        };
        let kept = LISTS.with(|lists| lists.take(size));
        // SAFETY: [A46] the layout of a size is not empty.
        kept.unwrap_or_else(|| unsafe { System.alloc(layout(size)) })
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        if small(asked).is_none() {
            // SAFETY: [caller A46] the caller keeps the rules of this very function.
            return unsafe { System.alloc_zeroed(asked) };
        }
        // SAFETY: [caller] as above.
        let block = unsafe { self.alloc(asked) };
        if !block.is_null() {
            // SAFETY: [local] the block is new, and has at least the size that the caller asked
            // for.
            unsafe { block.write_bytes(0, asked.size()) };
        }
        block
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        let Some(size) = small(asked) else {
            // SAFETY: [A46 I2] a large block came from the system with the same layout.
            return unsafe { System.dealloc(block, asked) };
        };
        // SAFETY: [I2] `alloc` got the block with the layout of its size, and the caller gives it
        // up.
        if !LISTS.with(|lists| unsafe { lists.put(block, size) }) {
            // SAFETY: [A46 I2] as above, and `put` did not take it.
            unsafe { System.dealloc(block, layout(size)) };
        }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        // SAFETY: [caller] the caller promises that this is a valid layout.
        let new = unsafe { Layout::from_size_align_unchecked(size, asked.align()) };
        match (small(asked), small(new)) {
            // SAFETY: [A46 I2] a large block came from the system with the same layout.
            (None, None) => unsafe { System.realloc(block, asked, size) },
            (Some(old), Some(new)) if old == new => block,
            _ => {
                // SAFETY: [caller] the caller keeps the rules for the new size.
                let other = unsafe { self.alloc(new) };
                if !other.is_null() {
                    let count = asked.size().min(size);
                    // SAFETY: [caller] both blocks have that many bytes, and the new one is another
                    // one. The caller gives the old one up.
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
        // SAFETY: [local] the block has this size.
        unsafe { block.write_bytes(byte, size) };
    };
    let whole = |block: *mut u8, size: usize, byte: u8| {
        // SAFETY: [local] the block has this size, and `fill` or `alloc_zeroed` wrote all of it.
        let bytes = unsafe { std::slice::from_raw_parts(block, size) };
        assert!(bytes.iter().all(|b| *b == byte), "{size}");
    };
    let sizes = [1, 8, 15, 16, 17, 32, 1000, 1023, 1024, 1025, 5000];
    let of = |size: usize| Layout::from_size_align(size, 8).unwrap();
    // Miri runs this too, some thousand times slower.
    let (count, rounds) = if cfg!(miri) { (44, 2) } else { (200, 50) };
    let work = || {
        let _keeper = keep();
        for round in 0..rounds {
            let mut all = Vec::new();
            for (at, size) in sizes.into_iter().cycle().take(count).enumerate() {
                let byte = at as u8;
                // SAFETY: [local] no size is 0.
                let block = unsafe { Heap.alloc(of(size)) };
                fill(block, size, byte);
                all.push((block, size, byte));
            }
            for (at, (block, size, byte)) in all.iter_mut().enumerate() {
                let new = sizes[(at + round) % sizes.len()];
                // SAFETY: [local] the block has this layout, and the new size is not 0.
                *block = unsafe { Heap.realloc(*block, of(*size), new) };
                whole(*block, new.min(*size), *byte);
                fill(*block, new, *byte);
                *size = new;
            }
            for (block, size, byte) in all {
                whole(block, size, byte);
                // SAFETY: [local] the block has this layout, and nothing uses it any more.
                unsafe { Heap.dealloc(block, of(size)) };
                // SAFETY: [local] no size is 0.
                let block = unsafe { Heap.alloc_zeroed(of(size)) };
                whole(block, size, 0);
                // SAFETY: [local] as before.
                unsafe { Heap.dealloc(block, of(size)) };
            }
            let kept = LISTS.with(|lists| lists.bytes.get());
            assert!((1..=MOST).contains(&kept), "{kept}");
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(work);
        }
    });
    work();
    // Without a keeper, this thread has nothing aside, and puts nothing there.
    // SAFETY: [local] the size is not 0.
    let block = unsafe { Heap.alloc(of(8)) };
    // SAFETY: [local] the block has this layout, and nothing uses it any more.
    unsafe { Heap.dealloc(block, of(8)) };
    LISTS.with(|lists| {
        assert_eq!(lists.bytes.get(), 0);
        assert!(lists.first.iter().all(|first| first.get().is_null()));
    });
}
