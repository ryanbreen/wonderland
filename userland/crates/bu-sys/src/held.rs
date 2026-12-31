//! An allocator that knows how many bytes the program holds, for a limit on what somebody
//! else's document may take. A program names it as its `#[global_allocator]`, around the
//! allocator that it would have without.
use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// A block counts before it is there, so this never goes below zero.
static HELD: AtomicUsize = AtomicUsize::new(0);

/// The bytes that the program asked for and has not given back, or 0 without this allocator.
pub fn bytes() -> usize {
    HELD.load(Relaxed)
}

/// The allocator, around another one.
pub struct Held<A>(pub A);

// SAFETY: every call goes to the other allocator as it came, and so does what that returns. The
// numbers beside it need no memory, and nothing here unwinds.
unsafe impl<A: GlobalAlloc> GlobalAlloc for Held<A> {
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        HELD.fetch_add(asked.size(), Relaxed);
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { self.0.alloc(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        HELD.fetch_add(asked.size(), Relaxed);
        // SAFETY: the caller keeps the rules of this very function.
        unsafe { self.0.alloc_zeroed(asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        HELD.fetch_sub(asked.size(), Relaxed);
        // SAFETY: the block came from the other allocator with this layout.
        unsafe { self.0.dealloc(block, asked) }
    }
    /// # Safety
    ///
    /// As in the trait.
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        HELD.fetch_add(size.wrapping_sub(asked.size()), Relaxed);
        // SAFETY: the block came from the other allocator with this layout, and the caller
        // promises that the new size is a valid one.
        unsafe { self.0.realloc(block, asked, size) }
    }
}
