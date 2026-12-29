//! What tells of the system and its users, queues and memory that programs share, keys, and the memory of several nodes.
use super::files::open_flags;
use crate::show::{Record, Show};
use bu_calls::*;

pub fn information(show: &mut Show<'_>, address: u64) {
    show.filled::<112>(address, |show, system| {
        show.field("uptime");
        show.signed(system.i64(0));
        show.field("loads");
        show.write(format_args!("[{}, {}, {}]", system.u64(8), system.u64(16), system.u64(24)));
        for (index, name) in ["totalram", "freeram", "sharedram", "bufferram", "totalswap", "freeswap"].iter().enumerate() {
            show.field(name);
            show.number(system.u64(32 + index * 8));
        }
        show.field("procs");
        show.number(u64::from(system.u16(80)));
        show.field("totalhigh");
        show.number(system.u64(88));
        show.field("freehigh");
        show.number(system.u64(96));
        show.field("mem_unit");
        show.number(u64::from(system.u32(104)));
    });
}
/// struct new_utsname: six names of 65 bytes.
pub fn system_name(show: &mut Show<'_>, address: u64) {
    show.filled::<390>(address, |show, names| {
        for (index, name) in ["sysname", "nodename", "release", "version", "machine", "domainname"].iter().enumerate() {
            if show.short && index == 2 {
                return show.rest();
            }
            show.field(name);
            show.held(&names.bytes(index * 65, 65));
        }
    });
}

/// A user or group ID that a call fills in.
pub fn id_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, id| show.id(id.u32(0)));
}
pub fn groups(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[0] as i32;
    if count < 0 {
        return show.pointer(address);
    }
    show.array::<4>(address, count as u64, |show, id, _| show.id(id.u32(0)));
}
pub fn groups_got(show: &mut Show<'_>, address: u64) {
    if show.failed() || show.arguments[0] as u32 == 0 {
        return show.pointer(address);
    }
    let count = show.result() as u64;
    show.array::<4>(address, count, |show, id, _| show.id(id.u32(0)));
}

/// A number that a call fills in, as an int, as an unsigned word, and as an address.
pub fn int_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, value| show.signed(i64::from(value.i32(0))));
}
pub fn count_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<8>(address, |show, value| show.number(value.u64(0)));
}
pub fn address_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<8>(address, |show, value| show.pointer(value.u64(0)));
}

// Queues, semaphores, and memory of System V, and queues of POSIX.

