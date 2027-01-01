//! Programs, processes, threads, and what limits them.
use super::signals::signal_info_or_empty;
use crate::fds::Task;
use crate::show::{Record, Show, MOST_ELEMENTS};
use bu_calls::*;

/// The words of a new program.
pub fn words(show: &mut Show<'_>, address: u64) {
    show.words(address);
}
/// Its environment, of which only the number of variables is shown unless -v asks for more.
pub fn environment(show: &mut Show<'_>, address: u64) {
    if !show.short {
        return show.words(address);
    }
    show.pointer(address);
    if address == 0 {
        return;
    }
    let mut count = 0u64;
    let end = loop {
        match show.get_u64(address.wrapping_add(count * 8)) {
            Some(0) => break "",
            // The kernel takes no more than 6 MB of pointers and strings.
            Some(_) if count == MOST_ELEMENTS => break ", and more",
            Some(_) => count += 1,
            None => break ", unterminated",
        }
    };
    let s = if count == 1 { "" } else { "s" };
    show.write(format_args!(" /* {count} var{s}{end} */"));
}

/// The flags of a new process, whose lowest byte is the signal at its end.
fn clone_flags(show: &mut Show<'_>, value: u64, signal: bool) {
    let end = if signal { value & 0xff } else { 0 };
    let flags = value & !end;
    if flags != 0 || end == 0 {
        show.flags(CLONE, flags, "CLONE_???");
    }
    if end != 0 {
        if flags != 0 {
            show.put("|");
        }
        show.signal(end);
    }
}

// CLONE_PIDFD, _SETTLS, _PARENT_SETTID, _CHILD_CLEARTID, and _CHILD_SETTID.
const PIDFD: u64 = 0x1000;
const SET_TLS: u64 = 0x8_0000;
const PARENT_ID: u64 = 0x10_0000;
const CHILD_ID: u64 = 0x120_0000;

/// clone(2). The kernel's order is the stack second, and then the thread's own memory last on x86-64.
pub fn clone(show: &mut Show<'_>) -> bool {
    let [flags, stack, parent, fourth, fifth, _] = show.arguments;
    let (tls, child) = if cfg!(target_arch = "x86_64") { (fifth, fourth) } else { (fourth, fifth) };
    // The kernel writes the numbers, so what follows the flags waits for the end of the call.
    let has_parent = flags & (PARENT_ID | PIDFD) != 0;
    if show.outcome.is_none() {
        show.put("child_stack=");
        show.pointer(stack);
        show.put(", flags=");
        clone_flags(show, flags & 0xffff_ffff, true);
        return flags & (PARENT_ID | PIDFD | SET_TLS | CHILD_ID) == 0;
    }
    if has_parent {
        show.put(", parent_tid=");
        if show.failed() {
            show.pointer(parent);
        } else {
            show.pointed::<4>(parent, |show, id| show.pid(id.i32(0)));
        }
    }
    if flags & SET_TLS != 0 {
        show.put(", tls=");
        show.pointer(tls);
    }
    if flags & CHILD_ID != 0 {
        show.put(", child_tidptr=");
        show.pointer(child);
    }
    true
}

/// struct clone_args.
pub fn clone3(show: &mut Show<'_>) -> bool {
    let [address, size, ..] = show.arguments;
    if size < 64 || !show.follow {
        show.pointer(address);
        show.next();
        show.number(size);
        return true;
    }
    let mut bytes = [0; 88];
    let known = size.min(88) as usize;
    let is_read = show.read(address, &mut bytes[..known]) == known;
    let new = Record(&bytes);
    let flags = new.u64(0);
    let more = if is_read { show.bytes_after(address, 88, size) } else { None };
    let is_waiting = flags & (PARENT_ID | PIDFD) != 0 || more.is_some();
    if show.outcome.is_none() {
        if !is_read {
            show.pointer(address);
            show.next();
            show.number(size);
            return true;
        }
        show.put("{flags=");
        show.flags(CLONE, flags, "CLONE_???");
        if flags & PIDFD != 0 {
            show.field("pidfd");
            show.pointer(new.u64(8));
        }
        if flags & CHILD_ID != 0 {
            show.field("child_tid");
            show.pointer(new.u64(16));
        }
        if flags & PARENT_ID != 0 {
            show.field("parent_tid");
            show.pointer(new.u64(24));
        }
        show.field("exit_signal");
        if new.u64(32) == 0 {
            show.put("0");
        } else {
            show.signal(new.u64(32));
        }
        show.field("stack");
        show.pointer(new.u64(40));
        show.field("stack_size");
        show.hex(new.u64(48));
        if flags & SET_TLS != 0 {
            show.field("tls");
            show.hex(new.u64(56));
        }
        if new.u64(64) != 0 || new.u64(72) != 0 {
            show.field("set_tid");
            show.array::<4>(new.u64(64), new.u64(72), |show, id, _| show.signed(i64::from(id.i32(0))));
            show.field("set_tid_size");
            show.number(new.u64(72));
        }
        // CLONE_INTO_CGROUP.
        if new.u64(80) != 0 || flags & 0x2_0000_0000 != 0 {
            show.field("cgroup");
            show.number(new.u64(80));
        }
        if let Some(more) = &more {
            show.next();
            show.text.extend(more);
        }
        show.put("}");
        if is_waiting {
            return false;
        }
    } else if is_read && !show.failed() {
        show.put(" => {");
        if flags & PIDFD != 0 {
            show.field("pidfd");
            show.pointed::<4>(new.u64(8), |show, fd| show.fd(fd.i32(0)));
        }
        if flags & PARENT_ID != 0 {
            show.field("parent_tid");
            show.pointed::<4>(new.u64(24), |show, id| show.pid(id.i32(0)));
        }
        if let Some(more) = more {
            show.next();
            show.text.extend(more);
        }
        show.put("}");
    }
    show.next();
    show.number(size);
    true
}

