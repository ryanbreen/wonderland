//! Memory that a process and the children it forks later have in common.
use std::{io, ops::Deref, ptr::NonNull, sync::atomic::AtomicU64};

/// Words that every process has at once, zeros at first. Only atomic words can be there, since
/// any of the processes can change them at any time.
pub struct Common {
    place: NonNull<AtomicU64>,
    count: usize,
}

/// PROT_READ and PROT_WRITE of mmap(2), which are the same everywhere.
#[cfg(not(target_os = "breenix"))]
const ACCESS: i32 = 1 | 2;
/// MAP_SHARED and MAP_ANONYMOUS.
#[cfg(not(target_os = "breenix"))]
const KIND: i32 = 1 | if cfg!(target_os = "linux") {
    0x20
} else {
    0x1000
};
#[cfg(not(target_os = "breenix"))]
extern "C" {
    fn mmap(place: *mut u8, size: usize, access: i32, kind: i32, fd: i32, at: i64) -> *mut u8;
    fn munmap(place: *mut u8, size: usize) -> i32;
}

// SAFETY: every word is atomic, and the memory stays where it is until the drop, which is the
// only one.
unsafe impl Send for Common {}
// SAFETY: the same.
unsafe impl Sync for Common {}

impl Common {
    pub fn new(count: usize) -> io::Result<Self> {
        let size = count.checked_mul(8).filter(|size| *size > 0);
        let size = size.ok_or(io::ErrorKind::InvalidInput)?;
        #[cfg(not(target_os = "breenix"))]
        let place = {
            // SAFETY: a new mapping at a place that the system chooses touches no memory that
            // anything has.
            let place = unsafe { mmap(std::ptr::null_mut(), size, ACCESS, KIND, -1, 0) };
            if place as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            place
        };
        #[cfg(target_os = "breenix")]
        let place = {
            use libbreenix::memory;
            let access = memory::PROT_READ | memory::PROT_WRITE;
            let kind = memory::MAP_SHARED | memory::MAP_ANONYMOUS;
            memory::mmap(std::ptr::null_mut(), size, access, kind, -1, 0)
                .map_err(crate::os_error)?
        };
        let place = NonNull::new(place.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { place, count })
    }
}
impl Deref for Common {
    type Target = [AtomicU64];
    fn deref(&self) -> &[AtomicU64] {
        // SAFETY: the mapping has `count` words, begins on a page, and lasts as long as this
        // value. Zeros are a valid AtomicU64, and all access goes through atomic operations.
        unsafe { std::slice::from_raw_parts(self.place.as_ptr(), self.count) }
    }
}
impl Drop for Common {
    fn drop(&mut self) {
        let (place, size) = (self.place.as_ptr().cast(), self.count * 8);
        // SAFETY: this is the whole mapping that `new` made, and nothing borrows it any more.
        #[cfg(not(target_os = "breenix"))]
        let _ = unsafe { munmap(place, size) };
        #[cfg(target_os = "breenix")]
        let _ = libbreenix::memory::munmap(place, size);
    }
}

#[test]
fn a_child_and_its_parent() {
    use std::sync::atomic::Ordering::SeqCst;
    let words = Common::new(1000).unwrap();
    assert!(words.len() == 1000 && words[999].load(SeqCst) == 0);
    match crate::shell::fork().unwrap() {
        crate::shell::Fork::Child => {
            words[999].store(7, SeqCst);
            // The harness of the tests is not to end twice.
            let _ = crate::process::kill(std::process::id() as i32, 9);
        }
        crate::shell::Fork::Parent(pid) => {
            let _ = crate::shell::wait(pid, true, false);
            assert_eq!(words[999].load(SeqCst), 7);
        }
    }
}
