use std::{fs::File, io, os::fd::AsRawFd};

#[cfg(not(target_os = "breenix"))]
extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn mincore(addr: *mut u8, len: usize, pages: *mut u8) -> i32;
    fn munmap(addr: *mut u8, len: usize) -> i32;
}

/// What the kernel knows of a file's pages: `struct cachestat`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CachedPages {
    pub resident: u64,
    pub dirty: u64,
    pub writeback: u64,
    pub evicted: u64,
    pub recently_evicted: u64,
}

/// Count the pages of a file with cachestat(2). It is Unsupported on Linux
/// before 6.5 and on the other systems. A newer Linux tells only a user who owns
/// the file or may write to it.
pub fn cached_pages(file: &File) -> io::Result<CachedPages> {
    // struct cachestat_range: an offset, and a length that is zero for the rest.
    let range = [0u64; 2];
    let mut found = CachedPages::default();
    let args = [file.as_raw_fd() as usize, range.as_ptr() as usize, (&raw mut found) as usize, 0, 0, 0];
    // SAFETY: [A1 A7] the kernel reads the 16 bytes of the range, and writes the five counts. Both
    // outlive the call.
    unsafe { crate::calls::call(crate::calls::shared::CACHESTAT, args) }.map(|_| found)
}

/// The size of a page: sysconf(3) `_SC_PAGESIZE`.
pub fn page_size() -> io::Result<u64> {
    let known = crate::configuration::system(30)?.filter(|&n| n > 0);
    Ok(known.ok_or(io::ErrorKind::Unsupported)? as u64)
}

/// Count the resident pages of a file with mincore(2), without touching its
/// contents. Use bounded, page-aligned windows even on sparse files.
pub fn resident_pages(file: &File, len: u64) -> io::Result<u64> {
    // The size that the kernel counts by. With a larger one, mincore(2) would
    // write past the vector.
    let page = page_size()?;
    let mut count = 0;
    let mut offset = 0;
    while offset < len {
        let size = (len - offset).min(page * 4096);
        let mut vec = vec![0u8; size.div_ceil(page) as usize];
        let size = size as usize;
        #[cfg(not(target_os = "breenix"))]
        {
            // SAFETY: [A36] Map a nonempty aligned window privately with PROT_READ. Never
            // dereference it, even if the file shrinks.
            let addr = unsafe {
                mmap(
                    std::ptr::null_mut(),
                    size,
                    1,
                    2,
                    file.as_raw_fd(),
                    offset as i64,
                )
            };
            if addr as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: [A36 A37] the mapping is live and the vector holds one byte per page.
            let result = unsafe { mincore(addr, size, vec.as_mut_ptr()) };
            let error = (result != 0).then(io::Error::last_os_error);
            // SAFETY: [A36] release the exact window above, including on query failure.
            if unsafe { munmap(addr, size) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(e) = error {
                return Err(e);
            }
        }
        #[cfg(target_os = "breenix")]
        {
            use libbreenix::{error::Error, memory, syscall::raw};
            #[cfg(target_arch = "aarch64")]
            const MINCORE: u64 = 232;
            #[cfg(target_arch = "x86_64")]
            const MINCORE: u64 = 27;
            let addr = memory::mmap(
                std::ptr::null_mut(),
                size,
                memory::PROT_READ,
                memory::MAP_PRIVATE,
                file.as_raw_fd(),
                offset as i64,
            )
            .map_err(crate::os_error)?;
            // SAFETY: [A36 A37] The mapping stays live and the vector holds one writable byte for
            // each page, including the partial tail.
            let result = unsafe {
                raw::syscall3(MINCORE, addr as u64, size as u64, vec.as_mut_ptr() as u64)
            };
            memory::munmap(addr, size).map_err(crate::os_error)?;
            Error::from_syscall(result as i64).map_err(crate::os_error)?;
        }
        count += vec.into_iter().filter(|v| v & 1 != 0).count() as u64;
        offset += size as u64;
    }
    Ok(count)
}