/// How a process ended or stopped, in the words of wait(2).
fn wait_status(show: &mut Show<'_>, status: u32) {
    let signal = u64::from(status >> 8 & 0xff);
    show.with_names(|show| {
        if status & 0x7f == 0 {
            show.write(format_args!("{{WIFEXITED(s) && WEXITSTATUS(s) == {signal}}}"));
        } else if status == 0xffff {
            show.put("{WIFCONTINUED(s)}");
        } else if status & 0xff == 0x7f {
            show.put("{WIFSTOPPED(s) && WSTOPSIG(s) == ");
            show.signal(signal & 0x7f);
            if signal & 0x80 != 0 {
                show.put(" | 0x80");
            }
            show.put("}");
        } else {
            show.put("{WIFSIGNALED(s) && WTERMSIG(s) == ");
            show.signal(u64::from(status & 0x7f));
            if status & 0x80 != 0 {
                show.put(" && WCOREDUMP(s)");
            }
            show.put("}");
        }
    });
        let event = status >> 16;
        if event != 0 && status != 0xffff {
            const EVENTS: Set = &[
                ("PTRACE_EVENT_FORK", 1),
                ("PTRACE_EVENT_VFORK", 2),
                ("PTRACE_EVENT_CLONE", 3),
                ("PTRACE_EVENT_EXEC", 4),
                ("PTRACE_EVENT_VFORK_DONE", 5),
                ("PTRACE_EVENT_EXIT", 6),
                ("PTRACE_EVENT_SECCOMP", 7),
                ("PTRACE_EVENT_STOP", 128),
            ];
            show.put("|");
            show.choice_plain(EVENTS, u64::from(event));
            show.put("<<16");
        }
}
pub fn status(show: &mut Show<'_>, address: u64) {
    if show.failed() || show.result() == 0 {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, status| wait_status(show, status.u32(0)));
}
/// What waitid(2) says of the child, or nothing if none ended.
pub fn child_info(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    signal_info_or_empty(show, address);
}
pub fn wait_who(show: &mut Show<'_>, id: u64) {
    // P_PIDFD.
    if show.arguments[0] as u32 == 3 {
        show.fd(id as i32);
    } else {
        show.task(if show.arguments[0] as u32 == 2 { Task::Group } else { Task::Process }, id as i32);
    }
}

/// Whose priority it is: a process, a group, or a user.
pub fn priority_who(show: &mut Show<'_>, id: u64) {
    whose(show, show.arguments[0], id);
}
pub fn disk_priority_who(show: &mut Show<'_>, id: u64) {
    // IOPRIO_WHO_PROCESS is 1, and PRIO_PROCESS is 0.
    whose(show, show.arguments[0].wrapping_sub(1), id);
}
fn whose(show: &mut Show<'_>, kind: u64, id: u64) {
    match kind as u32 {
        0 => show.pid(id as i32),
        1 => show.task(Task::Group, id as i32),
        _ => show.signed(i64::from(id as i32)),
    }
}

fn usage(show: &mut Show<'_>, address: u64) {
    show.record::<144>(address, |show, usage| {
        show.time_member("ru_utime", usage, 0, "tv_usec");
        show.time_member("ru_stime", usage, 16, "tv_usec");
        if show.short {
            return show.rest();
        }
        const REST: [&str; 14] = [
            "maxrss", "ixrss", "idrss", "isrss", "minflt", "majflt", "nswap", "inblock", "oublock", "msgsnd", "msgrcv",
            "nsignals", "nvcsw", "nivcsw",
        ];
        for (index, name) in REST.iter().enumerate() {
            show.field(&format!("ru_{name}"));
            show.number(usage.u64(32 + index * 8));
        }
    });
}
pub fn resources(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        usage(show, address);
    }
}
/// Those of the child that wait4(2) found.
pub fn child_resources(show: &mut Show<'_>, address: u64) {
    let has_child = crate::names::name(show.number) == Some("waitid") || show.result() > 0;
    if show.failed() || !has_child {
        show.pointer(address);
    } else {
        usage(show, address);
    }
}

