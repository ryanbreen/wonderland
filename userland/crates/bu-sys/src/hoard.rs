//! A memory allocator for a program that makes very many small blocks and keeps most of them.
//!
//! A shell has a few hundred small blocks for each function that it reads. The allocator of musl
//! asks the system for a few pages at a time, and keeps some bytes of its own with each block.
//! Here, small blocks are cut from large pieces one after another. A block that is freed waits
//! for the next one of its size, and never goes back to the system. Large blocks are the
//! system allocator's, and a few of them wait for the next one too: a list that grows and goes
//! over and over would have the kernel clear the same pages each time.
//!
//! Each thread has lists of its own. When it ends, its large blocks go back to the system, and
//! the next thread that starts takes its small ones. So threads that come and go take no more
//! than those that run at one time.
//!
//! A program that wants this names [`Hoard`] as its `#[global_allocator]`.
use crate::heap::{keep, layout, small, Large, SIZES, STEP};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::mem::forget;
use std::ptr;
use std::sync::{Mutex, PoisonError};

#[cfg(kani)]
mod proofs;

/// The sizes of the pieces: each is an eighth of what there was before, within these limits.
const FIRST: usize = 32 << 10;
const LAST: usize = 1 << 20;

/// What a thread has. This has no destructor, which an allocator may not have: `ended` hands it
/// on instead.
struct Blocks {
    /// Whether `begin` ran. Until then, all else is empty.
    begun: Cell<bool>,
    /// The first free block of each size, which begins with the address of the next one.
    free: [Cell<*mut u8>; SIZES],
    /// The rest of the last piece.
    rest: Cell<*mut u8>,
    left: Cell<usize>,
    /// The bytes of all pieces.
    all: Cell<usize>,
}
thread_local! {
    static BLOCKS: Blocks = const {
        Blocks {
            begun: Cell::new(false),
            free: [const { Cell::new(ptr::null_mut()) }; SIZES],
            rest: Cell::new(ptr::null_mut()),
            left: Cell::new(0),
            all: Cell::new(0),
        }
    };
}

/// What a thread had that has ended, in one of its own blocks.
struct Left {
    next: *mut Left,
    free: [*mut u8; SIZES],
    rest: *mut u8,
    left: usize,
    all: usize,
}
const LEFT: usize = size_of::<Left>().div_ceil(STEP) - 1;
const _: () = assert!(LEFT < SIZES && align_of::<Left>() <= STEP);
/// The first of them.
struct First(*mut Left);
// SAFETY: who has the first has all of them, and no thread has anything that they lead to.
unsafe impl Send for First {}
static WAITING: Mutex<First> = Mutex::new(First(ptr::null_mut()));

