//! What io_uring_setup(2) and io_uring_register(2) point to: the structures of linux/io_uring.h.
use super::{files, process};
use crate::show::{Record, Show};
use bu_calls::*;

/// The bit of a command of io_uring_register(2) that makes the first argument the index of a ring among those that the
/// thread registered, and the flag of io_uring_enter(2) for the same.
const REGISTERED: u64 = 1 << 31;
const ENTER_REGISTERED: u64 = 1 << 4;
/// The flag of a new ring that has no descriptor, but only such an index.
const ONLY_REGISTERED: u32 = 1 << 15;

/// Whether the first argument of io_uring_enter(2) or io_uring_register(2) is an index, and not a descriptor.
pub fn is_index(name: &str, arguments: &[u64]) -> bool {
    match (name, arguments) {
        ("io_uring_enter", [_, _, _, flags, ..]) => flags & ENTER_REGISTERED != 0,
        ("io_uring_register", [_, command, ..]) => command & REGISTERED != 0,
        _ => false,
    }
}
fn ring(show: &mut Show<'_>, value: u64, is_index: bool) {
    match is_index {
        true => show.number(value & 0xffff_ffff),
        false => show.fd(value as i32),
    }
}
pub fn entered(show: &mut Show<'_>, value: u64) {
    ring(show, value, is_index("io_uring_enter", &show.arguments));
}
pub fn registered(show: &mut Show<'_>, value: u64) {
    ring(show, value, is_index("io_uring_register", &show.arguments));
}

/// The parameters of a new ring. The kernel fills the second half in.
pub fn setup(show: &mut Show<'_>) -> bool {
    let address = show.arguments[1];
    let flags = show.get::<12>(address).map_or(0, |bytes| Record(&bytes).u32(8));
    show.is_descriptor = flags & ONLY_REGISTERED == 0;
    if show.outcome.is_none() {
        show.put(", ");
    }
    let Some(bytes) = show.get::<120>(address).filter(|_| show.follow) else {
        if show.outcome.is_none() {
            show.pointer(address);
        }
        return true;
    };
    let ring = Record(&bytes);
    if show.outcome.is_none() {
        const ATTACH_WQ: u32 = 1 << 5;
        let flags = ring.u32(8);
        show.put("{");
        show.field("flags");
        show.flags(IORING_SETUP, flags.into(), "IORING_SETUP_???");
        show.field("sq_thread_cpu");
        show.hex(ring.u32(12).into());
        number(show, "sq_thread_idle", ring.u32(16));
        if flags & ATTACH_WQ != 0 {
            show.field("wq_fd");
            show.fd(ring.i32(24));
        }
        words(show, "resv", ring, 28, 3);
        return false;
    }
    if !show.failed() {
        number(show, "sq_entries", ring.u32(0));
        number(show, "cq_entries", ring.u32(4));
        show.field("features");
        show.flags(IORING_FEAT, ring.u32(20).into(), "IORING_FEAT_???");
        const SUBMITTED: [&str; 7] = [
            "head",
            "tail",
            "ring_mask",
            "ring_entries",
            "flags",
            "dropped",
            "array",
        ];
        const COMPLETED: [&str; 7] = [
            "head",
            "tail",
            "ring_mask",
            "ring_entries",
            "overflow",
            "cqes",
            "flags",
        ];
        for (name, members, at) in [("sq_off", SUBMITTED, 40), ("cq_off", COMPLETED, 80)] {
            show.field(name);
            show.put("{");
            for (index, member) in members.iter().enumerate() {
                number(show, member, ring.u32(at + index * 4));
            }
            words(show, "resv1", ring, at + 28, 1);
            show.field("user_addr");
            show.hex(ring.u64(at + 32));
            show.put("}");
        }
    }
    show.put("}");
    true
}