fn limit_value(show: &mut Show<'_>, value: u64) {
    if value == u64::MAX {
        show.named(|show| show.number(value), |show| show.put("RLIM64_INFINITY"));
    } else if value > 1024 && value.is_multiple_of(1024) {
        show.named(|show| show.number(value), |show| show.write(format_args!("{}*1024", value / 1024)));
    } else {
        show.number(value);
    }
}
pub fn limits(show: &mut Show<'_>, address: u64) {
    show.record::<16>(address, |show, limits| {
        show.field("rlim_cur");
        limit_value(show, limits.u64(0));
        show.field("rlim_max");
        limit_value(show, limits.u64(8));
    });
}
pub fn limits_got(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        limits(show, address);
    }
}

/// A set of processors, by the bits that are set.
pub fn bits(show: &mut Show<'_>, address: u64, length: u64) {
    if address == 0 || !show.follow {
        return show.pointer(address);
    }
    // As many as a cpu_set_t of the C library has, for 1024 processors.
    const MOST: u64 = 128;
    let mut bytes = vec![0; length.min(MOST) as usize];
    if show.read(address, &mut bytes) < bytes.len() {
        return show.hex(address);
    }
    show.put("[");
    let mut is_first = true;
    let set = (0..bytes.len() * 8).filter(|bit| bytes[bit / 8] >> (bit % 8) & 1 != 0);
    let set: Vec<usize> = set.collect();
    for bit in set {
        if !is_first {
            show.put(" ");
        }
        is_first = false;
        show.number(bit as u64);
    }
    if length > MOST {
        show.put(if is_first { "..." } else { " ..." });
    }
    show.put("]");
}
pub fn processors(show: &mut Show<'_>, address: u64) {
    let length = show.arguments[1] & 0xffff_ffff;
    bits(show, address, length);
}
pub fn processors_got(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let length = show.result().max(0) as u64;
    bits(show, address, length);
}

pub fn priority(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, priority| show.signed(i64::from(priority.i32(0))));
}
/// The policy that sched_getscheduler(2) returns.
pub fn policy_result(show: &mut Show<'_>) -> bool {
    if show.outcome.is_none() {
        return false;
    }
    if !show.failed() {
        let policy = show.result() as u64;
        if SCHED.iter().any(|known| known.1 == policy) {
            show.noted_choice(SCHED, policy);
            show.hex_result = false;
        }
    }
    true
}
fn scheduling(show: &mut Show<'_>, address: u64, size: u64) {
    if size < 48 {
        return show.pointer(address);
    }
    show.record::<48>(address, |show, policy| {
        show.field("size");
        show.number(u64::from(policy.u32(0)));
        show.field("sched_policy");
        show.choice32(SCHED, u64::from(policy.u32(4)), "SCHED_???");
        show.field("sched_flags");
        show.flags(SCHED_FLAG, policy.u64(8), "SCHED_FLAG_???");
        show.field("sched_nice");
        show.signed(i64::from(policy.i32(16)));
        show.field("sched_priority");
        show.number(u64::from(policy.u32(20)));
        for (name, at) in [("runtime", 24), ("deadline", 32), ("period", 40)] {
            show.field(&format!("sched_{name}"));
            show.number(policy.u64(at));
        }
        if size >= 56 {
            for (name, at) in [("sched_util_min", 48), ("sched_util_max", 52)] {
                if let Some(value) = show.get_u32(address.wrapping_add(at)) {
                    show.field(name);
                    show.number(u64::from(value));
                }
            }
            show.more_bytes(address, 56, size);
        }
    });
}
pub fn scheduling_in(show: &mut Show<'_>, address: u64) {
    let size = show.get_u32(address).map_or(0, u64::from);
    // SCHED_ATTR_SIZE_VER0 stands for 0.
    scheduling(show, address, if size == 0 { 48 } else { size });
}
pub fn scheduling_got(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let size = show.get_u32(address).map_or(0, u64::from).min(show.arguments[2] & 0xffff_ffff);
    scheduling(show, address, size);
}

const CAPABILITY_VERSIONS: Set = &[
    ("_LINUX_CAPABILITY_VERSION_1", 0x1998_0330),
    ("_LINUX_CAPABILITY_VERSION_2", 0x2007_1026),
    ("_LINUX_CAPABILITY_VERSION_3", 0x2008_0522),
];
pub fn capability_header(show: &mut Show<'_>, address: u64) {
    show.record::<8>(address, |show, header| {
        show.field("version");
        show.choice32(CAPABILITY_VERSIONS, u64::from(header.u32(0)), "_LINUX_CAPABILITY_VERSION_???");
        show.field("pid");
        show.pid(header.i32(4));
    });
}
/// Capabilities, each as the bit that it is.
fn capability_set(show: &mut Show<'_>, set: u64) {
    if set == 0 {
        return show.put("0");
    }
    // The call takes them in two words, of which each is a number of its own.
    for (word, first) in [(set & 0xffff_ffff, 0), (set >> 32, 32)] {
        if word == 0 {
            continue;
        }
        if first != 0 && set & 0xffff_ffff != 0 {
            show.put("|");
        }
        show.kinds(word, |show, word| {
            let mut rest = word;
            for &(name, number) in CAP.iter().filter(|known| (first..first + 32).contains(&known.1)) {
                if rest >> (number - first) & 1 != 0 {
                    if rest != word {
                        show.put("|");
                    }
                    show.put("1<<");
                    show.put(name);
                    rest &= !(1 << (number - first));
                }
            }
            if rest != 0 {
                if rest != word {
                    show.put("|");
                }
                show.hex(rest);
            }
        });
    }
}
pub fn capabilities(show: &mut Show<'_>, address: u64) {
    if show.failed() && crate::names::name(show.number) == Some("capget") {
        return show.pointer(address);
    }
    // Version 1 has 32 bits of each set, and the others have the upper halves behind the lower ones.
    let header = show.arguments[0];
    let is_wide = show.get_u32(header).is_some_and(|version| version != 0x1998_0330);
    let mut bytes = [0; 24];
    let size = if is_wide { 24 } else { 12 };
    if !show.follow || address == 0 || show.read(address, &mut bytes[..size]) < size {
        return show.pointer(address);
    }
    let sets = Record(&bytes);
    show.put("{");
    for (index, name) in ["effective", "permitted", "inheritable"].iter().enumerate() {
        show.field(name);
        capability_set(show, u64::from(sets.u32(index * 4)) | u64::from(sets.u32(12 + index * 4)) << 32);
    }
    show.put("}");
}

