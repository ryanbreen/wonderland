//! Signals, what waits for descriptors, and times.
use crate::show::{Record, Show, MOST_ELEMENTS};
use bu_calls::*;

/// struct sigaction, as the kernel takes it.
fn action(show: &mut Show<'_>, address: u64) {
    show.record::<32>(address, |show, action| {
        show.field("sa_handler");
        match action.u64(0) {
            0 => show.named(|show| show.put("NULL"), |show| show.put("SIG_DFL")),
            1 => show.named(|show| show.put("0x1"), |show| show.put("SIG_IGN")),
            u64::MAX => show.named(|show| show.hex(u64::MAX), |show| show.put("SIG_ERR")),
            handler => show.pointer(handler),
        }
        show.field("sa_mask");
        show.signal_set(action.u64(24));
        show.field("sa_flags");
        show.flags(SA, action.u64(8), "SA_???");
        // SA_RESTORER.
        if action.u64(8) & 0x0400_0000 != 0 {
            show.field("sa_restorer");
            show.pointer(action.u64(16));
        }
    });
}
pub fn action_in(show: &mut Show<'_>, address: u64) {
    action(show, address);
}
pub fn action_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        action(show, address);
    }
}

/// A set of signals whose size is the next argument.
fn sized(show: &mut Show<'_>, address: u64) {
    show.signals(address, 8);
}
pub fn set_in(show: &mut Show<'_>, address: u64) {
    sized(show, address);
}
pub fn set_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        sized(show, address);
    }
}

pub fn stack(show: &mut Show<'_>, address: u64) {
    show.record::<24>(address, |show, stack| {
        show.field("ss_sp");
        show.pointer(stack.u64(0));
        show.field("ss_flags");
        show.flags(SS, u64::from(stack.u32(8)), "SS_???");
        show.field("ss_size");
        show.number(stack.u64(16));
    });
}
pub fn stack_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        stack(show, address);
    }
}

