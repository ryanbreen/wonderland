//! bpf(2) on a control group: the sockets that its processes open belong to a
//! network device from the start, as `ip vrf exec` has it.
//!
//! The commands, types, and record layouts are those of bpf(2), and the
//! instructions those of RFC 9669. A host without the call answers ENOSYS.
use crate::calls::call;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};

#[cfg(target_arch = "x86_64")]
const BPF: usize = 321;
#[cfg(not(target_arch = "x86_64"))]
const BPF: usize = 280;
const LOAD: usize = 5;
const ATTACH: usize = 8;

/// One instruction: struct bpf_insn, with the target register in the low half
/// of its byte.
#[repr(C)]
struct Instruction {
    code: u8,
    registers: u8,
    offset: i16,
    value: i32,
}

/// A program for control groups that puts each new socket on `device`, by the
/// index of the device.
pub fn device_program(device: u32) -> io::Result<OwnedFd> {
    const CGROUP_SOCK: u32 = 9;
    const MOVE: u8 = 0xb7;
    const STORE_WORD: u8 = 0x63;
    const EXIT: u8 = 0x95;
    let step = |code, registers, value| Instruction {
        code,
        registers,
        offset: 0,
        value,
    };
    // Register 1 points to the struct bpf_sock, whose first word is the index,
    // and an answer of 1 in register 0 lets the socket be.
    let program = [
        step(MOVE, 3, device as i32),
        step(STORE_WORD, 0x31, 0),
        step(MOVE, 0, 1),
        step(EXIT, 0, 0),
    ];
    let license = c"GPL";
    #[repr(C)]
    struct Load {
        kind: u32,
        count: u32,
        instructions: u64,
        license: u64,
        log_level: u32,
        log_size: u32,
        log: u64,
    }
    let record = Load {
        kind: CGROUP_SOCK,
        count: program.len() as u32,
        instructions: program.as_ptr() as u64,
        license: license.as_ptr() as u64,
        log_level: 0,
        log_size: 0,
        log: 0,
    };
    let args = [
        LOAD,
        &record as *const Load as usize,
        size_of::<Load>(),
        0,
        0,
        0,
    ];
    // SAFETY: the call reads the live record of the size it is given, and the
    // instructions and the string that it points to, which outlive the call.
    let fd = unsafe { call(BPF, args) }?;
    // SAFETY: the call returned a new descriptor, which nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Run a program for each socket that a process of a control group makes from
/// now on, in the place of the one before. The group is an open directory of
/// cgroup2.
pub fn attach(group: BorrowedFd<'_>, program: BorrowedFd<'_>) -> io::Result<()> {
    const SOCKET_CREATE: u32 = 2;
    let record = [
        group.as_raw_fd() as u32,
        program.as_raw_fd() as u32,
        SOCKET_CREATE,
        0,
    ];
    let args = [
        ATTACH,
        record.as_ptr() as usize,
        size_of_val(&record),
        0,
        0,
        0,
    ];
    // SAFETY: the call reads the live record of the size it is given, which
    // holds two live descriptors and no pointer.
    unsafe { call(BPF, args) }.map(drop)
}
