//! Following programs with ptrace(2), for strace: attaching without a signal, the calls
//! as the kernel tells them, the memory of a thread, and changes to a call.
//!
//! The requests, options, and layouts are those of ptrace(2) and of the kernel's public
//! header linux/ptrace.h. What is read is checked by the kernel, and an address of the other
//! process never becomes a pointer here.
use crate::calls::{call, number};
use std::io;

const SEIZE: usize = 0x4206;
const INTERRUPT: usize = 0x4207;
const LISTEN: usize = 0x4208;
const CONT: usize = 7;
const DETACH: usize = 17;
const SYSCALL: usize = 24;
const GETEVENTMSG: usize = 0x4201;
const GETSIGINFO: usize = 0x4202;
const GET_SYSCALL_INFO: usize = 0x420e;

/// What to ask of [`seize`], besides the mark on stops at system calls, which is always asked for.
#[derive(Clone, Copy, Default)]
pub struct Follow {
    /// Trace the children and threads that it makes too.
    pub children: bool,
    /// Stop where a filter of [`crate::privilege::filter_system_calls`] says so.
    pub filter: bool,
    /// End it when the tracer ends.
    pub kill: bool,
}

/// One request without memory of ours.
fn ask(request: usize, thread: i32, address: usize, data: usize) -> io::Result<()> {
    // SAFETY: each request here takes integers, and no pointer of this process.
    unsafe { call(number::PTRACE, [request, thread as usize, address, data, 0, 0]) }.map(drop)
}

/// Whether the kernel has ptrace(2) in the form that this needs.
pub fn is_there() -> bool {
    const ENOSYS: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) { 38 } else { 78 };
    // No process has the ID 0, so this changes nothing.
    ask(INTERRUPT, 0, 0, 0).err().and_then(|error| error.raw_os_error()) != Some(ENOSYS)
}

/// Trace a thread, which goes on as it was.
pub fn seize(thread: i32, follow: Follow) -> io::Result<()> {
    // PTRACE_O_TRACESYSGOOD and _TRACEEXEC.
    let mut options = 1 | 1 << 4;
    if follow.children {
        // PTRACE_O_TRACEFORK, _TRACEVFORK, and _TRACECLONE.
        options |= 1 << 1 | 1 << 2 | 1 << 3;
    }
    if follow.filter {
        options |= 1 << 7;
    }
    if follow.kill {
        options |= 1 << 20;
    }
    ask(SEIZE, thread, 0, options)
}

/// Stop a seized thread, which then says [`Event::Stop`].
pub fn interrupt(thread: i32) -> io::Result<()> {
    ask(INTERRUPT, thread, 0, 0)
}

/// Leave a thread stopped, as its job control wants it, and hear of what comes next.
pub fn listen(thread: i32) -> io::Result<()> {
    ask(LISTEN, thread, 0, 0)
}

/// How far a stopped thread is to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// To where its next call begins or ends.
    Call,
    /// To the next event.
    Event,
}

/// Let a stopped thread go on, with a signal to give it, or 0.
pub fn go(thread: i32, until: Until, signal: i32) -> io::Result<()> {
    let request = if until == Until::Call { SYSCALL } else { CONT };
    ask(request, thread, 0, signal as usize)
}

/// Leave a stopped thread alone from now on, with a signal to give it, or 0.
pub fn detach(thread: i32, signal: i32) -> io::Result<()> {
    ask(DETACH, thread, 0, signal as usize)
}

/// The number that belongs to an event: the ID of a new child, or the old ID of a thread that runs a new program.
pub fn event_message(thread: i32) -> io::Result<u64> {
    let mut message = 0usize;
    let place = &raw mut message as usize;
    // SAFETY: the request writes one word to the live local.
    unsafe { call(number::PTRACE, [GETEVENTMSG, thread as usize, 0, place, 0, 0]) }?;
    Ok(message as u64)
}