pub fn key(show: &mut Show<'_>, value: u64) {
    if value as u32 == 0 {
        show.named(|show| show.put("0"), |show| show.put("IPC_PRIVATE"));
    } else {
        show.hex(value & 0xffff_ffff);
    }
}
/// How a queue or a set is made, and its permissions in octal.
pub fn make_flags(show: &mut Show<'_>, value: u64) {
    make(show, value, IPC_FLAGS);
}
pub fn make_memory_flags(show: &mut Show<'_>, value: u64) {
    make(show, value, SHM_GET);
}
fn make(show: &mut Show<'_>, value: u64, set: Set) {
    // The six highest bits of shmget(2) are the power of two of the size of huge pages.
    let shift = if set == SHM_GET { value >> 26 & 0x3f } else { 0 };
    let flags = value & 0xffff_fe00 & !(shift << 26);
    if flags != 0 {
        show.flags(set, flags, "???");
        show.put("|");
    }
    if shift != 0 {
        show.write(format_args!("{shift}<<SHM_HUGE_SHIFT|"));
    }
    show.octal(value as u32 & 0o777);
}
fn command(show: &mut Show<'_>, set: Set, value: u64, unknown: &str) -> u32 {
    let value = value & 0xffff_ffff;
    // A mark that old programs give for the form of the structures.
    const NEW: u64 = 0x100;
    if value & NEW != 0 {
        show.named(|show| show.hex(NEW), |show| show.put("IPC_64"));
        show.put("|");
    }
    show.choice(set, value & !NEW, unknown);
    (value & !NEW) as u32
}
const SET: u32 = 1;
const STAT: u32 = 2;
/// struct ipc64_perm.
fn owner(show: &mut Show<'_>, name: &str, owner: Record<'_>, whole: bool) {
    show.field(name);
    show.put("{");
    show.field("uid");
    show.id(owner.u32(4));
    show.field("gid");
    show.id(owner.u32(8));
    show.field("mode");
    show.octal(owner.u32(20));
    if whole {
        show.field("key");
        show.number(u64::from(owner.u32(0)));
        show.field("cuid");
        show.id(owner.u32(12));
        show.field("cgid");
        show.id(owner.u32(16));
    }
    show.put("}");
}
fn numbers(show: &mut Show<'_>, record: Record<'_>, members: &[(&str, usize)]) {
    for (name, at) in members {
        show.field(name);
        show.signed(record.i64(*at));
    }
}
pub fn queue_control(show: &mut Show<'_>) -> bool {
    let [_, wanted, address, ..] = show.arguments;
    let is_begin = show.outcome.is_none();
    if is_begin {
        show.next();
        let wanted = command(show, MSG_CTL, wanted, "MSG_???");
        show.next();
        if wanted == STAT {
            return false;
        }
    }
    match wanted as u32 & !0x100 {
        STAT => show.filled::<120>(address, |show, queue| {
            owner(show, "msg_perm", queue, true);
            numbers(show, queue, &[("msg_stime", 48), ("msg_rtime", 56), ("msg_ctime", 64), ("msg_qnum", 80), ("msg_qbytes", 88)]);
            show.field("msg_lspid");
            show.pid(queue.i32(96));
            show.field("msg_lrpid");
            show.pid(queue.i32(100));
        }),
        SET => show.record::<120>(address, |show, queue| {
            owner(show, "msg_perm", queue, false);
            show.rest();
        }),
        _ => show.pointer(address),
    }
    true
}
pub fn semaphore_control(show: &mut Show<'_>) -> bool {
    let [_, _, wanted, address, ..] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        let wanted = command(show, SEM_CTL, wanted, "SEM_???");
        show.next();
        if wanted == STAT {
            return false;
        }
    }
    match wanted as u32 & !0x100 {
        // x86-64 has a word that nothing uses after each time.
        STAT => show.filled::<{ if cfg!(target_arch = "x86_64") { 104 } else { 88 } }>(address, |show, set| {
            owner(show, "sem_perm", set, true);
            let [changed, count] = if cfg!(target_arch = "x86_64") { [64, 80] } else { [56, 64] };
            numbers(show, set, &[("sem_otime", 48), ("sem_ctime", changed), ("sem_nsems", count)]);
        }),
        SET => show.record::<48>(address, |show, set| {
            owner(show, "sem_perm", set, false);
            show.rest();
        }),
        _ => show.pointer(address),
    }
    true
}
pub fn memory_control(show: &mut Show<'_>) -> bool {
    let [_, wanted, address, ..] = show.arguments;
    if show.outcome.is_none() {
        show.next();
        let wanted = command(show, SHM_CTL, wanted, "SHM_???");
        show.next();
        if wanted == STAT {
            return false;
        }
    }
    match wanted as u32 & !0x100 {
        STAT => show.filled::<112>(address, |show, memory| {
            owner(show, "shm_perm", memory, true);
            numbers(show, memory, &[("shm_segsz", 48)]);
            show.field("shm_cpid");
            show.pid(memory.i32(80));
            show.field("shm_lpid");
            show.pid(memory.i32(84));
            numbers(show, memory, &[("shm_nattch", 88), ("shm_atime", 56), ("shm_dtime", 64), ("shm_ctime", 72)]);
        }),
        SET => show.record::<48>(address, |show, memory| owner(show, "shm_perm", memory, false)),
        _ => show.pointer(address),
    }
    true
}
pub fn semaphore_changes(show: &mut Show<'_>, address: u64) {
    const FLAGS: Set = &[("IPC_NOWAIT", 0o4000), ("SEM_UNDO", 0x1000)];
    let count = show.arguments[2] & 0xffff_ffff;
    show.array::<6>(address, count, |show, change, _| {
        show.put("{");
        show.field("sem_num");
        show.number(u64::from(change.u16(0)));
        show.field("sem_op");
        show.signed(i64::from(change.i16(2)));
        show.field("sem_flg");
        show.flags(FLAGS, u64::from(change.u16(4)), "SEM_???");
        show.put("}");
    });
}
fn queue_message(show: &mut Show<'_>, address: u64, length: u64) {
    show.record::<8>(address, |show, message| {
        show.field("mtype");
        show.signed(message.i64(0));
        show.field("mtext");
        show.data(address.wrapping_add(8), length);
    });
}
pub fn message_in(show: &mut Show<'_>, address: u64) {
    let length = show.arguments[2];
    queue_message(show, address, length);
}
pub fn message_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let length = show.result() as u64;
    queue_message(show, address, length);
}

