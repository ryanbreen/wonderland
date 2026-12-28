//! Start a program on Linux without a copy of the memory of the caller, and without a wait
//! that a stop cannot reach.
//!
//! posix_spawn(3) and vfork(2) make the caller wait in the kernel until the program begins,
//! and nothing but a fatal signal reaches it there. A Ctrl-Z that stops the new process just
//! before its program begins leaves the caller waiting, so whoever waits for the caller to
//! stop waits forever. Here the caller waits in read(2) instead, and stops too. The other end
//! of that pipe closes when the program begins.
use super::pointers;
use crate::{os::abi::signals, signal::Sigaction, SignalSet};
use std::{
    alloc::{alloc, dealloc, Layout},
    ffi::{c_char, c_int, c_void, CStr, CString},
    io::{self, Read},
    ptr,
    sync::atomic::{
        AtomicI32, AtomicPtr,
        Ordering::{AcqRel, Acquire, Relaxed},
    },
};

/// clone(2), as the rust-lang libc crate has them for Linux.
const CLONE_VM: c_int = 0x100;
const SIGCHLD: c_int = 17;

/// What the new process does needs far less, also in a debug build.
const STACK: Layout = match Layout::from_size_align(64 << 10, 16) {
    Ok(layout) => layout,
    Err(_) => panic!(),
};

/// A block of `STACK`, which no process uses.
struct Stack(*mut u8);
/// The last one, for the next program. A loop starts thousands of them.
static SPARE: AtomicPtr<u8> = AtomicPtr::new(ptr::null_mut());
impl Stack {
    fn new() -> io::Result<Self> {
        let mut block = SPARE.swap(ptr::null_mut(), Acquire);
        if block.is_null() {
            // SAFETY: the layout has a size.
            block = unsafe { alloc(STACK) };
        }
        match block.is_null() {
            true => Err(io::ErrorKind::OutOfMemory.into()),
            false => Ok(Self(block)),
        }
    }
}
impl Drop for Stack {
    fn drop(&mut self) {
        let other = SPARE.swap(self.0, AcqRel);
        if !other.is_null() {
            // SAFETY: `new` got this block with the same layout, and only `SPARE` had it.
            unsafe { dealloc(other, STACK) };
        }
    }
}

/// What the new process reads. Only `error` changes while both processes run.
struct Order<'a> {
    path: &'a CStr,
    args: &'a [*const c_char],
    env: &'a [*const c_char],
    /// The signals that go back to their default action.
    defaults: u64,
    mask: SignalSet,
    error: AtomicI32,
}

/// Become the program. This runs in the memory of the caller, on a stack of its own, while the
/// caller waits. It takes no lock and no memory.
extern "C" fn begin(order: *mut c_void) -> c_int {
    extern "C" {
        fn _exit(status: c_int) -> !;
        fn execve(
            path: *const c_char,
            args: *const *const c_char,
            env: *const *const c_char,
        ) -> c_int;
    }
    // SAFETY: `start` gives the address of its order, which outlives this process or its use
    // of the memory, and which nobody else borrows for writing.
    let order = unsafe { &*order.cast::<Order>() };
    // A handler of the caller must not run here, where it would change the caller's memory.
    for number in (1..=64).filter(|n| order.defaults >> (n - 1) & 1 != 0) {
        let _ = signals::act(number, Some(&Sigaction::default()), None);
    }
    let _ = order.mask.restore();
    // SAFETY: execve(2) only reads the terminated path and two null-terminated arrays of
    // terminated strings, which outlive the call.
    unsafe { execve(order.path.as_ptr(), order.args.as_ptr(), order.env.as_ptr()) };
    let error = io::Error::last_os_error();
    order.error.store(error.raw_os_error().unwrap_or(0), Relaxed);
    // SAFETY: _exit(2) takes an integer, and runs nothing of the caller's.
    unsafe { _exit(127) }
}

pub fn start(
    path: &CStr,
    args: &[CString],
    env: &[CString],
    defaults: SignalSet,
    endings: SignalSet,
) -> io::Result<i32> {
    extern "C" {
        fn clone(
            begin: extern "C" fn(*mut c_void) -> c_int,
            stack: *mut c_void,
            flags: c_int,
            order: *mut c_void,
            ...
        ) -> c_int;
    }
    let (args, env) = (pointers(args), pointers(env));
    let (mut begun, end) = io::pipe()?;
    let stack = Stack::new()?;
    let handled = signals::handled();
    // No signal may come between the start of the process and its own actions.
    let mask = SignalSet(signals::signal_mask()?).block()?;
    let order = Order {
        path,
        args: &args,
        env: &env,
        defaults: defaults.0 | handled,
        mask,
        error: AtomicI32::new(0),
    };
    // SAFETY: the process begins with a function of the right type, at the end of a block that
    // stays until it is done with it, which has the alignment that both processors ask for.
    // It shares this memory, but `begin` changes only its stack and `order.error`. The order
    // and what it names live until the read below ends, which is when the process has another
    // program or has ended.
    let pid = unsafe {
        let top = stack.0.add(STACK.size()).cast();
        clone(begin, top, CLONE_VM | SIGCHLD, (&raw const order).cast_mut().cast())
    };
    let failed = (pid < 0).then(io::Error::last_os_error);
    drop(end);
    if failed.is_none() {
        super::pass_endings(pid, endings, mask);
    }
    // From here on a signal can stop this process, or end it. One that has a handler waits, so
    // that `errno` belongs to the new process.
    let _ = SignalSet(mask.0 | handled).restore();
    if failed.is_none() {
        while begun.read(&mut [0]).is_err() {}
    }
    if handled != 0 {
        let _ = mask.restore();
    }
    if let Some(error) = failed {
        return Err(error);
    }
    match order.error.load(Relaxed) {
        0 => Ok(pid),
        code => {
            // It has ended, or does so without delay.
            while super::wait(pid, true, false).is_err_and(|e| e.kind() == io::ErrorKind::Interrupted) {}
            Err(io::Error::from_raw_os_error(code))
        }
    }
}