/// The siginfo_t of the signal that a thread stopped for.
pub fn signal_info(thread: i32) -> io::Result<[u8; 128]> {
    let mut info = [0u8; 128];
    let place = info.as_mut_ptr() as usize;
    // SAFETY: the request writes a siginfo_t, which is 128 bytes (asm-generic/siginfo.h), to the live array.
    unsafe { call(number::PTRACE, [GETSIGINFO, thread as usize, 0, place, 0, 0]) }?;
    Ok(info)
}

/// Where a stopped thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Point {
    /// Not at a system call.
    None,
    /// At the start of a call. `filtered` says that a filter stopped it there.
    Start { number: u64, arguments: [u64; 6], filtered: bool },
    /// At the end of one, with what it returns. An error is a number below 0.
    End { result: i64, failed: bool },
}

/// What the kernel tells about a stopped thread: struct ptrace_syscall_info.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// The AUDIT_ARCH number of the mode of the processor in which the thread runs.
    pub machine: u32,
    pub instruction: u64,
    pub stack: u64,
    pub point: Point,
}

pub fn place(thread: i32) -> io::Result<Place> {
    // op, arch, instruction_pointer, and stack_pointer. Then nr, args, and what a filter says, or rval and is_error.
    let mut words = [0u64; 11];
    let room = size_of_val(&words);
    let args = [GET_SYSCALL_INFO, thread as usize, room, words.as_mut_ptr() as usize, 0, 0];
    // SAFETY: the request writes at most `room` bytes to the live array.
    unsafe { call(number::PTRACE, args) }?;
    let op = words[0].to_ne_bytes()[0];
    let [_, _, _, _, machine @ ..] = words[0].to_ne_bytes();
    let point = match op {
        // PTRACE_SYSCALL_INFO_ENTRY and _SECCOMP.
        1 | 3 => {
            let mut arguments = [0; 6];
            arguments.copy_from_slice(&words[4..10]);
            Point::Start { number: words[3], arguments, filtered: op == 3 }
        }
        // PTRACE_SYSCALL_INFO_EXIT.
        2 => Point::End { result: words[3] as i64, failed: words[4].to_ne_bytes()[0] != 0 },
        _ => Point::None,
    };
    Ok(Place {
        machine: u32::from_ne_bytes(machine),
        instruction: words[1],
        stack: words[2],
        point,
    })
}

/// struct iovec, for this process or for another one, where the address is only a number.
#[repr(C)]
struct Piece {
    address: usize,
    length: usize,
}

/// Read the memory of a thread in one request, which any thread of the tracer may make, and return how much could be read.
/// There is nothing where only the thread that traces may ask, word by word.
pub fn read_memory_at_once(thread: i32, address: u64, bytes: &mut [u8]) -> Option<usize> {
    let ours = Piece { address: bytes.as_mut_ptr() as usize, length: bytes.len() };
    let theirs = Piece { address: address as usize, length: bytes.len() };
    let args = [thread as usize, &raw const ours as usize, 1, &raw const theirs as usize, 1, 0];
    // SAFETY: process_vm_readv(2) reads the two live records, and writes at most the bytes that `ours` gives it. The
    // kernel checks the address in the other process.
    unsafe { call(number::PROCESS_VM_READV, args) }.ok()
}

/// Read the memory of a thread from an address on, as far as it can be read, and return how much that was. Only the thread
/// that traces can do it.
pub fn read_memory(thread: i32, address: u64, bytes: &mut [u8]) -> usize {
    if let Some(count) = read_memory_at_once(thread, address, bytes) {
        return count;
    }
    // A thread that lets nobody read it in this way (prctl(2), PR_SET_DUMPABLE) can still be asked word by word. The
    // caller's request also fails where the address is wrong, and then so does this one, at the first word.
    let words = crate::trace::read_memory(thread, address, bytes.len());
    bytes[..words.len()].copy_from_slice(&words);
    words.len()
}