/// Have the system call `ended` when this thread ends. Only programs for Linux have this
/// allocator. macOS frees the memory of `BLOCKS` before it calls such a function.
#[cfg(not(target_os = "linux"))]
fn watch() -> bool {
    false
}
#[cfg(target_os = "linux")]
fn watch() -> bool {
    use std::{
        ffi::{c_int, c_uint, c_void},
        sync::OnceLock,
    };
    extern "C" {
        fn pthread_key_create(key: *mut c_uint, end: extern "C" fn(*mut c_void)) -> c_int;
        fn pthread_setspecific(key: c_uint, value: *const c_void) -> c_int;
    }
    /// Hand on what this thread has. The destructors of its other values can free more blocks
    /// after this: then it begins again, and the system calls this once more.
    extern "C" fn ended(_: *mut c_void) {
        BLOCKS.with(Blocks::end);
    }
    static KEY: OnceLock<Option<c_uint>> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = 0;
        // SAFETY: pthread_key_create(3) writes one key, and `ended` takes any value.
        (unsafe { pthread_key_create(&mut key, ended) } == 0).then_some(key)
    });
    // SAFETY: pthread_setspecific(3) takes a key that there is, and only keeps the address.
    key.is_some_and(|key| unsafe { pthread_setspecific(key, (&raw const KEY).cast()) } == 0)
}
impl Blocks {
    /// Before the first block: take what a thread left that has ended.
    #[cold]
    fn begin(&self) {
        self.begun.set(true);
        if !watch() {
            // What this thread has when it ends is lost then, so it keeps no large blocks.
            return;
        }
        forget(keep());
        let mut first = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let block = first.0;
        if block.is_null() {
            return;
        }
        // SAFETY: `end` wrote it there, and only the holder of the lock reads it.
        let left = unsafe { block.read() };
        first.0 = left.next;
        drop(first);
        for (mine, free) in self.free.iter().zip(left.free) {
            mine.set(free);
        }
        self.rest.set(left.rest);
        self.left.set(left.left);
        self.all.set(left.all);
        // SAFETY: the block has this size, and nobody has it any more.
        unsafe { self.put(block.cast(), LEFT) };
    }
    /// The end of the thread. Without memory for the note, its small blocks are lost.
    #[cfg(target_os = "linux")]
    fn end(&self) {
        drop(keep());
        let block = self.take(LEFT).cast::<Left>();
        if block.is_null() {
            return;
        }
        let mut first = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let left = Left {
            next: first.0,
            free: self.free.each_ref().map(|free| free.replace(ptr::null_mut())),
            rest: self.rest.replace(ptr::null_mut()),
            left: self.left.replace(0),
            all: self.all.replace(0),
        };
        // SAFETY: the block has room for this with its alignment, and is not on a list.
        unsafe { block.write(left) };
        first.0 = block;
        self.begun.set(false);
    }
    #[inline(always)]
    fn ready(&self) {
        if !self.begun.get() {
            self.begin();
        }
    }
    fn take(&self, size: usize) -> *mut u8 {
        let block = self.free[size].get();
        if block.is_null() {
            return self.cut(size);
        }
        // SAFETY: the block is on the list, so `put` wrote the next address to its start, and no
        // one else has used it since then. It is aligned to STEP, which is enough for a pointer.
        self.free[size].set(unsafe { block.cast::<*mut u8>().read() });
        block
    }
    /// A new block of a small size, or null if the system has no memory.
    fn cut(&self, size: usize) -> *mut u8 {
        let bytes = layout(size).size();
        if self.left.get() < bytes {
            if !self.begun.get() {
                self.begin();
                return self.take(size);
            }
            if !self.piece() {
                return ptr::null_mut();
            }
        }
        let block = self.rest.get();
        // SAFETY: the piece has this many bytes from here on, as `left` says.
        self.rest.set(unsafe { block.add(bytes) });
        self.left.set(self.left.get() - bytes);
        block
    }
    /// Get another piece, and put what is left of the last one on its list.
    #[cold]
    fn piece(&self) -> bool {
        let bytes = (self.all.get() / 8).clamp(FIRST, LAST) / STEP * STEP;
        let Ok(asked) = Layout::from_size_align(bytes, STEP) else {
            return false;
        };
        // SAFETY: the size is not 0.
        let piece = unsafe { System.alloc(asked) };
        if piece.is_null() {
            return false;
        }
        if let Some(size) = self.left.get().checked_sub(STEP) {
            // SAFETY: these bytes are the end of a piece, which no one has. They are a multiple of
            // STEP, as all that was cut from it, and fewer than the largest small size.
            unsafe { self.put(self.rest.get(), size / STEP) };
        }
        self.rest.set(piece);
        self.left.set(bytes);
        self.all.set(self.all.get() + bytes);
        true
    }
    /// Keep a block for the next one of its size.
    ///
    /// # Safety
    ///
    /// The block has at least the bytes of this size and the alignment STEP, and the caller gives
    /// it up.
    unsafe fn put(&self, block: *mut u8, size: usize) {
        if self.free[size].get().is_null() {
            self.ready();
        }
        // SAFETY: the block has at least STEP bytes with that alignment, enough for a pointer,
        // and belongs to this function now.
        unsafe { block.cast::<*mut u8>().write(self.free[size].get()) };
        self.free[size].set(block);
    }
}