/// The command of io_uring_register(2) and all that follows it.
pub fn register(show: &mut Show<'_>) -> bool {
    let [_, command, address, count, ..] = show.arguments;
    let (command, count) = (command & 0xffff_ffff, count & 0xffff_ffff);
    if show.outcome.is_none() {
        show.put(", ");
        show.choice(
            IORING_REGISTER,
            command & !REGISTERED,
            "IORING_REGISTER_???",
        );
        if command & REGISTERED != 0 {
            show.put("|");
            show.named(
                |show| show.hex(REGISTERED),
                |show| show.put("IORING_REGISTER_USE_REGISTERED_RING"),
            );
        }
        show.put(", ");
    }
    if !resource(show, command & !REGISTERED, address, count) {
        return false;
    }
    show.put(", ");
    show.number(count);
    true
}

/// What the command registers, or false where the end of the call decides that.
fn resource(show: &mut Show<'_>, command: u64, address: u64, count: u64) -> bool {
    let begins = show.outcome.is_none();
    let is_one = count == 1;
    match command {
        0 => files::pieces(show, address, count, None),
        2 | 4 | 7 => descriptors(show, address, count),
        6 => show.record::<16>(address, |show, update| {
            number(show, "offset", update.u32(0));
            reserved(show, "resv", update.u32(4).into());
            show.field("fds");
            descriptors(show, update.u64(8), count);
        }),
        8 => return probe(show, address, count),
        11 => show.array::<16>(address, count, |show, rule, _| restriction(show, rule)),
        13 | 15 => sized(show, address, count, |show, given| {
            let length = given.u32(0).into();
            number(show, "nr", given.u32(0));
            show.field("flags");
            show.flags(
                IORING_RSRC_REGISTER,
                given.u32(4).into(),
                "IORING_RSRC_REGISTER_???",
            );
            reserved(show, "resv2", given.u64(8));
            data_and_tags(show, given, 16, length, command == 13);
        }),
        14 | 16 => sized(show, address, count, |show, given| {
            let length = given.u32(24).into();
            number(show, "offset", given.u32(0));
            reserved(show, "resv", given.u32(4).into());
            data_and_tags(show, given, 8, length, command == 14);
            number(show, "nr", given.u32(24));
            reserved(show, "resv2", given.u32(28).into());
        }),
        17 => process::bits(show, address, count),
        19 if begins => {
            workers(show, address, count);
            if address != 0 && count != 0 && show.text.last() == Some(&b']') {
                show.put(" => ");
                return false;
            }
        }
        19 if show.failed() => show.pointer(address),
        19 => workers(show, address, count),
        20 | 21 => show.array::<16>(address, count, |show, slot, _| {
            show.put("{");
            show.field("offset");
            show.signed(slot.i32(0).into());
            reserved(show, "resv", slot.u32(4).into());
            let data = slot.u64(8);
            if command == 20 {
                show.field("data");
                show.fd(data as i32);
            } else if data != 0 {
                show.field("data");
                show.hex(data);
            }
            show.put("}");
        }),
        22 | 23 if is_one => show.record::<40>(address, |show, ring| {
            show.field("ring_addr");
            show.pointer(ring.u64(0));
            number(show, "ring_entries", ring.u32(8));
            number(show, "bgid", ring.u16(12).into());
            show.field("flags");
            show.hex(ring.u16(14).into());
            long_words(show, "resv", ring, 16, 3);
        }),
        24 if is_one => show.record::<64>(address, |show, cancel| {
            show.field("addr");
            show.pointer(cancel.u64(0));
            show.field("fd");
            show.fd(cancel.i32(8));
            show.field("flags");
            show.flags(
                IORING_ASYNC_CANCEL,
                cancel.u32(12).into(),
                "IORING_ASYNC_CANCEL_???",
            );
            show.time_member("timeout", cancel, 16, "tv_nsec");
            show.field("opcode");
            show.choice(IORING_OP, cancel.u8(32).into(), "IORING_OP_???");
            bytes(show, "pad", cancel, 33, 7);
            long_words(show, "pad2", cancel, 40, 3);
        }),
        25 if is_one => show.record::<16>(address, |show, range| {
            number(show, "off", range.u32(0));
            number(show, "len", range.u32(4));
            reserved(show, "resv", range.u64(8));
        }),
        26 | 28 if begins && is_one => return false,
        26 if is_one => show.filled::<40>(address, |show, status| {
            show.field("buf_group");
            show.hex(status.u32(0).into());
            number(show, "head", status.u32(4));
            words(show, "resv", status, 8, 8);
        }),
        28 if is_one => show.filled::<16>(address, polling),
        27 if is_one && begins => {
            show.record::<16>(address, polling);
            return false;
        }
        27 if is_one => {
            if !show.failed() && show.follow {
                show.put(" => ");
                show.record::<16>(address, polling);
            }
        }
        29 if count == 0 => show.record::<16>(address, |show, clock| {
            show.field("clockid");
            show.choice32(CLOCK, clock.u32(0).into(), "CLOCK_???");
            words(show, "__resv", clock, 4, 3);
        }),
        30 if is_one => show.record::<32>(address, |show, clone| {
            show.field("src_fd");
            show.fd(clone.i32(0));
            show.field("flags");
            show.flags(
                IORING_REGISTER_CLONE,
                clone.u32(4).into(),
                "IORING_REGISTER_???",
            );
            number(show, "src_off", clone.u32(8));
            number(show, "dst_off", clone.u32(12));
            number(show, "nr", clone.u32(16));
            words(show, "pad", clone, 20, 3);
        }),
        _ => show.pointer(address),
    }
    true
}