/// struct mq_attr.
pub fn queue(show: &mut Show<'_>, address: u64) {
    show.record::<64>(address, |show, queue| {
        show.field("mq_flags");
        show.flags(OPEN, queue.u64(0), "O_???");
        numbers(show, queue, &[("mq_maxmsg", 8), ("mq_msgsize", 16), ("mq_curmsgs", 24)]);
    });
}
pub fn queue_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        queue(show, address);
    }
}
pub fn open_queue(show: &mut Show<'_>) -> bool {
    let [_, flags, mode, attributes, ..] = show.arguments;
    show.next();
    open_flags(show, flags);
    // O_CREAT.
    if flags & 0x40 != 0 {
        show.next();
        show.octal(mode as u32 & 0xffff);
        show.next();
        queue(show, attributes);
    }
    true
}

// Memory of several nodes.

/// The policy, and the flags that belong to it.
pub fn policy(show: &mut Show<'_>, value: u64) {
    let kind = value & 0x1fff;
    if value & !0xffff == 0 && MPOL.iter().any(|known| known.1 == kind) {
        show.kinds(value, |show, value| {
            show.choice(MPOL, kind, "");
            show.more_flags(MBIND_MODE, value & !0x1fff);
        });
    } else {
        show.flags(MBIND_MODE, value, "MPOL_???");
    }
}
pub fn policy32(show: &mut Show<'_>, value: u64) {
    policy(show, value & 0xffff_ffff);
}
pub fn policy_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, mode| policy(show, u64::from(mode.u32(0))));
}
fn nodes(show: &mut Show<'_>, address: u64, most: u64) {
    if most > 1 << 20 {
        return show.pointer(address);
    }
    show.array::<8>(address, most.div_ceil(64), |show, set, _| {
        show.write(format_args!("{:#016x}", set.u64(0)));
    });
}
/// A set of nodes, whose size is the next argument.
pub fn nodes_in(show: &mut Show<'_>, address: u64) {
    let at = show.arguments.iter().position(|&argument| argument == address).unwrap_or(0);
    let most = show.arguments[(at + 1).min(5)];
    nodes(show, address, most);
}
pub fn nodes_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    nodes_in(show, address);
}
/// Both sets of migrate_pages(2).
pub fn nodes_moved(show: &mut Show<'_>, address: u64) {
    let most = show.arguments[1];
    nodes(show, address, most);
}
pub fn pages(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[1];
    show.array::<8>(address, count, |show, page, _| show.pointer(page.u64(0)));
}
pub fn page_nodes(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[1];
    show.array::<4>(address, count, |show, node, _| show.signed(i64::from(node.i32(0))));
}
pub fn page_states(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let count = show.arguments[1];
    show.array::<4>(address, count, |show, state, _| {
        let state = i64::from(state.i32(0));
        match error_name(state.unsigned_abs()).filter(|_| state < 0) {
            Some(name) => show.named(|show| show.signed(state), |show| show.write(format_args!("-{name}"))),
            _ => show.signed(state),
        }
    });
}

// The kernel's messages, and its end.