/// Write to the memory of a thread.
pub fn write_memory(thread: i32, address: u64, bytes: &[u8]) -> io::Result<usize> {
    let ours = Piece { address: bytes.as_ptr() as usize, length: bytes.len() };
    let theirs = Piece { address: address as usize, length: bytes.len() };
    let args = [thread as usize, &raw const ours as usize, 1, &raw const theirs as usize, 1, 0];
    // SAFETY: process_vm_writev(2) only reads the live records, and the bytes that `ours` names.
    unsafe { call(number::PROCESS_VM_WRITEV, args) }
}

/// The registers of a thread: struct user_regs_struct, in words.
#[cfg(target_arch = "x86_64")]
type Registers = [u64; 27];
#[cfg(not(target_arch = "x86_64"))]
type Registers = [u64; 34];

/// NT_PRSTATUS, and what sets the number of a call on ARM64: NT_ARM_SYSTEM_CALL (elf.h).
const NT_PRSTATUS: usize = 1;
#[cfg(not(target_arch = "x86_64"))]
const NT_ARM_SYSTEM_CALL: usize = 0x404;

/// Read or write one set of registers: PTRACE_GETREGSET and PTRACE_SETREGSET.
fn register_set(thread: i32, write: bool, kind: usize, bytes: *mut u8, length: usize) -> io::Result<()> {
    let piece = Piece { address: bytes as usize, length };
    let request = if write { 0x4205 } else { 0x4204 };
    let args = [request, thread as usize, kind, &raw const piece as usize, 0, 0];
    // SAFETY: the callers below give a live array of `length` bytes. The kernel reads or writes at most
    // that much of it, and then the length in the live record.
    unsafe { call(number::PTRACE, args) }.map(drop)
}

/// The registers of a stopped thread, in the order of struct user_regs_struct.
pub fn registers(thread: i32) -> io::Result<Vec<u64>> {
    let mut registers: Registers = [0; size_of::<Registers>() / 8];
    register_set(thread, false, NT_PRSTATUS, registers.as_mut_ptr().cast(), size_of::<Registers>())?;
    Ok(registers.to_vec())
}

fn change(thread: i32, change: impl FnOnce(&mut Registers)) -> io::Result<()> {
    let mut registers: Registers = [0; size_of::<Registers>() / 8];
    let length = size_of::<Registers>();
    register_set(thread, false, NT_PRSTATUS, registers.as_mut_ptr().cast(), length)?;
    change(&mut registers);
    register_set(thread, true, NT_PRSTATUS, registers.as_mut_ptr().cast(), length)
}

/// Make another call of the one that a thread is about to begin. -1 is none, which fails with ENOSYS.
#[cfg(target_arch = "x86_64")]
pub fn set_call(thread: i32, number: i64) -> io::Result<()> {
    // orig_rax is word 15.
    change(thread, |registers| registers[15] = number as u64)
}
#[cfg(not(target_arch = "x86_64"))]
pub fn set_call(thread: i32, number: i64) -> io::Result<()> {
    let mut number = number as i32;
    register_set(thread, true, NT_ARM_SYSTEM_CALL, (&raw mut number).cast(), 4)
}

/// Change what the call that a thread is about to end returns.
pub fn set_result(thread: i32, result: i64) -> io::Result<()> {
    // rax is word 10, and x0 is word 0.
    let word = if cfg!(target_arch = "x86_64") { 10 } else { 0 };
    change(thread, |registers| registers[word] = result as u64)
}

/// Why a thread stopped, or that it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A call begins or ends.
    Call,
    /// A signal is on its way to it.
    Signal(i32),
    /// It has a new child or thread, whose ID [`event_message`] tells.
    Child,
    /// It runs a new program.
    Program,
    /// A filter stopped it at the start of a call.
    Filter,
    /// Its process stopped with this signal, or it stopped for [`interrupt`] or for its first time, with SIGTRAP.
    Stop(i32),
    /// It ended with a status.
    Exited(i32),
    /// A signal ended it. The second value says whether it left a core dump.
    Killed(i32, bool),
}