/// Which operations the kernel knows. The caller gives zeros, which say nothing, and the kernel fills them in.
fn probe(show: &mut Show<'_>, address: u64, count: u64) -> bool {
    const HEAD: usize = 16;
    let mut bytes = vec![0; HEAD + 8 * count.min(256) as usize];
    if count > 256 || address == 0 || !show.follow || show.read(address, &mut bytes) < bytes.len() {
        show.pointer(address);
        return true;
    }
    if show.outcome.is_none() && bytes.iter().all(|&byte| byte == 0) {
        return false;
    }
    if show.failed() {
        show.pointer(address);
        return true;
    }
    let given = Record(&bytes);
    let count = if show.outcome.is_none() {
        count
    } else {
        count.min(given.u8(1).into())
    };
    show.put("{");
    show.field("last_op");
    show.choice_in_tens(IORING_OP, given.u8(0).into(), "IORING_OP_???");
    number(show, "ops_len", given.u8(1).into());
    reserved(show, "resv", given.u16(2).into());
    words(show, "resv2", given, 4, 3);
    show.field("ops");
    show.array::<8>(
        address.wrapping_add(HEAD as u64),
        count,
        |show, operation, _| {
            show.put("{");
            show.field("op");
            show.choice_in_tens(IORING_OP, operation.u8(0).into(), "IORING_OP_???");
            reserved(show, "resv", operation.u8(1).into());
            show.field("flags");
            show.flags(IO_URING_OP, operation.u16(2).into(), "IO_URING_OP_???");
            reserved(show, "resv2", operation.u32(4).into());
            show.put("}");
        },
    );
    show.put("}");
    true
}

fn restriction(show: &mut Show<'_>, rule: Record<'_>) {
    let what = u64::from(rule.u8(2));
    show.put("{");
    show.field("opcode");
    show.choice(
        IORING_RESTRICTION,
        rule.u16(0).into(),
        "IORING_RESTRICTION_???",
    );
    match rule.u16(0) {
        0 => {
            show.field("register_op");
            show.choice(IORING_REGISTER, what, "IORING_REGISTER_???");
        }
        1 => {
            show.field("sqe_op");
            show.choice(IORING_OP, what, "IORING_OP_???");
        }
        2 | 3 => {
            show.field("sqe_flags");
            show.flags(IOSQE, what, "IOSQE_???");
        }
        _ => {
            show.put(" /* op: ");
            show.hex(what);
            show.put(" */");
        }
    }
    reserved(show, "resv", rule.u8(3).into());
    words(show, "resv2", rule, 4, 3);
    show.put("}");
}