pub fn log(show: &mut Show<'_>) -> bool {
    const ACTIONS: [&str; 11] = [
        "CLOSE", "OPEN", "READ", "READ_ALL", "READ_CLEAR", "CLEAR", "CONSOLE_OFF", "CONSOLE_ON", "CONSOLE_LEVEL",
        "SIZE_UNREAD", "SIZE_BUFFER",
    ];
    let [action, address, length, ..] = show.arguments;
    let action = action as i32;
    let reads = matches!(action, 2..=4);
    if show.outcome.is_none() {
        show.signed(i64::from(action));
        let name = usize::try_from(action).ok().and_then(|action| ACTIONS.get(action)).unwrap_or(&"???");
        show.write(format_args!(" /* SYSLOG_ACTION_{name} */"));
        if matches!(action, 0 | 1 | 5..=7 | 9 | 10) {
            return true;
        }
        show.next();
        if reads {
            return false;
        }
    }
    if reads && !show.failed() {
        let got = show.result() as u64;
        show.data(address, got);
    } else {
        show.pointer(address);
    }
    show.next();
    show.signed(i64::from(length as i32));
    true
}
pub fn reboot(show: &mut Show<'_>) -> bool {
    let [first, second, command, text, ..] = show.arguments;
    for magic in [first, second] {
        if magic != first || !show.text.ends_with(b"(") {
            show.next();
        }
        show.choice32(REBOOT_MAGIC, magic, "LINUX_REBOOT_MAGIC_???");
    }
    show.next();
    show.choice32(REBOOT, command, "LINUX_REBOOT_CMD_???");
    // LINUX_REBOOT_CMD_RESTART2 has a word for the firmware.
    if command as u32 == 0xa1b2_c3d4 {
        show.next();
        show.string(text);
    }
    true
}
/// The processor that a new kernel is for, and flags.
pub fn new_kernel_flags(show: &mut Show<'_>, value: u64) {
    const PROCESSORS: Set = &[
        ("KEXEC_ARCH_DEFAULT", 0),
        ("KEXEC_ARCH_386", 3 << 16),
        ("KEXEC_ARCH_X86_64", 62 << 16),
        ("KEXEC_ARCH_ARM", 40 << 16),
        ("KEXEC_ARCH_AARCH64", 183 << 16),
        ("KEXEC_ARCH_RISCV", 243 << 16),
    ];
    const FLAGS: Set = &[
        ("KEXEC_ON_CRASH", 1),
        ("KEXEC_PRESERVE_CONTEXT", 2),
        ("KEXEC_UPDATE_ELFCOREHDR", 4),
        ("KEXEC_CRASH_HOTPLUG_SUPPORT", 8),
    ];
    show.choice(PROCESSORS, value & 0xffff_0000, "KEXEC_ARCH_???");
    show.more_flags(FLAGS, value & !0xffff_0000);
}

/// The class and the level of a process for its reads and writes.
pub fn disk_priority(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    show.kinds(value, |show, value| {
        show.put("IOPRIO_PRIO_VALUE(");
        show.choice(IOPRIO_CLASS, value >> 13, "IOPRIO_CLASS_???");
        show.write(format_args!(", {})", value & 0x1fff));
    });
}
pub fn disk_priority_result(show: &mut Show<'_>) -> bool {
    if show.outcome.is_none() {
        return false;
    }
    if !show.failed() {
        let result = show.result() as u64;
        let note = show.aside(|show| disk_priority(show, result));
        show.say(" (");
        show.note.extend(note);
        show.say(")");
        show.hex_result = true;
    }
    true
}

/// linux/lsm.h.
pub const SECURITY: Set = &[
    ("LSM_ATTR_UNDEF", 0),
    ("LSM_ATTR_CURRENT", 100),
    ("LSM_ATTR_EXEC", 101),
    ("LSM_ATTR_FSCREATE", 102),
    ("LSM_ATTR_KEYCREATE", 103),
    ("LSM_ATTR_PREV", 104),
    ("LSM_ATTR_SOCKCREATE", 105),
];

// Keys.