/// siginfo_t: what is known of a signal depends on where it came from.
pub fn signal_info(show: &mut Show<'_>, info: Record<'_>) {
    let number = u64::from(info.u32(0));
    let (code, error) = (info.i32(8), info.u32(4));
    show.put("{");
    show.field("si_signo");
    show.signal(number);
    show.field("si_code");
    let own: Set = match number {
        4 => SI_ILL,
        5 => SI_TRAP,
        7 => SI_BUS,
        8 => SI_FPE,
        11 => SI_SEGV,
        17 => SI_CLD,
        29 => SI_POLL,
        31 => SI_SYS,
        _ => &[],
    };
    let sets = [SI, own];
    match sets.iter().flat_map(|set| set.iter()).find(|known| known.1 as i32 == code) {
        Some((name, _)) => show.named(|show| show.hex(u64::from(code as u32)), |show| show.put(name)),
        None => show.hex(u64::from(code as u32)),
    }
    if error != 0 {
        show.field("si_errno");
        match error_name(u64::from(error)) {
            Some(name) => show.named(|show| show.number(u64::from(error)), |show| show.put(name)),
            None => show.number(u64::from(error)),
        }
    }
    let sender = |show: &mut Show<'_>| {
        show.field("si_pid");
        show.pid(info.i32(16));
        show.field("si_uid");
        show.id(info.u32(20));
    };
    let value = |show: &mut Show<'_>, at: usize| {
        if info.u64(at) != 0 {
            show.field("si_int");
            show.signed(i64::from(info.i32(at)));
            show.field("si_ptr");
            show.pointer(info.u64(at));
        }
    };
    match code {
        // SI_USER and SI_TKILL.
        0 | -6 => sender(show),
        // SI_TIMER.
        -2 => {
            show.field("si_timerid");
            show.hex(u64::from(info.u32(16)));
            show.field("si_overrun");
            show.signed(i64::from(info.i32(20)));
            value(show, 24);
        }
        // Another program made it: SI_QUEUE, SI_MESGQ, and the like.
        ..0 => {
            sender(show);
            value(show, 24);
        }
        _ => match number {
            17 => {
                sender(show);
                show.field("si_status");
                let status = info.i32(24);
                // CLD_EXITED has the status of the exit, and the others a signal.
                if code == 1 {
                    show.signed(i64::from(status));
                } else {
                    show.signal(status as u32 as u64);
                }
                for (name, at) in [("si_utime", 32), ("si_stime", 40)] {
                    show.field(name);
                    show.ticks(info.u64(at));
                }
            }
            4 | 5 | 7 | 8 | 11 => {
                if code != 0x80 || info.u64(16) != 0 {
                    show.field("si_addr");
                    show.pointer(info.u64(16));
                }
            }
            29 => {
                show.field("si_band");
                show.number(info.u64(16));
                show.field("si_fd");
                show.fd(info.i32(24));
            }
            31 => {
                show.field("si_call_addr");
                show.pointer(info.u64(16));
                show.field("si_syscall");
                let call = info.u32(24);
                match crate::names::name(call) {
                    Some(name) if info.u32(28) == crate::filter::MACHINE => {
                        show.named(|show| show.number(u64::from(call)), |show| show.write(format_args!("__NR_{name}")));
                    }
                    _ => show.number(u64::from(call)),
                }
                show.field("si_arch");
                const MACHINES: Set = &[
                    ("AUDIT_ARCH_AARCH64", 0xc000_00b7),
                    ("AUDIT_ARCH_ARM", 0x4000_0028),
                    ("AUDIT_ARCH_I386", 0x4000_0003),
                    ("AUDIT_ARCH_X86_64", 0xc000_003e),
                ];
                show.choice(MACHINES, u64::from(info.u32(28)), "AUDIT_ARCH_???");
            }
            _ if code == 0x80 && info.u64(16) == 0 => {}
            _ => {
                if info.u64(16) != 0 {
                    sender(show);
                    value(show, 24);
                }
            }
        },
    }
    show.put("}");
}
/// One in the memory of the program, or `{}` for a signal that is none.
pub fn signal_info_or_empty(show: &mut Show<'_>, address: u64) {
    if !show.follow {
        return show.pointer(address);
    }
    match show.get::<128>(address) {
        Some(bytes) if Record(&bytes).u32(0) == 0 => show.put("{}"),
        Some(bytes) => signal_info(show, Record(&bytes)),
        // The call may have been given less than a whole one.
        None => match show.get::<48>(address) {
            Some(bytes) => signal_info(show, Record(&bytes)),
            None => show.pointer(address),
        },
    }
}
pub fn info_in(show: &mut Show<'_>, address: u64) {
    signal_info_or_empty(show, address);
}
pub fn info_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        signal_info_or_empty(show, address);
    }
}
/// The signal that rt_sigtimedwait(2) returns.
pub fn signal_result(show: &mut Show<'_>) -> bool {
    if show.outcome.is_none() {
        return false;
    }
    let result = show.result() as u64;
    if !show.failed() && result != 0 {
        let note = show.aside(|show| show.with_names(|show| show.signal(result)));
        show.say(" (");
        show.note.extend(note);
        show.say(")");
    }
    true
}
/// A signal, where 0 only asks whether it could be sent.
pub fn signal(show: &mut Show<'_>, number: u64) {
    if number as u32 == 0 {
        show.put("0");
    } else {
        show.signal(number & 0xffff_ffff);
    }
}

// What waits for descriptors.