/// How many threads the ring may have of each kind.
fn workers(show: &mut Show<'_>, address: u64, count: u64) {
    show.array::<4>(address, count, |show, most, index| {
        show.put("[");
        show.choice_in_tens(IO_WQ, index as u64, "IO_WQ_???");
        show.put("]=");
        show.number(most.u32(0).into());
    });
}

fn polling(show: &mut Show<'_>, given: Record<'_>) {
    show.field("busy_poll_to");
    show.hex(given.u32(0).into());
    show.field("prefer_busy_poll");
    show.hex(given.u8(4).into());
    show.field("opcode");
    show.choice(IO_URING_NAPI_OP, given.u8(5).into(), "IO_URING_NAPI_???");
    bytes(show, "pad", given, 6, 2);
    show.field("op_param");
    let value = given.u32(8).into();
    if given.u8(5) == 0 {
        show.choice(IO_URING_NAPI_TRACKING, value, "IO_URING_NAPI_TRACKING_???");
    } else {
        show.hex(value);
    }
    reserved(show, "resv", given.u32(12).into());
}

fn descriptors(show: &mut Show<'_>, address: u64, count: u64) {
    show.array::<4>(address, count, |show, fd, _| show.fd(fd.i32(0)));
}
/// A structure of 32 bytes whose size is an argument, and which may get longer.
fn sized(
    show: &mut Show<'_>,
    address: u64,
    size: u64,
    members: impl FnOnce(&mut Show<'_>, Record<'_>),
) {
    if size < 32 {
        return show.pointer(address);
    }
    show.record::<32>(address, |show, given| {
        members(show, given);
        show.more_bytes(address, 32, size);
    });
}
/// The descriptors or buffers, and the number that the program will hear when it can reuse each.
fn data_and_tags(
    show: &mut Show<'_>,
    given: Record<'_>,
    at: usize,
    count: u64,
    are_descriptors: bool,
) {
    show.field("data");
    if are_descriptors {
        descriptors(show, given.u64(at), count);
    } else {
        files::pieces(show, given.u64(at), count, None);
    }
    show.field("tags");
    show.array::<8>(given.u64(at + 8), count, |show, tag, _| {
        show.hex(tag.u64(0))
    });
}

fn number(show: &mut Show<'_>, name: &str, value: u32) {
    show.field(name);
    show.number(value.into());
}
/// A member that has no meaning yet, which is only worth a word if the caller sets it.
fn reserved(show: &mut Show<'_>, name: &str, value: u64) {
    if value != 0 {
        show.field(name);
        show.hex(value);
    }
}
fn several(show: &mut Show<'_>, name: &str, values: impl Iterator<Item = u64> + Clone) {
    if values.clone().all(|value| value == 0) {
        return;
    }
    show.field(name);
    show.put("[");
    for value in values {
        show.next();
        show.hex(value);
    }
    show.put("]");
}
fn bytes(show: &mut Show<'_>, name: &str, given: Record<'_>, at: usize, count: usize) {
    several(
        show,
        name,
        (0..count).map(|index| given.u8(at + index).into()),
    );
}
fn words(show: &mut Show<'_>, name: &str, given: Record<'_>, at: usize, count: usize) {
    several(
        show,
        name,
        (0..count).map(|index| given.u32(at + index * 4).into()),
    );
}
fn long_words(show: &mut Show<'_>, name: &str, given: Record<'_>, at: usize, count: usize) {
    several(
        show,
        name,
        (0..count).map(|index| given.u64(at + index * 8)),
    );
}