/// The operation of futex(2), and what each one takes.
pub fn futex(show: &mut Show<'_>) -> bool {
    let [_, operation, value, time, second, third] = show.arguments;
    let operation = operation & 0xffff_ffff;
    let command = operation & 0x7f;
    // Only some operations may name the clock: FUTEX_WAIT, FUTEX_WAIT_BITSET, and FUTEX_WAIT_REQUEUE_PI.
    let names_clock = operation & 0x100 != 0 && !matches!(command, 0 | 9 | 11);
    let known = FUTEX.iter().find(|known| known.1 == command && !names_clock);
    show.next();
    let write = |show: &mut Show<'_>| {
        let Some((name, _)) = known else {
            return show.write(format_args!("{operation:#x} /* FUTEX_??? */"));
        };
        show.put(name);
        if operation & 0x80 != 0 {
            show.put(if command == 2 { "|FUTEX_PRIVATE_FLAG" } else { "_PRIVATE" });
        }
        if operation & 0x100 != 0 {
            show.put("|FUTEX_CLOCK_REALTIME");
        }
        if operation & !0x1ff != 0 {
            show.write(format_args!("|{:#x}", operation & !0x1ff));
        }
    };
    if known.is_some() {
        show.named(|show| show.hex(operation), write);
    } else {
        write(show);
    }
    let value = value & 0xffff_ffff;
    let count = |show: &mut Show<'_>, value: u64| {
        show.next();
        show.number(value & 0xffff_ffff);
    };
    let bits = |show: &mut Show<'_>, value: u64| {
        show.next();
        if value as u32 == u32::MAX {
            show.named(|show| show.hex(0xffff_ffff), |show| show.put("FUTEX_BITSET_MATCH_ANY"));
        } else {
            show.hex(value & 0xffff_ffff);
        }
    };
    let deadline = |show: &mut Show<'_>| {
        show.next();
        show.timespec(time);
    };
    let other = |show: &mut Show<'_>| {
        show.next();
        show.pointer(second);
    };
    match command {
        0 => {
            count(show, value);
            deadline(show);
        }
        1 | 2 => count(show, value),
        3 => {
            count(show, value);
            count(show, time);
            other(show);
        }
        4 | 12 => {
            count(show, value);
            count(show, time);
            other(show);
            count(show, third);
        }
        5 => {
            count(show, value);
            count(show, time);
            other(show);
            show.next();
            futex_change(show, third);
        }
        6 | 13 => deadline(show),
        7 | 8 => {}
        9 => {
            count(show, value);
            deadline(show);
            bits(show, third);
        }
        10 => {
            count(show, value);
            bits(show, third);
        }
        11 => {
            count(show, value);
            deadline(show);
            other(show);
        }
        _ => {
            count(show, value);
            for pointer in [time, second, third & 0xffff_ffff] {
                show.next();
                show.hex(pointer);
            }
        }
    }
    true
}
/// What FUTEX_WAKE_OP does to the second word, and what it compares.
fn futex_change(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    if value >> 31 & 1 != 0 {
        show.choice(&[("FUTEX_OP_OPARG_SHIFT", 8)], 8, "");
        show.put("<<28|");
    }
    show.choice(FUTEX_OPS, value >> 28 & 7, "FUTEX_OP_???");
    show.put("<<28|");
    show.hex(value >> 12 & 0xfff);
    show.put("<<12|");
    show.choice(FUTEX_CMP, value >> 24 & 15, "FUTEX_OP_CMP_???");
    show.put("<<24|");
    show.hex(value & 0xfff);
}
/// Flags of the newer calls, whose lowest two bits are the size of the word.
pub fn futex_flags(show: &mut Show<'_>, value: u64) {
    show.kinds(value & 0xffff_ffff, |show, value| {
        show.put(["FUTEX2_SIZE_U8", "FUTEX2_SIZE_U16", "FUTEX2_SIZE_U32", "FUTEX2_SIZE_U64"][(value & 3) as usize]);
        show.add_all_flags(FUTEX2, value & !3);
    });
}
pub fn futex_waiters(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[1] & 0xffff_ffff;
    futex_waiters_of(show, address, count);
}
pub fn futex_waiters_of(show: &mut Show<'_>, address: u64, count: u64) {
    show.array::<24>(address, count, |show, waiter, _| {
        show.put("{");
        show.field("val");
        show.hex(waiter.u64(0));
        show.field("uaddr");
        show.pointer(waiter.u64(8));
        show.field("flags");
        futex_flags(show, u64::from(waiter.u32(16)));
        if waiter.u32(20) != 0 {
            show.field("__reserved");
            show.hex(u64::from(waiter.u32(20)));
        }
        show.put("}");
    });
}

