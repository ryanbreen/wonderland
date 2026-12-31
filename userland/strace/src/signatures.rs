//! Every system call: its classes for -e trace=%CLASS, how its arguments are shown, and what it returns.
use crate::decode::{aio, bpf, files, ioctls, perf, process, ring, signals, sockets, system};
use crate::fds::Task;
use crate::show::Show;
use bu_calls::*;
use Arg::*;

/// How one argument is shown. A set comes with the text for a value that it doesn't have.
#[derive(Clone, Copy)]
pub enum Arg {
    Int,
    UInt,
    Long,
    ULong,
    /// In hexadecimal: 32 bits, and all 64.
    Hex,
    LongHex,
    Pointer,
    Fd,
    /// A directory, or AT_FDCWD.
    Dir,
    Path,
    /// A string that -s cuts.
    Text,
    Id,
    Pid,
    Tid,
    /// A process, or a group of them as a number below -1.
    PidOrGroup,
    Group,
    Flags(Set, &'static str),
    LongFlags(Set, &'static str),
    Choice(Set, &'static str),
    /// Data whose length is another argument.
    Data(usize),
    /// Data that the call fills in, as much as its result says.
    Filled,
    /// Shown when the call begins.
    Do(fn(&mut Show<'_>, u64)),
    /// Shown when it ends.
    End(fn(&mut Show<'_>, u64)),
    /// All that are left, with their commas. It is asked again at the end if it returns false.
    Rest(fn(&mut Show<'_>) -> bool),
}

/// What a call returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Returns {
    Number,
    Address,
    Permissions,
    Descriptor,
    Process,
    Thread,
    ProcessGroup,
    Session,
}
use Returns::*;

pub struct Signature {
    pub name: &'static str,
    pub class: u32,
    /// How many arguments the kernel takes.
    pub count: usize,
    pub args: &'static [Arg],
    pub returns: Returns,
}

const fn call(name: &'static str, class: u32, args: &'static [Arg]) -> Signature {
    Signature { name, class, count: args.len(), args, returns: Number }
}
impl Signature {
    const fn gives(self, returns: Returns) -> Self {
        Self { returns, ..self }
    }
    const fn takes(self, count: usize) -> Self {
        Self { count, ..self }
    }

    /// Show the arguments up to the first that the end of the call decides, and return which one that is.
    pub fn begin(&self, show: &mut Show<'_>) -> usize {
        self.show(show, 0)
    }
    /// Show the arguments that are left.
    pub fn end(&self, show: &mut Show<'_>, from: usize) {
        if from < self.args.len() {
            self.show(show, from);
        }
    }

    fn show(&self, show: &mut Show<'_>, from: usize) -> usize {
        for (index, arg) in self.args.iter().enumerate().skip(from) {
            if let Rest(write) = arg {
                return if write(show) { self.args.len() } else { index };
            }
            // The comma before the first one is there already where the call has ended.
            if index > from || index > 0 && show.outcome.is_none() {
                show.put(", ");
            }
            if show.outcome.is_none() && matches!(arg, End(_) | Filled) {
                return index;
            }
            argument(show, *arg, show.arguments[index]);
        }
        self.args.len()
    }
}

fn argument(show: &mut Show<'_>, arg: Arg, value: u64) {
    match arg {
        Int => show.signed(i64::from(value as i32)),
        UInt => show.number(value & 0xffff_ffff),
        Long => show.signed(value as i64),
        ULong => show.number(value),
        Hex => show.hex(value & 0xffff_ffff),
        LongHex => show.hex(value),
        Pointer => show.pointer(value),
        Fd => show.fd(value as i32),
        Dir => show.directory(value as i32),
        Path => show.path(value),
        Text => show.string(value),
        Id => show.id(value as u32),
        Pid => show.pid(value as i32),
        Tid => show.task(Task::Thread, value as i32),
        PidOrGroup => show.process_or_group(value as i32),
        Group => show.task(Task::Group, value as i32),
        Flags(set, unknown) => show.flags(set, value & 0xffff_ffff, unknown),
        LongFlags(set, unknown) => show.flags(set, value, unknown),
        Choice(set, unknown) => show.choice32(set, value, unknown),
        Data(length) => show.data(value, show.arguments[length]),
        Filled if show.failed() => show.pointer(value),
        Filled => show.data(value, show.result() as u64),
        Do(write) | End(write) => write(show, value),
        Rest(_) => {}
    }
}

const FILE: u32 = 1;
const DESC: u32 = 1 << 1;
const PROCESS: u32 = 1 << 2;
const NETWORK: u32 = 1 << 3;
const SIGNALS: u32 = 1 << 4;
const IPC: u32 = 1 << 5;
const MEMORY: u32 = 1 << 6;
const CREDS: u32 = 1 << 7;
const STATS: u32 = 1 << 8;
const LSTAT: u32 = 1 << 9;
const FSTAT: u32 = 1 << 10;
const STATFS: u32 = 1 << 11;
const FSTATFS: u32 = 1 << 12;
const USTAT: u32 = 1 << 13;
const CLOCKS: u32 = 1 << 14;
/// Calls that always succeed and change nothing.
pub const PURE: u32 = 1 << 15;
const BOTH: u32 = FILE | DESC;

/// The classes of a word such as %file. Some of the words are older than the % before them.
pub fn class(word: &str) -> Option<u32> {
    Some(match word {
        "%file" | "file" => FILE,
        "%desc" | "desc" => DESC,
        "%process" | "process" => PROCESS,
        "%net" | "%network" | "network" => NETWORK,
        "%signal" | "signal" => SIGNALS,
        "%ipc" | "ipc" => IPC,
        "%memory" | "memory" => MEMORY,
        "%creds" => CREDS,
        "%stat" => STATS,
        "%lstat" => LSTAT,
        "%fstat" => FSTAT,
        "%%stat" => STATS | LSTAT | FSTAT,
        "%statfs" => STATFS,
        "%fstatfs" => FSTATFS,
        "%%statfs" => STATFS | FSTATFS | USTAT,
        "%clock" => CLOCKS,
        "%pure" => PURE,
        _ => return None,
    })
}

/// The classes of calls that this processor's own programs don't have, but 32-bit ones do.
const OLD: &[(u32, &[&str])] = &[
    (FILE, &["access", "chmod", "chown", "creat", "fstatat64", "futimesat", "lchown", "link", "lstat", "mkdir", "mknod"]),
    (FILE, &["oldlstat", "oldstat", "open", "readlink", "rename", "rmdir", "stat", "symlink", "umount", "unlink"]),
    (FILE, &["uselib", "utime", "utimes"]),
    (DESC, &["_llseek", "_newselect", "creat", "dup2", "epoll_create", "epoll_wait", "eventfd", "fadvise64_64"]),
    (DESC, &["fstatat64", "futimesat", "getdents", "inotify_init", "mmap2", "oldfstat", "open", "pipe", "poll", "readdir"]),
    (DESC, &["select", "signalfd", "sync_file_range2"]),
    (PROCESS, &["fork", "vfork", "waitpid"]),
    (NETWORK, &["recv", "send", "socketcall"]),
    (SIGNALS, &["pause", "sgetmask", "sigaction", "signal", "signalfd", "sigpending", "sigprocmask", "sigreturn"]),
    (SIGNALS, &["sigsuspend", "ssetmask"]),
    (IPC, &["ipc"]),
    (MEMORY, &["mmap2"]),
    (STATS, &["oldstat", "stat"]),
    (LSTAT, &["lstat", "oldlstat"]),
    (FSTAT, &["fstatat64", "oldfstat"]),
    (USTAT, &["ustat"]),
    (CLOCKS, &["ftime", "stime", "time"]),
    (PURE, &["getpgrp"]),
];

/// The classes of a call by its name.
pub fn classes(name: &str) -> u32 {
    let known = |name: &str| {
        let old = OLD.iter().filter(|(_, names)| names.contains(&name)).fold(0, |classes, (class, _)| classes | class);
        TABLE.iter().find(|signature| signature.name == name).map_or(old, |signature| signature.class)
    };
    // A 32-bit program has newer forms of many calls, such as stat64, getuid32, and futex_time64.
    let base = ["_time64", "64", "32"].iter().find_map(|end| name.strip_suffix(end));
    match known(name) {
        0 => base.map_or(0, known),
        classes => classes,
    }
}

// Arguments of several calls.
const AT_FLAGS: Arg = Flags(AT, "AT_???");
const AT_FLAGS_XATTR: Arg = Flags(AT_XATTR, "AT_???");
const CLOCK_ID: Arg = Choice(CLOCK, "CLOCK_???");
const LIMIT: Arg = Choice(RLIMIT, "RLIMIT_???");
const PROTECTION: Arg = LongFlags(PROT, "PROT_???");
const TIMER_FLAGS: Arg = Flags(TIMER, "TIMER_???");
const TIMER_FD_FLAGS: Arg = Flags(TFD, "TFD_???");
const PIPE_FLAGS: Arg = Flags(SPLICE, "SPLICE_F_???");
const WAIT_FLAGS: Arg = Flags(WAIT, "W???");
const QUEUE_FLAGS: Arg = Flags(MSG_IPC, "MSG_???");
const ADVICE: Arg = Choice(MADV, "MADV_???");
const POLICY: Arg = Choice(SCHED, "SCHED_???");
const SIGNAL_NUMBER: Arg = Do(signals::signal);
const PERMISSIONS: Arg = Do(files::permissions);
/// The flags of open(2) where no way of opening is among them.
const OPEN_ONLY: Arg = Flags(OPEN.split_at(1).1, "O_???");
const TIME: Arg = Do(|show, address| show.timespec(address));

/// The path of the current directory, whose length the result counts with its zero.
fn current_directory(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        show.path(address);
    }
}
/// Events of io_getevents(2), of which only the address is shown, unless there are none.
fn finished_events(show: &mut Show<'_>, address: u64) {
    if address != 0 && !show.failed() && show.result() == 0 {
        show.put("[]");
    } else {
        show.pointer(address);
    }
}
fn number_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, value| show.number(u64::from(value.u32(0))));
}
/// The flags of membarrier(2), and a processor if they say so.
fn barrier(show: &mut Show<'_>) -> bool {
    let [_, flags, processor, ..] = show.arguments;
    show.next();
    show.flags(MEMBARRIER_FLAG, flags & 0xffff_ffff, "MEMBARRIER_CMD_FLAG_???");
    if flags & 1 != 0 {
        show.next();
        show.signed(i64::from(processor as i32));
    }
    true
}
fn statx_flags(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    // How to bring the attributes up to date is a choice of its own.
    if value & 0x6000 != 0 {
        return show.flags(AT_STATX_FLAGS, value, "AT_???");
    }
    show.named(|show| show.put("0"), |show| show.put("AT_STATX_SYNC_AS_STAT"));
    show.more_flags(AT_STATX_FLAGS, value);
}
/// The signals of io_uring_enter(2), or a structure of its own that a flag names.
fn ring_signals(show: &mut Show<'_>, address: u64) {
    if show.arguments[3] & 8 != 0 {
        show.pointer(address);
    } else {
        show.signals(address, show.arguments[5]);
    }
}
fn both_waiters(show: &mut Show<'_>, address: u64) {
    process::futex_waiters_of(show, address, 2);
}
/// The mask that a handler of a signal goes back to: the ucontext_t on the stack, as the kernel's public headers have
/// it (asm/ucontext.h and asm/sigcontext.h).
fn signal_return(show: &mut Show<'_>) -> bool {
    let at = if cfg!(target_arch = "x86_64") { 40 + 256 } else { 128 + 40 };
    let place = show.stack.wrapping_add(at);
    match show.get_u64(place) {
        Some(mask) => {
            show.put("{mask=");
            show.signal_set(mask);
            show.put("}");
        }
        None => show.pointer(show.stack),
    }
    true
}
#[cfg(target_arch = "x86_64")]
fn old_times(show: &mut Show<'_>, address: u64) {
    show.record::<16>(address, |show, times| {
        for (name, at) in [("actime", 0), ("modtime", 8)] {
            show.field(name);
            show.signed(times.i64(at));
            show.when(times.i64(at), 0);
        }
    });
}
#[cfg(target_arch = "x86_64")]
fn change_times_old(show: &mut Show<'_>, address: u64) {
    show.array::<16>(address, 2, |show, time, _| {
        show.time_alone(time, "tv_usec");
        show.when(time.i64(0), time.u64(8).wrapping_mul(1000));
    });
}
#[cfg(target_arch = "x86_64")]
fn seconds_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<8>(address, |show, time| {
        show.signed(time.i64(0));
        show.when(time.i64(0), 0);
    });
}

pub static TABLE: &[Signature] = &[
    call("accept", NETWORK, &[Fd, Rest(sockets::address_out)]).takes(3).gives(Descriptor),
    call("accept4", NETWORK, &[Fd, Rest(sockets::address_out)]).takes(4).gives(Descriptor),
    call("acct", FILE, &[Path]),
    call("add_key", 0, &[Text, Text, Data(3), ULong, Do(system::serial)]),
    call("adjtimex", CLOCKS, &[Rest(signals::clock_change)]),
    call("bind", NETWORK, &[Fd, Rest(sockets::address_in)]).takes(3),
    call("bpf", DESC, &[Choice(BPF, "BPF_???"), Rest(bpf::attributes)]).takes(3),
    call("brk", MEMORY, &[Pointer]).gives(Address),
    call("cachestat", DESC, &[Fd, Do(files::cache_range), End(files::cache_numbers), Hex]),
    call("capget", CREDS, &[Do(process::capability_header), End(process::capabilities)]),
    call("capset", CREDS, &[Do(process::capability_header), Do(process::capabilities)]),
    call("chdir", FILE, &[Path]),
    call("chroot", FILE, &[Path]),
    call("clock_adjtime", CLOCKS, &[CLOCK_ID, Rest(signals::clock_change)]),
    call("clock_getres", CLOCKS, &[CLOCK_ID, End(signals::time_out)]),
    call("clock_gettime", CLOCKS, &[CLOCK_ID, End(signals::time_out)]),
    call("clock_nanosleep", 0, &[CLOCK_ID, TIMER_FLAGS, TIME, End(signals::clock_time_left)]),
    call("clock_settime", CLOCKS, &[CLOCK_ID, TIME]),
    call("clone", PROCESS, &[Rest(process::clone)]).takes(5).gives(Process),
    call("clone3", PROCESS, &[Rest(process::clone3)]).takes(2).gives(Process),
    call("close", DESC, &[Fd]),
    call("close_range", 0, &[UInt, UInt, Flags(CLOSE_RANGE, "CLOSE_RANGE_???")]),
    call("connect", NETWORK, &[Fd, Rest(sockets::address_in)]).takes(3),
    call("copy_file_range", DESC, &[Fd, Do(files::offset), Fd, Do(files::offset), ULong, UInt]),
    call("delete_module", 0, &[Text, Flags(&[("O_NONBLOCK", 0x800), ("O_TRUNC", 0x200)], "O_???")]),
    call("dup", DESC, &[Fd]).gives(Descriptor),
    call("dup3", DESC, &[Fd, Fd, OPEN_ONLY]).gives(Descriptor),
    call("epoll_create1", DESC, &[Flags(EPOLL_CREATE, "EPOLL_???")]).gives(Descriptor),
    call("epoll_ctl", DESC, &[Fd, Choice(EPOLL_CTL, "EPOLL_CTL_???"), Fd, Do(signals::epoll_change)]),
    call("epoll_pwait", DESC, &[Fd, End(signals::epoll_events), Int, Int, Do(signals::set_in), ULong]),
    call("epoll_pwait2", DESC, &[Fd, End(signals::epoll_events), Int, TIME, Do(signals::set_in), ULong]),
    call("eventfd2", DESC, &[UInt, Flags(EFD, "EFD_???")]).gives(Descriptor),
    call("execve", FILE | PROCESS, &[Path, Do(process::words), Do(process::environment)]),
    call("execveat", BOTH | PROCESS, &[Dir, Path, Do(process::words), Do(process::environment), AT_FLAGS]),
    call("exit", PROCESS, &[Int]),
    call("exit_group", PROCESS, &[Int]),
    call("faccessat", BOTH, &[Dir, Path, Do(files::access)]),
    call("faccessat2", BOTH, &[Dir, Path, Do(files::access), Flags(AT_ACCESS, "AT_???")]),
    call("fadvise64", DESC, &[Fd, Long, ULong, Choice(FADV, "POSIX_FADV_???")]),
    call("fallocate", DESC, &[Fd, Flags(FALLOC, "FALLOC_FL_???"), Long, Long]),
    call("fanotify_init", DESC, &[Do(files::notify_flags), Do(files::open_flags)]).gives(Descriptor),
    call(
        "fanotify_mark",
        BOTH,
        &[Fd, Flags(FAN_MARK, "FAN_MARK_???"), LongFlags(FAN_EVENT, "FAN_???"), Dir, Path],
    ),
    call("fchdir", DESC, &[Fd]),
    call("fchmod", DESC, &[Fd, PERMISSIONS]),
    call("fchmodat", BOTH, &[Dir, Path, PERMISSIONS]),
    call("fchmodat2", BOTH, &[Dir, Path, PERMISSIONS, Flags(AT_CHMOD, "AT_???")]),
    call("fchown", DESC, &[Fd, Id, Id]),
    call("fchownat", BOTH, &[Dir, Path, Id, Id, AT_FLAGS]),
    call("fcntl", DESC, &[Fd, Rest(files::control)]).takes(3),
    call("fdatasync", DESC, &[Fd]),
    call("fgetxattr", DESC, &[Fd, Text, End(files::attribute_out), ULong]),
    call("finit_module", DESC, &[Fd, Text, Flags(MODULE_INIT, "MODULE_INIT_???")]),
    call("flistxattr", DESC, &[Fd, End(files::attribute_names), ULong]),
    call("flock", DESC, &[Fd, Flags(LOCK, "LOCK_???")]),
    call("fremovexattr", DESC, &[Fd, Text]),
    call("fsconfig", BOTH, &[Fd, Rest(files::configure)]).takes(5),
    call("fsetxattr", DESC, &[Fd, Text, Rest(files::attribute_in)]).takes(5),
    call("fsmount", DESC, &[Fd, Flags(FSMOUNT, "FSMOUNT_???"), Do(files::mount_attribute_flags)]).gives(Descriptor),
    call("fsopen", DESC, &[Text, Flags(FSOPEN, "FSOPEN_???")]).gives(Descriptor),
    call("fspick", BOTH, &[Dir, Path, Flags(FSPICK, "FSPICK_???")]).gives(Descriptor),
    call("fstat", DESC | FSTAT, &[Fd, End(files::stat)]),
    call("fstatfs", DESC | FSTATFS, &[Fd, End(files::statfs)]),
    call("fsync", DESC, &[Fd]),
    call("ftruncate", DESC, &[Fd, ULong]),
    call("futex", 0, &[Pointer, Rest(process::futex)]).takes(6),
    call("futex_requeue", 0, &[Do(both_waiters), Hex, Int, Int]),
    call("futex_wait", 0, &[Pointer, ULong, LongHex, Do(process::futex_flags), TIME, CLOCK_ID]),
    call("futex_waitv", 0, &[Do(process::futex_waiters), UInt, Hex, TIME, CLOCK_ID]),
    call("futex_wake", 0, &[Pointer, LongHex, Int, Do(process::futex_flags)]),
    call(
        "get_mempolicy",
        MEMORY,
        &[End(system::policy_out), End(system::nodes_out), ULong, Pointer, LongFlags(MPOL_F, "MPOL_F_???")],
    ),
    call("get_robust_list", 0, &[Tid, End(process::robust_list), End(system::count_out)]),
    call("getcpu", 0, &[End(system::int_out), End(system::int_out), Pointer]),
    call("getcwd", FILE, &[End(current_directory), ULong]),
    call("getdents64", DESC, &[Fd, End(files::entries64), UInt]),
    call("getegid", CREDS | PURE, &[]),
    call("geteuid", CREDS | PURE, &[]),
    call("getgid", CREDS | PURE, &[]),
    call("getgroups", CREDS, &[Int, End(system::groups_got)]),
    call("getitimer", 0, &[Choice(ITIMER, "ITIMER_???"), End(signals::alarm_out)]),
    call("getpeername", NETWORK, &[Fd, Rest(sockets::address_out)]).takes(3),
    call("getpgid", 0, &[Pid]).gives(ProcessGroup),
    call("getpid", PURE, &[]).gives(Process),
    call("getppid", PURE, &[]).gives(Process),
    call("getpriority", 0, &[Choice(PRIO, "PRIO_???"), Do(process::priority_who)]),
    call("getrandom", 0, &[End(system::random_bytes), ULong, Flags(GRND, "GRND_???")]),
    call("getresgid", CREDS, &[End(system::id_out), End(system::id_out), End(system::id_out)]),
    call("getresuid", CREDS, &[End(system::id_out), End(system::id_out), End(system::id_out)]),
    call("getrlimit", 0, &[LIMIT, End(process::limits_got)]),
    call("getrusage", 0, &[Choice(RUSAGE, "RUSAGE_???"), End(process::resources)]),
    call("getsid", 0, &[Pid]).gives(Session),
    call("getsockname", NETWORK, &[Fd, Rest(sockets::address_out)]).takes(3),
    call("getsockopt", NETWORK, &[Fd, Rest(sockets::option_got)]).takes(5),
    call("gettid", PURE, &[]).gives(Thread),
    call("gettimeofday", CLOCKS, &[End(signals::timeval_out), End(signals::time_zone)]),
    call("getuid", CREDS | PURE, &[]),
    call("getxattr", FILE, &[Path, Text, End(files::attribute_out), ULong]),
    call("getxattrat", BOTH, &[Dir, Path, AT_FLAGS_XATTR, Text, End(files::attribute_arguments), ULong]),
    call("init_module", 0, &[Pointer, ULong, Text]),
    call("inotify_add_watch", BOTH, &[Fd, Path, Flags(IN, "IN_???")]),
    call("inotify_init1", DESC, &[Flags(IN_INIT, "IN_???")]).gives(Descriptor),
    call("inotify_rm_watch", DESC, &[Fd, Int]),
    call("io_cancel", 0, &[Pointer, Do(aio::cancelled), Pointer]),
    call("io_destroy", MEMORY, &[Pointer]),
    call("io_getevents", 0, &[Pointer, Long, Long, End(finished_events), TIME]),
    call("io_pgetevents", 0, &[Pointer, Long, Long, End(finished_events), TIME, Pointer]),
    call("io_setup", MEMORY, &[UInt, End(system::address_out)]),
    call("io_submit", 0, &[Pointer, Long, Do(aio::operations)]),
    call(
        "io_uring_enter",
        DESC | SIGNALS,
        &[Do(ring::entered), UInt, UInt, Flags(IORING_ENTER, "IORING_ENTER_???"), Do(ring_signals), ULong],
    ),
    call("io_uring_register", DESC | MEMORY, &[Do(ring::registered), Rest(ring::register)]).takes(4),
    call("io_uring_setup", DESC, &[UInt, Rest(ring::setup)]).takes(2),
    call("ioctl", DESC, &[Fd, Rest(ioctls::control)]).takes(3),
    call("ioprio_get", 0, &[Choice(IOPRIO_WHO, "IOPRIO_WHO_???"), Do(process::disk_priority_who), Rest(system::disk_priority_result)]).takes(2),
    call("ioprio_set", 0, &[Choice(IOPRIO_WHO, "IOPRIO_WHO_???"), Do(process::disk_priority_who), Do(system::disk_priority)]),
    call("kcmp", 0, &[Pid, Pid, Rest(process::compare)]).takes(5),
    call(
        "kexec_file_load",
        DESC,
        &[Fd, Fd, ULong, Text, LongFlags(KEXEC_FILE, "KEXEC_FILE_???")],
    ),
    call("kexec_load", 0, &[Pointer, ULong, Pointer, Do(system::new_kernel_flags)]),
    call("keyctl", 0, &[Rest(system::key_control)]).takes(5),
    call("kill", PROCESS | SIGNALS, &[PidOrGroup, SIGNAL_NUMBER]),
    call("landlock_add_rule", DESC, &[Fd, Rest(files::rule)]).takes(4),
    call(
        "landlock_create_ruleset",
        DESC,
        &[Do(files::rule_set), ULong, Flags(LANDLOCK_CREATE, "LANDLOCK_CREATE_RULESET_???")],
    ),
    call("landlock_restrict_self", DESC, &[Fd, Hex]),
    call("lgetxattr", FILE, &[Path, Text, End(files::attribute_out), ULong]),
    call("linkat", BOTH, &[Dir, Path, Dir, Path, AT_FLAGS]),
    call("listen", NETWORK, &[Fd, Int]),
    call(
        "listmount",
        0,
        &[Do(files::mount_request), End(files::mount_list), ULong, Flags(LISTMOUNT, "LISTMOUNT_???")],
    ),
    call("listxattr", FILE, &[Path, End(files::attribute_names), ULong]),
    call("listxattrat", BOTH, &[Dir, Path, AT_FLAGS_XATTR, End(files::attribute_names), ULong]),
    call("llistxattr", FILE, &[Path, End(files::attribute_names), ULong]),
    call("lookup_dcookie", 0, &[ULong, Filled, ULong]),
    call("lremovexattr", FILE, &[Path, Text]),
    call("lseek", DESC, &[Fd, Long, Do(files::whence)]),
    call("lsetxattr", FILE, &[Path, Text, Rest(files::attribute_in)]).takes(5),
    call(
        "lsm_get_self_attr",
        0,
        &[
            Choice(system::SECURITY, "LSM_ATTR_???"),
            Pointer,
            End(system::int_out),
            Flags(LSM_FLAG, "LSM_FLAG_???"),
        ],
    ),
    call("lsm_list_modules", 0, &[Pointer, End(system::int_out), Hex]),
    call("lsm_set_self_attr", 0, &[Choice(system::SECURITY, "LSM_ATTR_???"), Pointer, UInt, Hex]),
    call("madvise", MEMORY, &[Pointer, ULong, ADVICE]),
    call("map_shadow_stack", MEMORY, &[Pointer, ULong, Flags(SHADOW_STACK, "SHADOW_STACK_???")]).gives(Address),
    call(
        "mbind",
        MEMORY,
        &[Pointer, ULong, Do(system::policy), Do(system::nodes_in), ULong, Flags(MPOL_MF, "MPOL_MF_???")],
    ),
    call("membarrier", 0, &[Choice(MEMBARRIER, "MEMBARRIER_CMD_???"), Rest(barrier)]).takes(3),
    call("memfd_create", DESC, &[Text, Do(files::memory_file_flags)]).gives(Descriptor),
    call("memfd_secret", DESC, &[Flags(&[("O_CLOEXEC", 0x80000)], "O_???")]).gives(Descriptor),
    call("migrate_pages", MEMORY, &[Pid, ULong, Do(system::nodes_moved), Do(system::nodes_moved)]),
    call("mincore", MEMORY, &[Pointer, ULong, End(files::resident)]),
    call("mkdirat", BOTH, &[Dir, Path, PERMISSIONS]),
    call("mknodat", BOTH, &[Dir, Path, Rest(files::node)]).takes(4),
    call("mlock", MEMORY, &[Pointer, ULong]),
    call("mlock2", MEMORY, &[Pointer, ULong, Flags(MLOCK, "MLOCK_???")]),
    call("mlockall", MEMORY, &[Flags(MCL, "MCL_???")]),
    call("mmap", DESC | MEMORY, &[Pointer, ULong, PROTECTION, Rest(files::map)]).takes(6).gives(Address),
    call("mount", FILE, &[Rest(files::mount)]).takes(5),
    call(
        "mount_setattr",
        BOTH,
        &[Dir, Path, Flags(MOUNT_SETATTR_AT, "AT_???"), Do(files::mount_attributes), ULong],
    ),
    call("move_mount", BOTH, &[Dir, Path, Dir, Path, Flags(MOVE_MOUNT, "MOVE_MOUNT_???")]),
    call(
        "move_pages",
        MEMORY,
        &[
            Pid,
            ULong,
            Do(system::pages),
            Do(system::page_nodes),
            End(system::page_states),
            Flags(MOVE_PAGES, "MPOL_MF_???"),
        ],
    ),
    call("mprotect", MEMORY, &[Pointer, ULong, PROTECTION]),
    call("mq_getsetattr", DESC, &[Fd, Do(system::queue), End(system::queue_out)]),
    call("mq_notify", DESC, &[Fd, Do(signals::notification)]),
    call("mq_open", DESC, &[Text, Rest(system::open_queue)]).takes(4).gives(Descriptor),
    call("mq_timedreceive", DESC, &[Fd, Filled, ULong, End(number_out), TIME]),
    call("mq_timedsend", DESC, &[Fd, Data(2), ULong, UInt, TIME]),
    call("mq_unlink", 0, &[Text]),
    call("mremap", MEMORY, &[Pointer, ULong, ULong, Rest(files::remap)]).takes(5).gives(Address),
    call("mseal", MEMORY, &[Pointer, ULong, LongHex]),
    call("msgctl", IPC, &[Int, Rest(system::queue_control)]).takes(3),
    call("msgget", IPC, &[Do(system::key), Do(system::make_flags)]),
    call("msgrcv", IPC, &[Int, End(system::message_out), ULong, Long, QUEUE_FLAGS]),
    call("msgsnd", IPC, &[Int, Do(system::message_in), ULong, QUEUE_FLAGS]),
    call("msync", MEMORY, &[Pointer, ULong, Flags(MSYNC, "MS_???")]),
    call("munlock", MEMORY, &[Pointer, ULong]),
    call("munlockall", MEMORY, &[]),
    call("munmap", MEMORY, &[Pointer, ULong]),
    call(
        "name_to_handle_at",
        BOTH,
        &[Dir, Path, End(files::handle_out), End(files::mount_id), Flags(NAME_TO_HANDLE, "AT_???")],
    ),
    call("nanosleep", 0, &[TIME, End(signals::time_left)]),
    call("newfstatat", BOTH | FSTAT, &[Dir, Path, End(files::stat), AT_FLAGS]),
    call("nfsservctl", 0, &[LongHex, LongHex, LongHex]),
    call("open_by_handle_at", DESC, &[Fd, Do(files::handle_in), Do(files::open_flags)]).gives(Descriptor),
    call("open_tree", BOTH, &[Dir, Path, Flags(OPEN_TREE, "OPEN_TREE_???")]).gives(Descriptor),
    call("openat", BOTH, &[Dir, Path, Rest(files::open_mode)]).takes(4).gives(Descriptor),
    call("openat2", BOTH, &[Dir, Path, Do(files::open_how), ULong]).gives(Descriptor),
    call("perf_event_open", DESC, &[Rest(perf::open)]).takes(5).gives(Descriptor),
    call("personality", 0, &[Do(process::personality), Rest(process::personality_result)]).takes(1),
    call("pidfd_getfd", DESC, &[Fd, Do(process::descriptor_of_other), Hex]).gives(Descriptor),
    call("pidfd_open", DESC, &[Pid, Flags(PIDFD, "PIDFD_???")]).gives(Descriptor),
    call(
        "pidfd_send_signal",
        DESC | PROCESS | SIGNALS,
        &[Fd, SIGNAL_NUMBER, Do(signals::info_in), Flags(PIDFD_SIGNAL, "PIDFD_SIGNAL_???")],
    ),
    call("pipe2", DESC, &[End(files::two_descriptors), OPEN_ONLY]),
    call("pivot_root", FILE, &[Path, Path]),
    call("pkey_alloc", 0, &[LongHex, LongFlags(PKEY, "PKEY_???")]),
    call("pkey_free", 0, &[Int]),
    call("pkey_mprotect", MEMORY, &[Pointer, ULong, PROTECTION, Int]),
    call("ppoll", DESC, &[Rest(signals::poll_with_mask)]).takes(5),
    call("prctl", CREDS, &[Rest(process::control)]).takes(5),
    call("pread64", DESC, &[Fd, Filled, ULong, Long]),
    call("preadv", DESC, &[Fd, End(files::pieces_in), ULong, Long]),
    call("preadv2", DESC, &[Fd, End(files::pieces_in), ULong, Long, Do(files::write_flags)]).takes(6),
    call("prlimit64", 0, &[Pid, LIMIT, Do(process::limits), End(process::limits_got)]),
    call("process_madvise", DESC, &[Fd, Do(files::pieces_plain), ULong, ADVICE, Hex]),
    call("process_mrelease", DESC, &[Fd, Hex]),
    call("process_vm_readv", 0, &[Pid, End(files::pieces_in), ULong, End(files::pieces_plain), ULong, ULong]),
    call("process_vm_writev", 0, &[Pid, Do(files::pieces_out), ULong, Do(files::pieces_plain), ULong, ULong]),
    call("pselect6", DESC, &[Rest(signals::select_with_mask)]).takes(6),
    call("ptrace", 0, &[Rest(process::trace)]).takes(4),
    call("pwrite64", DESC, &[Fd, Data(2), ULong, Long]),
    call("pwritev", DESC, &[Fd, Do(files::pieces_out), ULong, Long]),
    call("pwritev2", DESC, &[Fd, Do(files::pieces_out), ULong, Long, Do(files::write_flags)]).takes(6),
    call("quotactl", FILE, &[Rest(files::quota)]).takes(4),
    call("quotactl_fd", DESC, &[Rest(files::quota)]).takes(4),
    call("read", DESC, &[Fd, Filled, ULong]),
    call("readahead", DESC, &[Fd, Long, ULong]),
    call("readlinkat", BOTH, &[Dir, Path, Filled, ULong]),
    call("readv", DESC, &[Fd, End(files::pieces_in), ULong]),
    call("reboot", 0, &[Rest(system::reboot)]).takes(4),
    call("recvfrom", NETWORK, &[Fd, Rest(sockets::receive)]).takes(6),
    call("recvmmsg", NETWORK, &[Fd, Rest(sockets::receive_messages)]).takes(5),
    call("recvmsg", NETWORK, &[Fd, Rest(sockets::receive_message)]).takes(3),
    call("remap_file_pages", MEMORY, &[Pointer, ULong, PROTECTION, ULong, Do(files::map_flags)]),
    call("removexattr", FILE, &[Path, Text]),
    call("removexattrat", BOTH, &[Dir, Path, AT_FLAGS_XATTR, Text]),
    call("renameat", BOTH, &[Dir, Path, Dir, Path]),
    call("renameat2", BOTH, &[Dir, Path, Dir, Path, Flags(RENAME, "RENAME_???")]),
    call("request_key", 0, &[Text, Text, Text, Do(system::serial)]),
    call("restart_syscall", 0, &[Rest(process::resumed)]).takes(0),
    call("rseq", 0, &[LongHex, LongHex, LongHex, LongHex]),
    call("rt_sigaction", SIGNALS, &[SIGNAL_NUMBER, Do(signals::action_in), End(signals::action_out), ULong]),
    call("rt_sigpending", SIGNALS, &[End(signals::set_out), ULong]),
    call(
        "rt_sigprocmask",
        SIGNALS,
        &[Choice(SIG_HOW, "SIG_???"), Do(signals::set_in), End(signals::set_out), ULong],
    ),
    call("rt_sigqueueinfo", PROCESS | SIGNALS, &[Pid, SIGNAL_NUMBER, Do(signals::info_in)]),
    call("rt_sigreturn", SIGNALS, &[Rest(signal_return)]).takes(0),
    call("rt_sigsuspend", SIGNALS, &[Do(signals::set_in), ULong]),
    call(
        "rt_sigtimedwait",
        SIGNALS,
        &[Do(signals::set_in), End(signals::info_out), TIME, ULong, Rest(signals::signal_result)],
    )
    .takes(4),
    call("rt_tgsigqueueinfo", PROCESS | SIGNALS, &[Pid, Tid, SIGNAL_NUMBER, Do(signals::info_in)]),
    call("sched_get_priority_max", 0, &[POLICY]),
    call("sched_get_priority_min", 0, &[POLICY]),
    call("sched_getaffinity", 0, &[Pid, UInt, End(process::processors_got)]),
    call("sched_getattr", 0, &[Pid, End(process::scheduling_got), UInt, UInt]),
    call("sched_getparam", 0, &[Pid, End(process::priority)]),
    call("sched_getscheduler", 0, &[Pid, Rest(process::policy_result)]).takes(1),
    call("sched_rr_get_interval", 0, &[Pid, End(signals::time_out)]),
    call("sched_setaffinity", 0, &[Pid, UInt, Do(process::processors)]),
    call("sched_setattr", 0, &[Pid, Do(process::scheduling_in), UInt]),
    call("sched_setparam", 0, &[Pid, Do(process::priority)]),
    call("sched_setscheduler", 0, &[Pid, POLICY, Do(process::priority)]),
    call("sched_yield", 0, &[]),
    call("seccomp", 0, &[Rest(process::seccomp)]).takes(3),
    call("semctl", IPC, &[Int, Int, Rest(system::semaphore_control)]).takes(4),
    call("semget", IPC, &[Do(system::key), Int, Do(system::make_flags)]),
    call("semop", IPC, &[Int, Do(system::semaphore_changes), UInt]),
    call("semtimedop", IPC, &[Int, Do(system::semaphore_changes), UInt, TIME]),
    call("sendfile", DESC | NETWORK, &[Fd, Fd, Rest(files::sent_from)]).takes(4),
    call("sendmmsg", NETWORK, &[Fd, Rest(sockets::send_messages)]).takes(4),
    call("sendmsg", NETWORK, &[Fd, Rest(sockets::send_message)]).takes(3),
    call("sendto", NETWORK, &[Fd, Rest(sockets::send)]).takes(6),
    call("set_mempolicy", MEMORY, &[Do(system::policy32), Do(system::nodes_in), ULong]),
    call("set_mempolicy_home_node", MEMORY, &[Pointer, ULong, ULong, LongHex]),
    call("set_robust_list", 0, &[Pointer, ULong]),
    call("set_tid_address", 0, &[Pointer]),
    call("setdomainname", 0, &[Data(1), UInt]),
    call("setfsgid", CREDS, &[Id]),
    call("setfsuid", CREDS, &[Id]),
    call("setgid", CREDS, &[Id]),
    call("setgroups", CREDS, &[Int, Do(system::groups)]),
    call("sethostname", 0, &[Data(1), UInt]),
    call("setitimer", 0, &[Choice(ITIMER, "ITIMER_???"), Do(signals::alarm_in), End(signals::alarm_out)]),
    call("setns", DESC, &[Fd, Flags(SETNS, "CLONE_NEW???")]),
    call("setpgid", 0, &[Pid, Group]),
    call("setpriority", 0, &[Choice(PRIO, "PRIO_???"), Do(process::priority_who), Int]),
    call("setregid", CREDS, &[Id, Id]),
    call("setresgid", CREDS, &[Id, Id, Id]),
    call("setresuid", CREDS, &[Id, Id, Id]),
    call("setreuid", CREDS, &[Id, Id]),
    call("setrlimit", 0, &[LIMIT, Do(process::limits)]),
    call("setsid", 0, &[]).gives(Session),
    call("setsockopt", NETWORK, &[Fd, Rest(sockets::option_set)]).takes(5),
    call("settimeofday", CLOCKS, &[Do(signals::timeval_out), Do(signals::time_zone)]),
    call("setuid", CREDS, &[Id]),
    call("setxattr", FILE, &[Path, Text, Rest(files::attribute_in)]).takes(5),
    call("setxattrat", BOTH, &[Dir, Path, AT_FLAGS_XATTR, Text, Do(files::attribute_arguments), ULong]),
    call("shmat", IPC | MEMORY, &[Int, Pointer, Flags(SHM, "SHM_???")]).gives(Address),
    call("shmctl", IPC, &[Int, Rest(system::memory_control)]).takes(3),
    call("shmdt", IPC | MEMORY, &[Pointer]),
    call("shmget", IPC, &[Do(system::key), ULong, Do(system::make_memory_flags)]),
    call("shutdown", NETWORK, &[Fd, Choice(SHUT, "SHUT_???")]),
    call("sigaltstack", SIGNALS, &[Do(signals::stack), End(signals::stack_out)]),
    call("signalfd4", DESC | SIGNALS, &[Fd, Do(signals::set_in), ULong, Flags(SFD, "SFD_???")]).gives(Descriptor),
    call("socket", NETWORK, &[Choice(AF, "AF_???"), Do(sockets::kind), Do(sockets::protocol)]).gives(Descriptor),
    call(
        "socketpair",
        NETWORK,
        &[Choice(AF, "AF_???"), Do(sockets::kind), Do(sockets::protocol), End(files::two_descriptors)],
    ),
    call("splice", DESC, &[Fd, Do(files::offset), Fd, Do(files::offset), ULong, PIPE_FLAGS]),
    call("statfs", FILE | STATFS, &[Path, End(files::statfs)]),
    call("statmount", 0, &[Do(files::mount_request), Pointer, ULong, Hex]),
    call(
        "statx",
        BOTH | FSTAT,
        &[Dir, Path, Do(statx_flags), Flags(STATX, "STATX_???"), End(files::statx)],
    ),
    call("swapoff", FILE, &[Path]),
    call("swapon", FILE, &[Path, Do(files::swap_flags)]),
    call("symlinkat", BOTH, &[Path, Dir, Path]),
    call("sync", 0, &[]),
    call("sync_file_range", DESC, &[Fd, Long, Long, Flags(SYNC_RANGE, "SYNC_FILE_RANGE_???")]),
    call("syncfs", DESC, &[Fd]),
    call("sysinfo", 0, &[End(system::information)]),
    call("syslog", 0, &[Rest(system::log)]).takes(3),
    call("tee", DESC, &[Fd, Fd, ULong, PIPE_FLAGS]),
    call("tgkill", PROCESS | SIGNALS, &[Pid, Tid, SIGNAL_NUMBER]),
    call("timer_create", 0, &[CLOCK_ID, Do(signals::notification), End(signals::timer_number)]),
    call("timer_delete", 0, &[Int]),
    call("timer_getoverrun", 0, &[Int]),
    call("timer_gettime", 0, &[Int, End(signals::timer_out)]),
    call("timer_settime", 0, &[Int, TIMER_FLAGS, Do(signals::timer_in), End(signals::timer_out)]),
    call("timerfd_create", DESC, &[CLOCK_ID, TIMER_FD_FLAGS]).gives(Descriptor),
    call("timerfd_gettime", DESC, &[Fd, End(signals::timer_out)]),
    call("timerfd_settime", DESC, &[Fd, TIMER_FD_FLAGS, Do(signals::timer_in), End(signals::timer_out)]),
    call("times", 0, &[End(signals::process_times)]),
    call("tkill", PROCESS | SIGNALS, &[Tid, SIGNAL_NUMBER]),
    call("truncate", FILE, &[Path, ULong]),
    call("umask", 0, &[PERMISSIONS]).gives(Permissions),
    call("umount2", FILE, &[Path, Flags(UMOUNT, "MNT_???")]),
    call("uname", 0, &[End(system::system_name)]),
    call("unlinkat", BOTH, &[Dir, Path, AT_FLAGS]),
    call("unshare", 0, &[LongFlags(CLONE_UNSHARE, "CLONE_???")]),
    call("userfaultfd", DESC, &[Flags(UFFD, "UFFD_???")]).gives(Descriptor),
    call("utimensat", BOTH, &[Dir, Path, Do(files::change_times), AT_FLAGS]),
    call("vhangup", 0, &[]),
    call("vmsplice", DESC, &[Fd, Do(files::pieces_out), ULong, PIPE_FLAGS]),
    call("wait4", PROCESS, &[PidOrGroup, End(process::status), WAIT_FLAGS, End(process::child_resources)]).gives(Process),
    call(
        "waitid",
        PROCESS,
        &[
            Choice(WHICH_ID, "P_???"),
            Do(process::wait_who),
            End(process::child_info),
            WAIT_FLAGS,
            End(process::child_resources),
        ],
    ),
    call("write", DESC, &[Fd, Data(2), ULong]),
    call("writev", DESC, &[Fd, Do(files::pieces_out), ULong]),
    // Those that only x86-64 has.
    #[cfg(target_arch = "x86_64")]
    call("access", FILE, &[Path, Do(files::access)]),
    #[cfg(target_arch = "x86_64")]
    call("alarm", 0, &[UInt]),
    #[cfg(target_arch = "x86_64")]
    call("arch_prctl", 0, &[Rest(process::processor_control)]).takes(2),
    #[cfg(target_arch = "x86_64")]
    call("chmod", FILE, &[Path, PERMISSIONS]),
    #[cfg(target_arch = "x86_64")]
    call("chown", FILE, &[Path, Id, Id]),
    #[cfg(target_arch = "x86_64")]
    call("creat", BOTH, &[Path, PERMISSIONS]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("dup2", DESC, &[Fd, Fd]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("epoll_create", DESC, &[Int]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("epoll_wait", DESC, &[Fd, End(signals::epoll_events), Int, Int]),
    #[cfg(target_arch = "x86_64")]
    call("eventfd", DESC, &[UInt]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("fork", PROCESS, &[]).gives(Process),
    #[cfg(target_arch = "x86_64")]
    call("futimesat", BOTH, &[Dir, Path, Do(change_times_old)]),
    #[cfg(target_arch = "x86_64")]
    call("getdents", DESC, &[Fd, End(files::entries32), UInt]),
    #[cfg(target_arch = "x86_64")]
    call("getpgrp", PURE, &[]).gives(ProcessGroup),
    #[cfg(target_arch = "x86_64")]
    call("inotify_init", DESC, &[]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("ioperm", 0, &[ULong, ULong, Int]),
    #[cfg(target_arch = "x86_64")]
    call("iopl", 0, &[Int]),
    #[cfg(target_arch = "x86_64")]
    call("lchown", FILE, &[Path, Id, Id]),
    #[cfg(target_arch = "x86_64")]
    call("link", FILE, &[Path, Path]),
    #[cfg(target_arch = "x86_64")]
    call("lstat", FILE | LSTAT, &[Path, End(files::stat)]),
    #[cfg(target_arch = "x86_64")]
    call("mkdir", FILE, &[Path, PERMISSIONS]),
    #[cfg(target_arch = "x86_64")]
    call("mknod", FILE, &[Path, Rest(files::node)]).takes(3),
    #[cfg(target_arch = "x86_64")]
    call("modify_ldt", 0, &[Int, Pointer, ULong]),
    #[cfg(target_arch = "x86_64")]
    call("open", BOTH, &[Path, Rest(files::open_mode)]).takes(3).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("pause", SIGNALS, &[]),
    #[cfg(target_arch = "x86_64")]
    call("pipe", DESC, &[End(files::two_descriptors)]),
    #[cfg(target_arch = "x86_64")]
    call("poll", DESC, &[Rest(signals::poll)]).takes(3),
    #[cfg(target_arch = "x86_64")]
    call("readlink", FILE, &[Path, Filled, ULong]),
    #[cfg(target_arch = "x86_64")]
    call("rename", FILE, &[Path, Path]),
    #[cfg(target_arch = "x86_64")]
    call("rmdir", FILE, &[Path]),
    #[cfg(target_arch = "x86_64")]
    call("select", DESC, &[Rest(signals::select)]).takes(5),
    #[cfg(target_arch = "x86_64")]
    call("signalfd", DESC | SIGNALS, &[Fd, Do(signals::set_in), ULong]).gives(Descriptor),
    #[cfg(target_arch = "x86_64")]
    call("stat", FILE | STATS, &[Path, End(files::stat)]),
    #[cfg(target_arch = "x86_64")]
    call("symlink", FILE, &[Path, Path]),
    #[cfg(target_arch = "x86_64")]
    call("time", CLOCKS, &[End(seconds_out)]),
    #[cfg(target_arch = "x86_64")]
    call("unlink", FILE, &[Path]),
    #[cfg(target_arch = "x86_64")]
    call("uselib", FILE, &[Path]),
    #[cfg(target_arch = "x86_64")]
    call("ustat", USTAT, &[LongHex, Pointer]),
    #[cfg(target_arch = "x86_64")]
    call("utime", FILE, &[Path, Do(old_times)]),
    #[cfg(target_arch = "x86_64")]
    call("utimes", FILE, &[Path, Do(change_times_old)]),
    #[cfg(target_arch = "x86_64")]
    call("vfork", PROCESS, &[]).gives(Process),
    // Those that nothing uses any more, with their arguments as numbers.
    call("_sysctl", 0, &[LongHex]),
    call("afs_syscall", 0, &[LongHex; 5]),
    call("create_module", 0, &[LongHex, LongHex]),
    call("epoll_ctl_old", 0, &[LongHex; 4]),
    call("epoll_wait_old", 0, &[LongHex; 4]),
    call("get_kernel_syms", 0, &[LongHex]),
    call("get_thread_area", 0, &[LongHex]),
    call("getpmsg", NETWORK, &[LongHex; 5]),
    call("putpmsg", NETWORK, &[LongHex; 5]),
    call("query_module", 0, &[LongHex; 5]),
    call("security", 0, &[LongHex; 3]),
    call("set_thread_area", 0, &[LongHex]),
    call("sysfs", 0, &[LongHex; 3]),
    call("tuxcall", 0, &[LongHex; 3]),
    call("uretprobe", 0, &[]),
    call("vserver", 0, &[LongHex; 5]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_call_of_this_processor_is_here_once() {
        for (name, ..) in CALLS {
            if number(name).is_some() {
                let count = TABLE.iter().filter(|signature| signature.name == *name).count();
                assert_eq!(count, 1, "{name}");
            }
        }
        for signature in TABLE {
            assert!(CALLS.iter().any(|call| call.0 == signature.name), "{}", signature.name);
        }
    }
}
