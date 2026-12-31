//! Memory for secrets that stay for a while: it never goes to a swap file, and into no core file.
use std::{
    alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout},
    io,
    ops::{Deref, DerefMut},
    ptr::NonNull,
    slice,
};

/// Pages of its own, which the kernel keeps in memory where it lets the process do that. They are
/// zero at first, and are wiped before the allocator gets them back.
pub struct Vault {
    place: NonNull<u8>,
    layout: Layout,
    locked: bool,
}
// SAFETY: this owns its memory, and gives it away as a slice alone, by the usual rules.
unsafe impl Send for Vault {}
// SAFETY: as above.
unsafe impl Sync for Vault {}

/// More than a page anywhere, so that no page is shared with something else.
const PAGE: usize = 64 << 10;

impl Vault {
    /// Room for `size` bytes at least, which is a number above zero.
    pub fn new(size: usize) -> Self {
        let size = size.max(1).next_multiple_of(PAGE);
        // This can only fail for a size that no memory has.
        let layout = Layout::from_size_align(size, PAGE).unwrap_or(Layout::new::<[u8; PAGE]>());
        // SAFETY: the size of the layout is not zero.
        let place = unsafe { alloc_zeroed(layout) };
        let Some(place) = NonNull::new(place) else {
            handle_alloc_error(layout)
        };
        // SAFETY: the pages are ours alone and stay until `drop`. Neither call changes a byte.
        let locked = unsafe { lock(place.as_ptr(), layout.size()) }.is_ok();
        Self {
            place,
            layout,
            locked,
        }
    }
    /// Whether the kernel keeps it in memory. A limit (ulimit -l) can be in the way of that.
    pub fn is_locked(&self) -> bool {
        self.locked
    }
}
impl Deref for Vault {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: the memory has this size, was zero at first, and lives as long as this.
        unsafe { slice::from_raw_parts(self.place.as_ptr(), self.layout.size()) }
    }
}
impl DerefMut for Vault {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and nobody else has it while this is borrowed for a change.
        unsafe { slice::from_raw_parts_mut(self.place.as_ptr(), self.layout.size()) }
    }
}
impl Drop for Vault {
    fn drop(&mut self) {
        crate::wipe(self);
        // SAFETY: the memory came from `alloc_zeroed` with this layout, and nothing has it after
        // this. It may go to a swap file and a core file again, now that nothing is in it.
        unsafe {
            unlock(self.place.as_ptr(), self.layout.size());
            dealloc(self.place.as_ptr(), self.layout);
        }
    }
}

// SAFETY: the declarations are those of mlock(2), munlock(2), and madvise(2) on these systems.
#[cfg(not(target_os = "breenix"))]
unsafe extern "C" {
    fn mlock(place: *const u8, size: usize) -> i32;
    fn munlock(place: *const u8, size: usize) -> i32;
    #[cfg(not(target_os = "macos"))]
    fn madvise(place: *mut u8, size: usize, advice: i32) -> i32;
}
/// madvise(2): MADV_DONTDUMP and MADV_DODUMP, and MADV_NOCORE and MADV_CORE of FreeBSD.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const ADVICE: [i32; 2] = [16, 17];
#[cfg(target_os = "freebsd")]
const ADVICE: [i32; 2] = [8, 9];
#[cfg(target_os = "breenix")]
mod number {
    #[cfg(target_arch = "aarch64")]
    pub const ALL: [usize; 3] = [228, 229, 233];
    #[cfg(target_arch = "x86_64")]
    pub const ALL: [usize; 3] = [149, 150, 28];
}

/// # Safety
///
/// The pages have to be the caller's own.
#[cfg(not(target_os = "breenix"))]
unsafe fn lock(place: *mut u8, size: usize) -> io::Result<()> {
    // SAFETY: the caller vouches for the pages, whose bytes stay as they are.
    unsafe {
        // Without it the limit on core files is what keeps them out of one.
        #[cfg(not(target_os = "macos"))]
        madvise(place, size, ADVICE[0]);
        match mlock(place, size) {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
/// # Safety
///
/// As for `lock`.
#[cfg(not(target_os = "breenix"))]
unsafe fn unlock(place: *mut u8, size: usize) {
    // SAFETY: as above.
    unsafe {
        munlock(place, size);
        #[cfg(not(target_os = "macos"))]
        madvise(place, size, ADVICE[1]);
    }
}
/// # Safety
///
/// The pages have to be the caller's own.
#[cfg(target_os = "breenix")]
unsafe fn lock(place: *mut u8, size: usize) -> io::Result<()> {
    let place = place as usize;
    // SAFETY: the caller vouches for the pages, whose bytes stay as they are.
    unsafe {
        let _ = crate::calls::call(number::ALL[2], [place, size, ADVICE[0] as usize, 0, 0, 0]);
        crate::calls::call(number::ALL[0], [place, size, 0, 0, 0, 0]).map(drop)
    }
}
/// # Safety
///
/// As for `lock`.
#[cfg(target_os = "breenix")]
unsafe fn unlock(place: *mut u8, size: usize) {
    let place = place as usize;
    // SAFETY: as above.
    unsafe {
        let _ = crate::calls::call(number::ALL[1], [place, size, 0, 0, 0, 0]);
        let _ = crate::calls::call(number::ALL[2], [place, size, ADVICE[1] as usize, 0, 0, 0]);
    }
}

#[test]
fn it_is_memory_like_any_other() {
    let mut own = Vault::new(1);
    assert!(own.len() >= PAGE && own.iter().all(|b| *b == 0));
    own[7] = 9;
    let last = own.len() - 1;
    own[last] = 3;
    assert_eq!((own[7], own[last]), (9, 3));
}