/// The flags that prctl(2) returned, by name unless -X raw wants none.
fn result_flags(show: &mut Show<'_>, set: Set, value: u64) {
    show.hex_result = true;
    if show.names != crate::options::Names::Raw {
        show.with_names(|show| show.noted_flags("", set, value));
    }
}

/// personality(2), before and after.
pub fn personality(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    // This only asks.
    if value == 0xffff_ffff {
        return show.hex(value);
    }
    let kind = value & 0xff;
    let flags = value & !0xff;
    match PER.iter().filter(|known| known.0 != "PER_CLEAR_ON_SETID").find(|known| known.1 == kind) {
        Some((name, _)) => show.named(|show| show.hex(kind), |show| show.put(name)),
        None => show.unknown(kind, "PER_???"),
    }
    show.more_flags(PER_FLAGS, flags);
}
pub fn personality_result(show: &mut Show<'_>) -> bool {
    if show.outcome.is_none() {
        return false;
    }
    if !show.failed() {
        let result = show.result() as u64;
        let note = show.aside(|show| personality(show, result));
        show.hex_result = true;
        show.say(" (");
        show.note.extend(note);
        show.say(")");
    }
    true
}

/// A program of a filter: struct sock_fprog.
pub fn filter(show: &mut Show<'_>, address: u64) {
    show.record::<16>(address, |show, program| {
        show.field("len");
        let count = u64::from(program.u16(0));
        show.number(count);
        show.field("filter");
        if show.short {
            return show.pointer(program.u64(8));
        }
        show.array::<8>(program.u64(8), count, |show, step, _| instruction(show, step));
    });
}
/// One step of a filter, in the words of linux/bpf_common.h.
pub fn instruction(show: &mut Show<'_>, step: Record<'_>) {
    let code = u64::from(step.u16(0));
    let jump = code & 7 == 5;
    show.put(if jump { "BPF_JUMP(" } else { "BPF_STMT(" });
    const CLASS: [&str; 8] = ["LD", "LDX", "ST", "STX", "ALU", "JMP", "RET", "MISC"];
    let class = CLASS[(code & 7) as usize];
    show.named(
        |show| show.hex(code),
        |show| {
            show.write(format_args!("BPF_{class}"));
            const SIZES: [&str; 4] = ["W", "H", "B", "DW"];
            const MODES: [&str; 8] = ["IMM", "ABS", "IND", "MEM", "LEN", "MSH", "", ""];
            const ALU: [&str; 11] = ["ADD", "SUB", "MUL", "DIV", "OR", "AND", "LSH", "RSH", "NEG", "MOD", "XOR"];
            const JUMPS: [&str; 5] = ["JA", "JEQ", "JGT", "JGE", "JSET"];
            let source = if code & 8 != 0 { "X" } else { "K" };
            let operation = (code >> 4 & 15) as usize;
            match code & 7 {
                0 | 1 if !MODES[(code >> 5 & 7) as usize].is_empty() => {
                    let size = SIZES[(code >> 3 & 3) as usize];
                    show.write(format_args!("|BPF_{size}|BPF_{}", MODES[(code >> 5 & 7) as usize]));
                }
                4 if operation < ALU.len() => show.write(format_args!("|BPF_{source}|BPF_{}", ALU[operation])),
                5 if operation < JUMPS.len() => show.write(format_args!("|BPF_{source}|BPF_{}", JUMPS[operation])),
                6 if code & 0xf8 == 0 => show.put("|BPF_K"),
                6 if code & 0xf8 == 8 => show.put("|BPF_X"),
                6 if code & 0xf8 == 0x10 => show.put("|BPF_A"),
                7 if code & 0xf8 == 0 => show.put("|BPF_TAX"),
                7 if code & 0xf8 == 0x80 => show.put("|BPF_TXA"),
                2 | 3 if code & 0xf8 == 0 => {}
                _ => show.write(format_args!("|{:#x}", code & 0xfff8)),
            }
        },
    );
    show.next();
    let value = u64::from(step.u32(4));
    if code == 6 && matches!(crate::names::name(show.number), Some("prctl" | "seccomp" | "ptrace")) {
        filter_answer(show, value);
    } else {
        show.hex(value);
    }
    if jump {
        for offset in [step.u8(2), step.u8(3)] {
            show.next();
            show.hex(u64::from(offset));
        }
    }
    show.put(")");
}
/// What a filter answers: an action, and data in its lower half.
fn filter_answer(show: &mut Show<'_>, value: u64) {
    show.choice(SECCOMP_RET, value & 0xffff_0000, "SECCOMP_RET_???");
    if value & 0xffff != 0 {
        show.put("|");
        show.hex(value & 0xffff);
    }
}
pub fn seccomp(show: &mut Show<'_>) -> bool {
    let [operation, flags, address, ..] = show.arguments;
    if show.outcome.is_none() {
        show.choice32(SECCOMP_OP, operation, "SECCOMP_SET_MODE_???");
        show.next();
        if operation as u32 == 1 {
            show.flags(SECCOMP_FLAG, flags & 0xffff_ffff, "SECCOMP_FILTER_FLAG_???");
        } else {
            show.hex(flags & 0xffff_ffff);
        }
        show.next();
        // SECCOMP_GET_NOTIF_SIZES gives its answer there.
        if operation as u32 == 3 && address != 0 {
            return false;
        }
    }
    match operation as u32 {
        1 => filter(show, address),
        2 => show.pointed::<4>(address, |show, action| {
            show.choice(SECCOMP_RET, u64::from(action.u32(0)), "SECCOMP_RET_???");
        }),
        3 => show.filled::<6>(address, |show, sizes| {
            for (name, at) in [("seccomp_notif", 0), ("seccomp_notif_resp", 2), ("seccomp_data", 4)] {
                show.field(name);
                show.number(u64::from(sizes.u16(at)));
            }
        }),
        _ => show.pointer(address),
    }
    true
}

