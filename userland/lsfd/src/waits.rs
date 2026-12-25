//! The descriptors that a thread waits for in poll(2), ppoll(2), select(2), or
//! pselect(2). proc_pid_syscall(5) gives the call and its arguments, and
//! proc_pid_mem(5) what they point to.
//!
//! A read of a process's memory can wait without an end, and then no signal
//! ends the reader: the page may belong to a file of a file system whose server
//! does not answer, such as one of fuse(4) that the process itself serves. So
//! another process reads the memory, and is left behind when it does not
//! answer.
use bu_proc::Proc;
use bu_sys::shell::{self, Fork};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::FileExt, net::UnixStream},
    },
    path::PathBuf,
    time::Duration,
};

/// The most descriptors to look at for one call.
const MOST: usize = 1 << 16;
/// The most calls whose memory is open at once.
const BATCH: usize = 64;
/// How long to wait for what one call points to, and how many calls may take
/// longer before the rest is left out.
const PATIENCE: Duration = Duration::from_secs(1);
const SPARED: usize = 3;

/// A call that waits for descriptors.
pub struct Call {
    /// The place of the caller in the list of tasks.
    task: usize,
    memory: PathBuf,
    /// It takes a list of descriptors, and not sets of them.
    list: bool,
    args: [u64; 4],
}

impl Call {
    /// The call that the task with this directory in proc(5) is in.
    pub fn of(proc: &Proc, base: &str, task: usize) -> Option<Self> {
        // The numbers of the calls that take a list, and of those that take sets.
        const CALLS: [&[u64]; 2] = if cfg!(target_arch = "x86_64") { [&[7, 271], &[23, 270]] } else { [&[73], &[72]] };
        let line = proc.read(format!("{base}/syscall")).ok()?;
        let mut words = std::str::from_utf8(&line).ok()?.split_ascii_whitespace();
        let number = words.next()?.parse().ok()?;
        let list = CALLS[0].contains(&number);
        if !list && !CALLS[1].contains(&number) {
            return None;
        }
        let mut args = [0; 4];
        for arg in &mut args {
            *arg = u64::from_str_radix(words.next()?.trim_start_matches("0x"), 16).ok()?;
        }
        Some(Self { task, memory: proc.procfs().join(base).join("mem"), list, args })
    }

    fn descriptors(&self, memory: &File) -> io::Result<Vec<u32>> {
        let read = |at: u64, len: usize| {
            let mut data = vec![0; len];
            memory.read_exact_at(&mut data, at).map(|()| data)
        };
        let [first, second, ..] = self.args;
        if self.list {
            // struct pollfd: a descriptor, and two short sets of events.
            let list = read(first, 8 * (second as usize).min(MOST))?;
            let numbers = list.chunks_exact(8).map(|poll| i32::from_ne_bytes([poll[0], poll[1], poll[2], poll[3]]));
            return Ok(numbers.filter_map(|fd| u32::try_from(fd).ok()).collect());
        }
        // An fd_set is a row of long words.
        let count = (first as u32 as usize).min(MOST);
        let mut found = Vec::new();
        for &set in self.args[1..].iter().filter(|&&set| set != 0) {
            let bytes = read(set, count.div_ceil(64) * 8)?;
            let has = |n: &usize| {
                let word = &bytes[n / 64 * 8..][..8];
                u64::from_ne_bytes(word.try_into().unwrap_or_default()) >> (n % 64) & 1 == 1
            };
            found.extend((0..count).filter(has).map(|n| n as u32));
        }
        Ok(found)
    }
}

/// Send the descriptors of each call, with their count before them.
fn answer(proc: &Proc, calls: &[Call], memories: &[Option<File>], mut out: UnixStream) -> io::Result<()> {
    let kept: Vec<_> = memories.iter().flatten().map(File::as_raw_fd).chain([out.as_raw_fd()]).collect();
    // Who reads the output must not wait for this process too.
    for name in proc.entries("self/fd")? {
        let fd = name.to_str().and_then(|name| name.parse().ok());
        if let Some(fd) = fd.filter(|fd| !kept.contains(fd)) {
            shell::close(fd);
        }
    }
    for (call, memory) in calls.iter().zip(memories) {
        let found = memory.as_ref().and_then(|memory| call.descriptors(memory).ok()).unwrap_or_default();
        let numbers = [found.len() as u32].into_iter().chain(found);
        out.write_all(&numbers.flat_map(u32::to_ne_bytes).collect::<Vec<_>>())?;
    }
    Ok(())
}

/// The descriptors of the next call.
fn next(from: &mut UnixStream) -> io::Result<Vec<u32>> {
    let mut count = [0; 4];
    from.read_exact(&mut count)?;
    let mut numbers = vec![0; 4 * u32::from_ne_bytes(count) as usize];
    from.read_exact(&mut numbers)?;
    Ok(numbers.chunks_exact(4).map(|n| u32::from_ne_bytes([n[0], n[1], n[2], n[3]])).collect())
}

/// Tell of each descriptor that a call waits for, with the task. Only one
/// thread may run.
pub fn each(proc: &Proc, mut calls: &[Call], mut found: impl FnMut(usize, u32)) -> io::Result<()> {
    const SIGKILL: i32 = 9;
    const EMFILE: i32 = 24;
    let mut spared = SPARED;
    while !calls.is_empty() && spared > 0 {
        let (mut from, to) = UnixStream::pair()?;
        // Opened here and not by the reader: Yama lets a process see the memory of its
        // descendants alone, and those of this one are none of the reader's. With few
        // descriptors to spare, the batch is as small as they need.
        let mut memories = Vec::new();
        for call in &calls[..calls.len().min(BATCH)] {
            match File::open(&call.memory) {
                Err(e) if e.raw_os_error() == Some(EMFILE) && !memories.is_empty() => break,
                memory => memories.push(memory.ok()),
            }
        }
        // The reader lists its descriptors, which takes one more.
        if memories.len() < calls.len().min(BATCH) && memories.len() > 1 {
            memories.pop();
        }
        let batch = memories.len();
        from.set_read_timeout(Some(PATIENCE))?;
        let reader = match shell::fork()? {
            Fork::Parent(pid) => pid,
            Fork::Child => {
                drop(from);
                let done = answer(proc, &calls[..batch], &memories, to);
                std::process::exit(done.is_err().into());
            }
        };
        drop(to);
        let mut answers = true;
        for call in &calls[..batch] {
            let answer = next(&mut from);
            calls = &calls[1..];
            match answer {
                Ok(list) => list.into_iter().for_each(|fd| found(call.task, fd)),
                Err(_) => {
                    answers = false;
                    spared -= 1;
                    break;
                }
            }
        }
        if answers {
            shell::wait(reader, true, false)?;
        } else {
            // It may never end, so nothing waits for it.
            bu_sys::process::kill(reader, SIGKILL)?;
        }
    }
    Ok(())
}