/// The allocator.
pub struct Hoard;
// SAFETY: a small block is cut from a piece once, with the size and the alignment of its layout,
// and the pieces stay for good. After that it belongs either to the program, or to the list of one
// thread, whichever thread frees it, or to one note in `WAITING`. `end` moves all lists of its
// thread to a note and leaves them empty, and `begin` takes a note off for good, both with the
// lock. So no block is in two places, and none is lost while the system calls `ended` after the
// last block that a thread frees. Other blocks are from `Large`, and `small` tells the two apart
// by the layout, which is the same when a block is freed. Nothing here unwinds, as the numbers of
// the sizes are below SIZES.
//
// No function is copied into its callers: a shell has thousands of them, which would make it
// 200 kB larger and no faster.
unsafe impl GlobalAlloc for Hoard {
    /// # Safety
    ///
    /// As in the trait.
    #[inline(never)]
    unsafe fn alloc(&self, asked: Layout) -> *mut u8 {
        match small(asked) {
            Some(size) => BLOCKS.with(|blocks| blocks.take(size)),
            // SAFETY: the caller keeps the rules of this very function.
            None => unsafe { Large.alloc(asked) },
        }
    }
    /// # Safety
    ///
    /// As in the trait.
    #[inline(never)]
    unsafe fn alloc_zeroed(&self, asked: Layout) -> *mut u8 {
        if small(asked).is_none() {
            // SAFETY: the caller keeps the rules of this very function.
            return unsafe { Large.alloc_zeroed(asked) };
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
    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, asked: Layout) {
        match small(asked) {
            // SAFETY: `alloc` gave a block of this size, and the caller gives it up.
            Some(size) => BLOCKS.with(|blocks| unsafe { blocks.put(block, size) }),
            None => {
                BLOCKS.with(Blocks::ready);
                // SAFETY: a large block came from `Large` with the same layout.
                unsafe { Large.dealloc(block, asked) }
            }
        }
    }
    /// # Safety
    ///
    /// As in the trait.
    #[inline(never)]
    unsafe fn realloc(&self, block: *mut u8, asked: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises that this is a valid layout.
        let new = unsafe { Layout::from_size_align_unchecked(size, asked.align()) };
        match (small(asked), small(new)) {
            (None, None) => {
                BLOCKS.with(Blocks::ready);
                // SAFETY: a large block came from `Large` with the same layout.
                unsafe { Large.realloc(block, asked, size) }
            }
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

/// Each block keeps what is written to it, through every way to change its size, and whichever
/// thread frees it.
#[test]
fn blocks_stay_apart() {
    let of = |size: usize| Layout::from_size_align(size, 8).unwrap();
    let whole = |block: *mut u8, size: usize, byte: u8| {
        assert_eq!(block.align_offset(STEP), 0);
        // SAFETY: the block has this size, and all of it was written.
        let bytes = unsafe { std::slice::from_raw_parts(block, size) };
        assert!(bytes.iter().all(|b| *b == byte), "{size}");
    };
    let sizes = [1, 8, 15, 16, 17, 32, 1000, 1023, 1024, 1025, 5000, 90_000];
    // Miri runs this too, some thousand times slower.
    let (count, rounds) = if cfg!(miri) { (60, 3) } else { (3000, 20) };
    let work = || {
        let mut all = Vec::new();
        for (at, size) in sizes.into_iter().cycle().take(count).enumerate() {
            // SAFETY: no size is 0.
            let block = unsafe { Hoard.alloc_zeroed(of(size)) };
            whole(block, size, 0);
            // SAFETY: the block has this size.
            unsafe { block.write_bytes(at as u8, size) };
            all.push((block as usize, size, at as u8));
        }
        for round in 1..rounds {
            for (at, (block, size, byte)) in all.iter_mut().enumerate() {
                let new = sizes[(at + round) % sizes.len()];
                // SAFETY: the block has this layout, and the new size is not 0.
                let moved = unsafe { Hoard.realloc(*block as *mut u8, of(*size), new) };
                whole(moved, new.min(*size), *byte);
                // SAFETY: the block has this size.
                unsafe { moved.write_bytes(*byte, new) };
                (*block, *size) = (moved as usize, new);
            }
        }
        all
    };
    let lists: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let free = |list: Vec<(usize, usize, u8)>| {
        for (block, size, byte) in list {
            whole(block as *mut u8, size, byte);
            // SAFETY: the block has this layout, and nothing uses it any more.
            unsafe { Hoard.dealloc(block as *mut u8, of(size)) };
        }
    };
    lists.into_iter().for_each(free);
    // This thread gets its blocks from those lists now.
    free(work());
}

/// Threads that come and go one after another take no more memory than one, also for what the
/// destructor of a value of the thread frees, and for what another thread got.
#[cfg(target_os = "linux")]
#[test]
fn a_thread_that_ends_leaves_nothing_behind() {
    struct Late(Cell<Vec<(*mut u8, Layout)>>);
    impl Drop for Late {
        fn drop(&mut self) {
            for (block, asked) in self.0.take() {
                // SAFETY: `work` got the block with this layout, and nothing else has it.
                unsafe { Hoard.dealloc(block, asked) };
            }
        }
    }
    thread_local!(static LATE: Late = const { Late(Cell::new(Vec::new())) });
    let of = |size: usize| Layout::from_size_align(size, 8).unwrap();
    let get = move |size: usize| {
        // SAFETY: no size is 0.
        let block = unsafe { Hoard.alloc(of(size)) };
        // SAFETY: the block has this size.
        unsafe { block.write_bytes(1, size) };
        (block, of(size))
    };
    // How much this process has of the address space, where a file tells it.
    let pages = || -> usize {
        let text = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let first = text.split(' ').next();
        first.and_then(|n| n.parse().ok()).unwrap_or(0)
    };
    let before = pages();
    let count = if cfg!(miri) { 6 } else { 300 };
    let mut places = std::collections::BTreeSet::new();
    for _ in 0..count {
        let other = get(100).0 as usize;
        let work = move || {
            let small = get(40);
            let all = (0..8).map(|_| get(100_000)).chain([get(600), get(24)]);
            LATE.with(|late| late.0.set(all.collect()));
            let (block, asked) = get(200_000);
            // SAFETY: both blocks have these layouts, and nobody uses them any more.
            unsafe {
                Hoard.dealloc(block, asked);
                Hoard.dealloc(other as *mut u8, of(100));
                Hoard.dealloc(small.0, small.1);
            }
            small.0 as usize
        };
        places.insert(std::thread::spawn(work).join().unwrap());
    }
    assert!(places.len() <= 8, "{}", places.len());
    // The large blocks of these threads are 300 MB.
    let more = pages().saturating_sub(before) * 4096;
    assert!(more < 100_000_000, "{more}");
}