/// The descriptor of another process that pidfd_getfd(2) takes.
pub fn descriptor_of_other(show: &mut Show<'_>, fd: u64) {
    show.fd_of_pidfd(show.arguments[0] as i32, fd as i32);
}

/// What kcmp(2) compares.
pub fn compare(show: &mut Show<'_>) -> bool {
    let [one, other, kind, first, second, _] = show.arguments;
    let fd_of = |show: &mut Show<'_>, process: u64, fd: u64| show.fd_of(process as i32, fd as i32);
    show.next();
    show.choice32(KCMP, kind, "KCMP_???");
    match kind as u32 {
        // KCMP_FILE.
        0 => {
            show.next();
            fd_of(show, one, first);
            show.next();
            fd_of(show, other, second);
        }
        // KCMP_EPOLL_TFD.
        7 => {
            show.next();
            fd_of(show, one, first);
            show.next();
            show.record::<12>(second, |show, slot| {
                show.field("efd");
                fd_of(show, other, u64::from(slot.u32(0)));
                show.field("tfd");
                fd_of(show, other, u64::from(slot.u32(4)));
                show.field("toff");
                show.number(u64::from(slot.u32(8)));
            });
        }
        // KCMP_VM to KCMP_SYSVSEM take nothing.
        1..=6 => {}
        _ => {
            for value in [first, second] {
                show.next();
                show.hex(value);
            }
        }
    }
    true
}