/// The time that a process took, in nanoseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Times {
    pub user: u64,
    pub system: u64,
}

fn event(status: i32) -> Event {
    const SIGTRAP: i32 = 5;
    // waitpid(2): the low byte is 0x7f for a stopped process, whose signal is in the next one. ptrace(2) puts
    // its event in the third.
    if status & 0xff != 0x7f {
        return match status & 0x7f {
            0 => Event::Exited(status >> 8 & 0xff),
            signal => Event::Killed(signal, status & 0x80 != 0),
        };
    }
    let signal = status >> 8 & 0xff;
    match status >> 16 {
        0 if signal == SIGTRAP | 0x80 => Event::Call,
        0 => Event::Signal(signal),
        // PTRACE_EVENT_FORK, _VFORK, and _CLONE.
        1..=3 => Event::Child,
        4 => Event::Program,
        7 => Event::Filter,
        // PTRACE_EVENT_STOP, and what may come later.
        _ => Event::Stop(signal),
    }
}

/// Wait for the next event of any thread that is traced, or say that there is none yet if `hang` is not set. ECHILD
/// means that none is left, and EINTR that a signal came first. The time that the process took is only asked for with
/// `times`, because the kernel needs a moment for it.
pub fn wait(hang: bool, times: Option<&mut Times>) -> io::Result<Option<(i32, Event)>> {
    // __WALL, for threads as well, and WNOHANG.
    let options = 0x4000_0000 | usize::from(!hang);
    let mut status = 0i32;
    // struct rusage: ru_utime and ru_stime, in seconds and microseconds, and 14 words more.
    let mut usage = [0i64; 18];
    let record = if times.is_some() { usage.as_mut_ptr() as usize } else { 0 };
    // SAFETY: wait4(2) writes one int to the live local, and one record of 144 bytes to the live array if it gets it.
    let thread = unsafe { call(number::WAIT4, [usize::MAX, &raw mut status as usize, options, record, 0, 0]) }?;
    if let Some(times) = times {
        let time = |at: usize| (usage[at] * 1_000_000 + usage[at + 1]) as u64 * 1000;
        *times = Times { user: time(0), system: time(2) };
    }
    Ok((thread != 0).then(|| (thread as i32, event(status))))
}

/// Wait like [`wait`], but only look. If the thread that comes next has ended, its ID is the result: the kernel still tells
/// of it until `wait` returns it.
pub fn next_ended(hang: bool) -> io::Result<Option<i32>> {
    // WNOWAIT, WEXITED, and WSTOPPED, with __WALL and WNOHANG as above.
    let options = 0x4100_0006 | usize::from(!hang);
    // siginfo_t: the reason is in the third number, and the ID in the fifth.
    let mut info = [0i32; 32];
    // SAFETY: waitid(2) writes one siginfo_t, which is 128 bytes, to the live array.
    unsafe { call(number::WAITID, [0, 0, info.as_mut_ptr() as usize, options, 0, 0]) }?;
    // CLD_EXITED, CLD_KILLED, and CLD_DUMPED.
    Ok(matches!(info[2], 1..=3).then_some(info[4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_become_events() {
        let stopped = |signal: i32, event: i32| event << 16 | signal << 8 | 0x7f;
        assert_eq!(event(3 << 8), Event::Exited(3));
        assert_eq!(event(9), Event::Killed(9, false));
        assert_eq!(event(11 | 0x80), Event::Killed(11, true));
        assert_eq!(event(stopped(0x85, 0)), Event::Call);
        assert_eq!(event(stopped(5, 0)), Event::Signal(5));
        assert_eq!(event(stopped(5, 3)), Event::Child);
        assert_eq!(event(stopped(5, 4)), Event::Program);
        assert_eq!(event(stopped(5, 7)), Event::Filter);
        assert_eq!(event(stopped(20, 128)), Event::Stop(20));
    }
}
