//! openlog(3) keeps the address of the tag, and no document says that closelog(3) lets it go.
//! So the tag of the last message must still be there after the message.
#![cfg(target_os = "macos")]
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A length that nothing else in this test asks for: the tag with its NUL.
const TAG: [u8; 1237] = [b't'; 1237];
static FREED: AtomicUsize = AtomicUsize::new(0);

struct Watch;
// SAFETY: each call goes to the system's allocator unchanged.
unsafe impl GlobalAlloc for Watch {
    /// # Safety
    /// What GlobalAlloc asks for.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller gave the same layout.
        unsafe { System.alloc(layout) }
    }
    /// # Safety
    /// What GlobalAlloc asks for.
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if layout.size() == TAG.len() + 1 {
            // SAFETY: the caller says that the block is live, and it has size bytes.
            let bytes = unsafe { std::slice::from_raw_parts(block, layout.size()) };
            // CString clears its first byte when it goes.
            if bytes[1..TAG.len()] == TAG[1..] {
                FREED.fetch_add(1, Ordering::Relaxed);
            }
        }
        // SAFETY: the caller gave the same block and layout.
        unsafe { System.dealloc(block, layout) }
    }
}
#[global_allocator]
static WATCH: Watch = Watch;

#[test]
fn the_library_never_holds_a_freed_tag() {
    bu_sys::system_log(7, &TAG, b"a test of bu-sys");
    assert_eq!(FREED.load(Ordering::Relaxed), 0, "the tag was freed while openlog(3) may hold it");
    // The next message lets the first tag go, after openlog(3) has the new one.
    bu_sys::system_log(7, b"next", b"a test of bu-sys");
    assert_eq!(FREED.load(Ordering::Relaxed), 1);
}