/// How many arguments an operation of prctl(2) takes, and what they are.
pub fn control(show: &mut Show<'_>) -> bool {
    let [operation, second, third, fourth, fifth, _] = show.arguments;
    let operation = operation & 0xffff_ffff;
    let name = PR.iter().find(|known| known.1 == operation).map_or("", |known| known.0);
    let begins = show.outcome.is_none();
    if begins {
        show.choice32(PR, operation, "PR_???");
    }
    let plain = |show: &mut Show<'_>, values: &[u64]| {
        for value in values {
            show.next();
            show.hex(*value);
        }
    };
    let flag_set = |show: &mut Show<'_>, set: Set, unknown: &str| {
        show.next();
        show.flags(set, second, unknown);
    };
    match name {
        // These return what they were asked for.
        "PR_GET_DUMPABLE" | "PR_GET_SECUREBITS" | "PR_GET_KEEPCAPS" | "PR_GET_SECCOMP" | "PR_GET_TIMERSLACK"
        | "PR_GET_TIMING" | "PR_GET_FP_MODE" | "PR_SVE_GET_VL" | "PR_SME_GET_VL" | "PR_RISCV_V_GET_CONTROL" => {
            if begins {
                return false;
            }
            if !show.failed() {
                let result = show.result() as u64;
                match name {
                    "PR_GET_DUMPABLE" => {
                        show.noted_choice(SUID_DUMP, result);
                        show.hex_result = false;
                    }
                    "PR_GET_SECUREBITS" if result != 0 => result_flags(show, SECBIT, result),
                    _ => {}
                }
            }
        }
        "PR_TASK_PERF_EVENTS_DISABLE" | "PR_TASK_PERF_EVENTS_ENABLE" => {}
        "PR_SET_PDEATHSIG" => {
            show.next();
            if second == 0 {
                show.put("0");
            } else {
                show.signal(second);
            }
        }
        "PR_GET_PDEATHSIG" | "PR_GET_CHILD_SUBREAPER" | "PR_GET_ENDIAN" | "PR_GET_FPEMU" | "PR_GET_FPEXC"
        | "PR_GET_TSC" | "PR_GET_UNALIGN" | "PR_GET_TID_ADDRESS" => {
            if begins {
                show.next();
                return false;
            }
            if show.failed() {
                show.pointer(second);
            } else if name == "PR_GET_TID_ADDRESS" {
                show.pointed::<8>(second, |show, address| show.hex(address.u64(0)));
            } else {
                show.pointed::<4>(second, |show, value| match name {
                    "PR_GET_PDEATHSIG" if value.u32(0) != 0 => show.signal(u64::from(value.u32(0))),
                    "PR_GET_TSC" => show.choice(TSC, u64::from(value.u32(0)), "PR_TSC_???"),
                    _ => show.number(u64::from(value.u32(0))),
                });
            }
        }
        "PR_SET_DUMPABLE" => {
            show.next();
            show.choice(SUID_DUMP, second, "SUID_DUMP_???");
        }
        "PR_SET_TSC" => {
            show.next();
            show.choice(TSC, second, "PR_TSC_???");
        }
        "PR_SET_KEEPCAPS" | "PR_SET_TIMING" | "PR_SET_TIMERSLACK" | "PR_SET_CHILD_SUBREAPER" | "PR_SET_FPEMU"
        | "PR_SET_FPEXC" | "PR_SET_ENDIAN" => {
            show.next();
            show.number(second);
        }
        "PR_SET_NAME" => {
            show.next();
            // TASK_COMM_LEN is 16, with the zero.
            show.text_of(second, 15);
        }
        "PR_GET_NAME" => {
            if begins {
                show.next();
                return false;
            }
            if show.failed() {
                show.pointer(second);
            } else {
                show.text_of(second, 15);
            }
        }
        "PR_SET_SECCOMP" => {
            show.next();
            show.choice(SECCOMP_MODE, second, "SECCOMP_MODE_???");
            if second == 2 {
                show.next();
                filter(show, third);
            }
        }
        "PR_CAPBSET_READ" | "PR_CAPBSET_DROP" => {
            show.next();
            show.choice(CAP, second, "CAP_???");
        }
        "PR_CAP_AMBIENT" => {
            show.next();
            show.choice(PR_CAP, second, "PR_CAP_AMBIENT_???");
            // PR_CAP_AMBIENT_IS_SET, _RAISE, and _LOWER take a capability.
            show.next();
            if matches!(second, 1..=3) {
                show.choice(CAP, third, "CAP_???");
            } else {
                show.hex(third);
            }
            plain(show, &[fourth, fifth]);
        }
        "PR_SET_SECUREBITS" => flag_set(show, SECBIT, "SECBIT_???"),
        "PR_SET_NO_NEW_PRIVS" | "PR_SET_THP_DISABLE" | "PR_SET_IO_FLUSHER" => {
            show.next();
            show.number(second);
            plain(show, &[third, fourth, fifth]);
        }
        "PR_SET_MM" => {
            show.next();
            show.choice(PR_MM, second, "PR_SET_MM_???");
            plain(show, &[third, fourth, fifth]);
        }
        "PR_SET_PTRACER" => {
            show.next();
            if second == u64::MAX {
                show.named(|show| show.put("-1"), |show| show.put("PR_SET_PTRACER_ANY"));
            } else {
                show.pid(second as i32);
            }
        }
        "PR_SET_VMA" => {
            show.next();
            show.choice(PR_VMA, second, "PR_SET_VMA_???");
            show.next();
            show.pointer(third);
            show.next();
            show.number(fourth);
            show.next();
            if second == 0 {
                show.text_of(fifth, 79);
            } else {
                show.hex(fifth);
            }
        }
        "PR_GET_SPECULATION_CTRL" => {
            if begins {
                show.next();
                show.choice(PR_SPEC, second, "PR_SPEC_???");
                return false;
            }
            if !show.failed() {
                let result = show.result() as u64;
                if result == 0 {
                    show.say(" (PR_SPEC_NOT_AFFECTED)");
                    show.hex_result = true;
                } else {
                    result_flags(show, PR_SPEC_VALUE, result);
                }
            }
        }
        "PR_SET_SPECULATION_CTRL" => {
            show.next();
            show.choice(PR_SPEC, second, "PR_SPEC_???");
            show.next();
            show.choice(PR_SPEC_VALUE, third, "PR_SPEC_???");
        }
        "PR_SET_MDWE" => {
            show.next();
            show.flags(PR_MDWE, second, "PR_MDWE_???");
            plain(show, &[third, fourth, fifth]);
        }
        "PR_SCHED_CORE" => {
            show.next();
            show.choice(PR_SCHED, second, "PR_SCHED_CORE_???");
            show.next();
            show.pid(third as i32);
            show.next();
            show.choice(&[("PIDTYPE_PID", 0), ("PIDTYPE_TGID", 1), ("PIDTYPE_PGID", 2)], fourth, "PIDTYPE_???");
            plain(show, &[fifth]);
        }
        "PR_SVE_SET_VL" | "PR_SME_SET_VL" => {
            show.next();
            show.hex(second);
        }
        _ => plain(show, &[second, third, fourth, fifth]),
    }
    true
}
const TSC: Set = &[("PR_TSC_ENABLE", 1), ("PR_TSC_SIGSEGV", 2)];