/// struct pollfd: before the call without the events that came.
fn poll_list(show: &mut Show<'_>, address: u64, count: u64) {
    show.array::<8>(address, count, |show, entry, _| {
        show.put("{");
        show.field("fd");
        show.fd(entry.i32(0));
        if entry.i32(0) >= 0 {
            show.field("events");
            show.flags(POLL, u64::from(entry.u16(4)), "POLL???");
        }
        show.put("}");
    });
}
/// What came, for the note at the end.
fn poll_note(show: &mut Show<'_>, address: u64, count: u64, time: Option<Vec<u8>>) {
    let result = show.result();
    if show.failed() {
        return;
    }
    let left = time.filter(|_| result > 0);
    if result == 0 {
        return show.say(" (Timeout)");
    }
    let most = show.config.length;
    let note = show.aside(|show| {
        show.put("[");
        let mut shown = 0;
        for index in 0..count.min(MOST_ELEMENTS) {
            let Some(bytes) = show.get::<8>(address.wrapping_add(index * 8)) else {
                break;
            };
            let entry = Record(&bytes);
            if entry.i32(0) < 0 || entry.u16(6) == 0 {
                continue;
            }
            if shown == most && show.short {
                show.rest();
                break;
            }
            shown += 1;
            show.next();
            show.put("{fd=");
            show.fd(entry.i32(0));
            show.field("revents");
            show.flags(POLL, u64::from(entry.u16(6)), "POLL???");
            show.put("}");
        }
        show.put("]");
        if let Some(left) = left {
            show.put(", left ");
            show.text.extend(left);
        }
    });
    show.say(" (");
    show.note.extend(note);
    show.say(")");
}
#[cfg(target_arch = "x86_64")]
pub fn poll(show: &mut Show<'_>) -> bool {
    let [address, count, time, ..] = show.arguments;
    let count = count & 0xffff_ffff;
    if show.outcome.is_none() {
        poll_list(show, address, count);
        show.next();
        show.number(count);
        show.next();
        show.signed(i64::from(time as i32));
        return false;
    }
    poll_note(show, address, count, None);
    true
}
pub fn poll_with_mask(show: &mut Show<'_>) -> bool {
    let [address, count, time, mask, size, _] = show.arguments;
    let count = count & 0xffff_ffff;
    if show.outcome.is_none() {
        poll_list(show, address, count);
        show.next();
        show.number(count);
        show.next();
        show.timespec(time);
        show.next();
        show.signals(mask, size);
        show.next();
        show.number(size);
        return false;
    }
    let left = (time != 0).then(|| show.aside(|show| show.timespec(time)));
    poll_note(show, address, count, left);
    true
}

/// A set of descriptors for select(2). None that the numbers fit in is no set.
fn descriptor_set(show: &mut Show<'_>, address: u64, count: i32) {
    let Some(set) = descriptors(show, address, count) else {
        return show.pointer(address);
    };
    show.put("[");
    for (index, fd) in set.into_iter().enumerate() {
        if index != 0 {
            show.put(" ");
        }
        show.fd(fd);
    }
    show.put("]");
}
fn descriptors(show: &mut Show<'_>, address: u64, count: i32) -> Option<Vec<i32>> {
    if address == 0 || !(0..=1 << 20).contains(&count) {
        return None;
    }
    // The kernel reads whole words.
    let mut bytes = vec![0; (count as usize).div_ceil(64) * 8];
    if show.read(address, &mut bytes) < bytes.len() {
        return None;
    }
    Some((0..count).filter(|&fd| bytes[fd as usize / 8] >> (fd % 8) & 1 != 0).collect())
}
fn select_note(show: &mut Show<'_>, time: Option<Vec<u8>>) {
    let [count, read, write, except, ..] = show.arguments;
    if show.failed() {
        return;
    }
    if show.result() == 0 {
        return show.say(" (Timeout)");
    }
    let note = show.aside(|show| {
        for (name, address) in [("in", read), ("out", write), ("except", except)] {
            let ready = descriptors(show, address, count as i32);
            if ready.is_some_and(|ready| !ready.is_empty()) {
                show.next();
                show.put(name);
                show.put(" ");
                descriptor_set(show, address, count as i32);
            }
        }
        if let Some(time) = time {
            show.next();
            show.put("left ");
            show.text.extend(time);
        }
    });
    show.say(" (");
    // The first part has no other before it.
    show.note.extend(note.strip_prefix(b", ").unwrap_or(&note));
    show.say(")");
}
fn select_sets(show: &mut Show<'_>) {
    let [count, read, write, except, ..] = show.arguments;
    show.signed(i64::from(count as i32));
    for address in [read, write, except] {
        show.next();
        descriptor_set(show, address, count as i32);
    }
}
#[cfg(target_arch = "x86_64")]
pub fn select(show: &mut Show<'_>) -> bool {
    let time = show.arguments[4];
    if show.outcome.is_none() {
        select_sets(show);
        show.next();
        show.timeval(time);
        return false;
    }
    let left = (time != 0).then(|| show.aside(|show| show.timeval(time)));
    select_note(show, left);
    true
}
pub fn select_with_mask(show: &mut Show<'_>) -> bool {
    let [.., time, mask] = show.arguments;
    if show.outcome.is_none() {
        select_sets(show);
        show.next();
        show.timespec(time);
        show.next();
        show.record::<16>(mask, |show, mask| {
            show.field("sigmask");
            show.signals(mask.u64(0), mask.u64(8));
            show.field("sigsetsize");
            show.number(mask.u64(8));
        });
        return false;
    }
    let left = (time != 0).then(|| show.aside(|show| show.timespec(time)));
    select_note(show, left);
    true
}