/// The number of a key, or one that stands for a keyring of the process.
pub fn serial(show: &mut Show<'_>, value: u64) {
    let number = value as i32;
    match KEY_SPEC.iter().find(|known| number < 0 && known.1 as i32 == number) {
        Some((name, _)) => show.named(|show| show.signed(i64::from(number)), |show| show.put(name)),
        None => show.signed(i64::from(number)),
    }
}
/// The operation of keyctl(2), and what each one takes.
pub fn key_control(show: &mut Show<'_>) -> bool {
    let [operation, rest @ ..] = show.arguments;
    let begins = show.outcome.is_none();
    // k is a key, i a user or group, n a number, s a string, d data whose length is next, o data that the call
    // fills in, p permissions, e an error, r a keyring for new keys, and x anything else.
    let arguments = match operation as u32 {
        0 => "kn",
        1 => "s",
        2 => "kdn",
        3 | 7 | 16 | 21 => "k",
        4 => "kii",
        5 => "kp",
        6 | 11 | 17 => "kon",
        8 | 9 => "kk",
        10 => "kssk",
        12 => "kdnk",
        13 => "knk",
        14 => "r",
        15 => "kn",
        18 => "",
        19 => "knek",
        20 => "kxnk",
        22 => "ik",
        29 => "kss",
        30 => "kkkm",
        _ => "xxxx",
    };
    if begins {
        show.choice32(KEYCTL, operation, "KEYCTL_???");
    }
    // What the call fills in is always the second one.
    let late = arguments.starts_with("ko");
    for (index, kind) in arguments.bytes().enumerate() {
        if late && begins == (index > 0) {
            if begins {
                show.next();
                return false;
            }
            continue;
        }
        let value = rest[index];
        if !(late && index == 1) {
            show.next();
        }
        match kind {
            b'k' => serial(show, value),
            b'i' => show.id(value as u32),
            b'n' if operation as u32 == 0 => show.signed(i64::from(value as i32)),
            b'n' => show.number(value),
            b's' => show.string(value),
            b'd' => show.data(value, rest[index + 1]),
            b'o' => {
                if show.failed() || rest[index + 1] == 0 {
                    show.pointer(value);
                } else {
                    let length = (show.result() as u64).min(rest[index + 1]);
                    show.data(value, length);
                }
            }
            b'p' => permissions(show, value),
            b'm' => show.flags(&[("KEYCTL_MOVE_EXCL", 1)], value, "KEYCTL_MOVE_???"),
            b'e' => match error_name(value) {
                Some(name) => show.named(|show| show.number(value), |show| show.put(name)),
                None => show.number(value),
            },
            b'r' => {
                const PLACES: Set = &[
                    ("KEY_REQKEY_DEFL_NO_CHANGE", 0xffff_ffff),
                    ("KEY_REQKEY_DEFL_DEFAULT", 0),
                    ("KEY_REQKEY_DEFL_THREAD_KEYRING", 1),
                    ("KEY_REQKEY_DEFL_PROCESS_KEYRING", 2),
                    ("KEY_REQKEY_DEFL_SESSION_KEYRING", 3),
                    ("KEY_REQKEY_DEFL_USER_KEYRING", 4),
                    ("KEY_REQKEY_DEFL_USER_SESSION_KEYRING", 5),
                    ("KEY_REQKEY_DEFL_GROUP_KEYRING", 6),
                    ("KEY_REQKEY_DEFL_REQUESTOR_KEYRING", 7),
                ];
                show.choice32(PLACES, value, "KEY_REQKEY_DEFL_???");
            }
            _ => show.pointer(value),
        }
    }
    true
}
/// What the possessor of a key may do with it, its user, its group, and all others: keyctl_setperm(3).
fn permissions(show: &mut Show<'_>, value: u64) {
    const RIGHTS: Set = &[
        ("KEY_POS_VIEW", 0x0100_0000),
        ("KEY_POS_READ", 0x0200_0000),
        ("KEY_POS_WRITE", 0x0400_0000),
        ("KEY_POS_SEARCH", 0x0800_0000),
        ("KEY_POS_LINK", 0x1000_0000),
        ("KEY_POS_SETATTR", 0x2000_0000),
        ("KEY_USR_VIEW", 0x1_0000),
        ("KEY_USR_READ", 0x2_0000),
        ("KEY_USR_WRITE", 0x4_0000),
        ("KEY_USR_SEARCH", 0x8_0000),
        ("KEY_USR_LINK", 0x10_0000),
        ("KEY_USR_SETATTR", 0x20_0000),
        ("KEY_GRP_VIEW", 0x100),
        ("KEY_GRP_READ", 0x200),
        ("KEY_GRP_WRITE", 0x400),
        ("KEY_GRP_SEARCH", 0x800),
        ("KEY_GRP_LINK", 0x1000),
        ("KEY_GRP_SETATTR", 0x2000),
        ("KEY_OTH_VIEW", 1),
        ("KEY_OTH_READ", 2),
        ("KEY_OTH_WRITE", 4),
        ("KEY_OTH_SEARCH", 8),
        ("KEY_OTH_LINK", 0x10),
        ("KEY_OTH_SETATTR", 0x20),
    ];
    show.flags(RIGHTS, value & 0xffff_ffff, "KEY_???");
}

/// What getrandom(2) gave, always in hexadecimal.
pub fn random_bytes(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        show.data_in_hex(address, show.result() as u64);
    }
}

/// The command and flags of io_uring_register(2).
pub fn ring_command(show: &mut Show<'_>, value: u64) {
    const REGISTERED: u64 = 1 << 31;
    let value = value & 0xffff_ffff;
    show.choice(IORING_REGISTER, value & !REGISTERED, "IORING_REGISTER_???");
    if value & REGISTERED != 0 {
        show.put("|");
        show.named(|show| show.hex(REGISTERED), |show| show.put("IORING_REGISTER_USE_REGISTERED_RING"));
    }
}
