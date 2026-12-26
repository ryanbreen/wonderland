//! A memory allocator for tests, which knows how much memory a thread has. No program links it.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// The bytes that this thread asked for and that no one gave back here, and the most that
    /// this has been since `reset`. Another thread can free a block, so the first can be below
    /// zero.
    static HELD: Cell<isize> = const { Cell::new(0) };
    static MOST: Cell<isize> = const { Cell::new(0) };
}
fn count(more: usize, less: usize) {
    let held = HELD
        .get()
        .wrapping_add_unsigned(more)
        .wrapping_sub_unsigned(less);
    HELD.set(held);
    MOST.set(MOST.get().max(held));
}
/// Measure from here on.
pub fn reset() {
    HELD.set(0);
    MOST.set(0);
}
/// The most bytes that this thread had at once since `reset`, on top of what it had then.
pub fn most() -> usize {
    MOST.get().max(0) as usize
}

/// The allocator, for `#[global_allocator]`.
pub struct Measured;
// SAFETY: [A46] every block is one of the system's allocator, with the layout that the caller
// gives. Nothing here unwinds, and the thread-local numbers need no memory and have no destructor.
unsafe impl GlobalAlloc for Measured {
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        count(asked.size(), 0);
        // SAFETY: [caller A46] the caller keeps the rules of this very function.
        unsafe { System.alloc(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        count(asked.size(), 0);
        // SAFETY: [caller A46] the caller keeps the rules of this very function.
        unsafe { System.alloc_zeroed(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        count(0, asked.size());
        // SAFETY: [caller A46] the block came from the system with this layout.
        unsafe { System.dealloc(block, asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        count(size, asked.size());
        // SAFETY: [caller A46] the block came from the system with this layout, and the caller
        // promises that the new size is a valid one.
        unsafe { System.realloc(block, asked, size) }
    }
}