/// struct epoll_event, which is packed on x86-64.
const EVENT: usize = if cfg!(target_arch = "x86_64") { 12 } else { 16 };
fn event(show: &mut Show<'_>, event: Record<'_>) {
    show.field("events");
    show.flags(EPOLL, u64::from(event.u32(0)), "EPOLL???");
    show.field("data");
    let data = event.u64(EVENT - 8);
    if data == 0 {
        show.put("0");
    } else {
        show.hex(data);
    }
}
pub fn epoll_change(show: &mut Show<'_>, address: u64) {
    // EPOLL_CTL_DEL looks at none.
    if show.arguments[1] as u32 == 2 {
        return show.pointer(address);
    }
    show.record::<EVENT>(address, event);
}
pub fn epoll_events(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let count = show.result() as u64;
    show.array::<EVENT>(address, count, |show, ready, _| {
        show.put("{");
        event(show, ready);
        show.put("}");
    });
}

// Times.

pub fn time_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        show.timespec(address);
    }
}
pub fn timeval_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        show.timeval(address);
    }
}
/// The rest of a sleep, which is only there after a signal.
pub fn time_left(show: &mut Show<'_>, address: u64) {
    let is_interrupted = show.outcome.is_some_and(|outcome| outcome.is_interrupted());
    if is_interrupted {
        show.timespec(address);
    } else {
        show.pointer(address);
    }
}
pub fn clock_time_left(show: &mut Show<'_>, address: u64) {
    // TIMER_ABSTIME has no rest.
    if show.arguments[1] & 1 != 0 {
        return show.pointer(address);
    }
    time_left(show, address);
}
pub fn time_zone(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.record::<8>(address, |show, zone| {
        show.field("tz_minuteswest");
        show.signed(i64::from(zone.i32(0)));
        show.field("tz_dsttime");
        show.signed(i64::from(zone.i32(4)));
    });
}
fn timer(show: &mut Show<'_>, address: u64, part: &str) {
    show.record::<32>(address, |show, timer| {
        show.time_member("it_interval", timer, 0, part);
        show.time_member("it_value", timer, 16, part);
    });
}
pub fn timer_in(show: &mut Show<'_>, address: u64) {
    timer(show, address, "tv_nsec");
}
pub fn timer_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        timer(show, address, "tv_nsec");
    }
}
pub fn alarm_in(show: &mut Show<'_>, address: u64) {
    timer(show, address, "tv_usec");
}
pub fn alarm_out(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        show.pointer(address);
    } else {
        timer(show, address, "tv_usec");
    }
}
/// struct sigevent.
pub fn notification(show: &mut Show<'_>, address: u64) {
    show.record::<32>(address, |show, event| {
        if event.u64(0) != 0 {
            show.field("sigev_value");
            show.write(format_args!("{{sival_int={}, sival_ptr=", event.i32(0)));
            show.pointer(event.u64(0));
            show.put("}");
        }
        show.field("sigev_signo");
        let kind = event.u32(12);
        let signal = event.u32(8);
        // SIGEV_SIGNAL, SIGEV_THREAD, and SIGEV_THREAD_ID send it.
        if signal != 0 && matches!(kind, 0 | 2 | 4) {
            show.signal(u64::from(signal));
        } else {
            show.number(u64::from(signal));
        }
        show.field("sigev_notify");
        show.choice(SIGEV, u64::from(kind), "SIGEV_???");
        match kind {
            4 => {
                show.field("sigev_notify_thread_id");
                show.signed(i64::from(event.i32(16)));
            }
            2 => {
                show.field("sigev_notify_function");
                show.pointer(event.u64(16));
                show.field("sigev_notify_attributes");
                show.pointer(event.u64(24));
            }
            _ => {}
        }
    });
}
/// The number of a new timer.
pub fn timer_number(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, id| show.signed(i64::from(id.i32(0))));
}
pub fn process_times(show: &mut Show<'_>, address: u64) {
    show.filled::<32>(address, |show, times| {
        for (index, name) in ["tms_utime", "tms_stime", "tms_cutime", "tms_cstime"].iter().enumerate() {
            show.field(name);
            show.ticks(times.u64(index * 8));
        }
    });
}
/// struct timex. It is read and written, and shown as it is after the call.
pub fn clock_change(show: &mut Show<'_>) -> bool {
    let at = usize::from(crate::names::name(show.number) != Some("adjtimex"));
    if show.outcome.is_none() {
        if at != 0 {
            show.next();
        }
        return false;
    }
    let address = show.arguments[at];
    show.filled::<208>(address, |show, clock| {
        show.field("modes");
        let modes = u64::from(clock.u32(0));
        match modes {
            0x8001 => show.named(|show| show.hex(modes), |show| show.put("ADJ_OFFSET_SINGLESHOT")),
            0xa001 => show.named(|show| show.hex(modes), |show| show.put("ADJ_OFFSET_SS_READ")),
            _ => show.flags(ADJ, modes, "ADJ_???"),
        }
        for (name, at) in [("offset", 8), ("freq", 16), ("maxerror", 24), ("esterror", 32)] {
            show.field(name);
            show.signed(clock.i64(at));
        }
        show.field("status");
        show.flags(STA, u64::from(clock.u32(40)), "STA_???");
        for (name, at) in [("constant", 48), ("precision", 56), ("tolerance", 64)] {
            show.field(name);
            show.signed(clock.i64(at));
        }
        show.time_member("time", clock, 72, "tv_usec");
        for (name, at) in [("tick", 88), ("ppsfreq", 96), ("jitter", 104)] {
            show.field(name);
            show.signed(clock.i64(at));
        }
        show.field("shift");
        show.signed(i64::from(clock.i32(112)));
        for (name, at) in [("stabil", 120), ("jitcnt", 128), ("calcnt", 136), ("errcnt", 144), ("stbcnt", 152)] {
            show.field(name);
            show.signed(clock.i64(at));
        }
        show.field("tai");
        show.signed(i64::from(clock.i32(160)));
    });
    if !show.failed() && show.follow {
        const STATES: [&str; 6] = ["TIME_OK", "TIME_INS", "TIME_DEL", "TIME_OOP", "TIME_WAIT", "TIME_ERROR"];
        if let Some(state) = STATES.get(show.result() as usize) {
            show.say(&format!(" ({state})"));
        }
    }
    true
}
/// linux/timex.h.
const STA: Set = &[
    ("STA_PLL", 1),
    ("STA_PPSFREQ", 2),
    ("STA_PPSTIME", 4),
    ("STA_FLL", 8),
    ("STA_INS", 0x10),
    ("STA_DEL", 0x20),
    ("STA_UNSYNC", 0x40),
    ("STA_FREQHOLD", 0x80),
    ("STA_PPSSIGNAL", 0x100),
    ("STA_PPSJITTER", 0x200),
    ("STA_PPSWANDER", 0x400),
    ("STA_PPSERROR", 0x800),
    ("STA_CLOCKERR", 0x1000),
    ("STA_NANO", 0x2000),
    ("STA_MODE", 0x4000),
    ("STA_CLK", 0x8000),
];
