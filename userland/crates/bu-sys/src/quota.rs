//! The limits of a user on a file system, by quotactl_fd(2) of Linux 5.14 and later. It takes any
//! open file there, also one opened only for its path. Where there is no such call, that is the
//! error.
use crate::calls::{call, shared};
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
};

/// How much a user may have. 0 is without a limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// In KiB.
    pub soft_blocks: u64,
    pub hard_blocks: u64,
    pub soft_files: u64,
    pub hard_files: u64,
}

/// `struct if_dqblk` of quotactl(2).
#[repr(C)]
#[derive(Default)]
struct Block {
    hard_blocks: u64,
    soft_blocks: u64,
    space: u64,
    hard_files: u64,
    soft_files: u64,
    files: u64,
    block_time: u64,
    file_time: u64,
    valid: u32,
}

/// QCMD(command, USRQUOTA).
const GET: usize = 0x80_0007 << 8;
const SET: usize = 0x80_0008 << 8;
/// QIF_BLIMITS and QIF_ILIMITS.
const LIMITS: u32 = 1 | 4;
const NO_ENTRY: i32 = 2;

fn ask(file: BorrowedFd<'_>, command: usize, uid: u32, block: &mut Block) -> io::Result<()> {
    // SAFETY: both commands take a struct if_dqblk, which outlives the call.
    unsafe { call(shared::QUOTACTL_FD, [file.as_raw_fd() as usize, command, uid as usize, std::ptr::from_mut(block) as usize, 0, 0]) }.map(|_| ())
}

/// The limits of a user on the file system of `file`. XFS keeps nothing for a user who never had
/// a file or a limit there, and that is a user without limits.
pub fn limits(file: BorrowedFd<'_>, uid: u32) -> io::Result<Limits> {
    let mut block = Block::default();
    match ask(file, GET, uid, &mut block) {
        Err(error) if error.raw_os_error() == Some(NO_ENTRY) => return Ok(Limits::default()),
        done => done?,
    }
    let Block { hard_blocks, soft_blocks, hard_files, soft_files, .. } = block;
    Ok(Limits { soft_blocks, hard_blocks, soft_files, hard_files })
}

/// Set all four limits of a user. What the user has already stays as it is.
pub fn limit(file: BorrowedFd<'_>, uid: u32, limits: &Limits) -> io::Result<()> {
    let Limits { soft_blocks, hard_blocks, soft_files, hard_files } = *limits;
    // The kernel counts in bytes, and what does not fit into that would come out as another limit.
    if soft_blocks.max(hard_blocks) > i64::MAX as u64 / 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the limit is too large"));
    }
    ask(file, SET, uid, &mut Block { hard_blocks, soft_blocks, hard_files, soft_files, valid: LIMITS, ..Block::default() })
}