/// The arguments of ptrace(2) that a request takes.
pub fn trace(show: &mut Show<'_>) -> bool {
    let [request, thread, address, data, ..] = show.arguments;
    show.choice(PTRACE, request, "PTRACE_???");
    let Some((name, _)) = PTRACE.iter().find(|known| known.1 == request) else {
        show.next();
        show.pid(thread as i32);
        for value in [address, data] {
            show.next();
            show.pointer(value);
        }
        return true;
    };
    if *name == "PTRACE_TRACEME" {
        return true;
    }
    show.next();
    show.pid(thread as i32);
    if matches!(*name, "PTRACE_ATTACH" | "PTRACE_KILL" | "PTRACE_INTERRUPT" | "PTRACE_LISTEN") {
        return true;
    }
    show.next();
    match *name {
        "PTRACE_GETREGSET" | "PTRACE_SETREGSET" => show.choice(NOTES, address, "NT_???"),
        "PTRACE_GETSIGMASK" | "PTRACE_SETSIGMASK" | "PTRACE_SECCOMP_GET_FILTER" | "PTRACE_SECCOMP_GET_METADATA"
        | "PTRACE_GET_SYSCALL_INFO" => show.number(address),
        _ => show.pointer(address),
    }
    show.next();
    match *name {
        "PTRACE_CONT" | "PTRACE_DETACH" | "PTRACE_SYSCALL" | "PTRACE_SINGLESTEP" | "PTRACE_SYSEMU"
        | "PTRACE_SYSEMU_SINGLESTEP" => {
            if data == 0 {
                show.put("0");
            } else {
                show.signal(data);
            }
        }
        "PTRACE_SETOPTIONS" | "PTRACE_SEIZE" => show.flags(PTRACE_O, data, "PTRACE_O_???"),
        "PTRACE_GETREGSET" | "PTRACE_SETREGSET" => show.record::<16>(data, |show, piece| {
            show.field("iov_base");
            show.pointer(piece.u64(0));
            show.field("iov_len");
            show.number(piece.u64(8));
        }),
        _ => show.pointer(data),
    }
    true
}
/// Sets of registers: linux/elf.h.
const NOTES: Set = &[
    ("NT_PRSTATUS", 1),
    ("NT_FPREGSET", 2),
    ("NT_X86_XSTATE", 0x202),
    ("NT_ARM_VFP", 0x400),
    ("NT_ARM_TLS", 0x401),
    ("NT_ARM_HW_BREAK", 0x402),
    ("NT_ARM_HW_WATCH", 0x403),
    ("NT_ARM_SYSTEM_CALL", 0x404),
    ("NT_ARM_SVE", 0x405),
    ("NT_ARM_PAC_MASK", 0x406),
];

pub fn robust_list(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<8>(address, |show, head| show.pointer(head.u64(0)));
}

/// The operation of arch_prctl(2), which only x86-64 has.
#[cfg(target_arch = "x86_64")]
pub fn processor_control(show: &mut Show<'_>) -> bool {
    const CODES: Set = &[
        ("ARCH_SET_GS", 0x1001),
        ("ARCH_SET_FS", 0x1002),
        ("ARCH_GET_FS", 0x1003),
        ("ARCH_GET_GS", 0x1004),
        ("ARCH_GET_CPUID", 0x1011),
        ("ARCH_SET_CPUID", 0x1012),
        ("ARCH_GET_XCOMP_SUPP", 0x1021),
        ("ARCH_GET_XCOMP_PERM", 0x1022),
        ("ARCH_REQ_XCOMP_PERM", 0x1023),
        ("ARCH_GET_XCOMP_GUEST_PERM", 0x1024),
        ("ARCH_REQ_XCOMP_GUEST_PERM", 0x1025),
        ("ARCH_XCOMP_TILECFG", 0x1002_0000),
        ("ARCH_SHSTK_ENABLE", 0x5001),
        ("ARCH_SHSTK_DISABLE", 0x5002),
        ("ARCH_SHSTK_LOCK", 0x5003),
        ("ARCH_SHSTK_UNLOCK", 0x5004),
        ("ARCH_SHSTK_STATUS", 0x5005),
    ];
    let [code, address, ..] = show.arguments;
    let gets = matches!(code as u32, 0x1003 | 0x1004 | 0x1021 | 0x1022 | 0x1024);
    if show.outcome.is_none() {
        show.choice32(CODES, code, "ARCH_???");
        show.next();
        if gets {
            return false;
        }
    }
    if gets && !show.failed() {
        show.pointed::<8>(address, |show, value| show.hex(value.u64(0)));
    } else {
        show.hex(address);
    }
    true
}

/// restart_syscall(2), which goes on with the call before it.
pub fn resumed(show: &mut Show<'_>) -> bool {
    match show.previous.and_then(crate::names::name) {
        Some(name) => show.write(format_args!("<... resuming interrupted {name} ...>")),
        None => show.put("<... resuming interrupted system call ...>"),
    }
    true
}
