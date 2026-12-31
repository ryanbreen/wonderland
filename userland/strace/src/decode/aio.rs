//! The operations of io_submit(2): struct iocb of linux/aio_abi.h.
use super::files;
use super::system::disk_priority;
use crate::show::{Record, Show};
use bu_calls::*;

const PREAD: u16 = 0;
const PWRITE: u16 = 1;
const POLL_ONE: u16 = 5;
const PREADV: u16 = 7;
const PWRITEV: u16 = 8;

/// An array of pointers to the operations.
pub fn operations(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[1] as i64;
    if count < 0 {
        return show.pointer(address);
    }
    show.array::<8>(address, count as u64, |show, place, _| {
        show.record::<64>(place.u64(0), |show, operation| {
            head(show, operation);
            body(show, operation);
        });
    });
}
/// The operation that io_cancel(2) looks for.
pub fn cancelled(show: &mut Show<'_>, address: u64) {
    show.record::<64>(address, head);
}

fn head(show: &mut Show<'_>, operation: Record<'_>) {
    show.field("aio_data");
    show.hex(operation.u64(0));
    if operation.u32(8) != 0 {
        show.field("aio_key");
        show.number(operation.u32(8).into());
    }
    if operation.u32(12) != 0 {
        show.field("aio_rw_flags");
        show.flags(RWF, operation.u32(12).into(), "RWF_???");
    }
    show.field("aio_lio_opcode");
    show.choice_in_tens(IOCB_CMD, operation.u16(16).into(), "IOCB_CMD_???");
    if operation.u16(18) != 0 {
        show.field("aio_reqprio");
        disk_priority(show, operation.u16(18).into());
    }
    show.field("aio_fildes");
    show.fd(operation.i32(20));
}

fn body(show: &mut Show<'_>, operation: Record<'_>) {
    let (kind, buffer, length) = (operation.u16(16), operation.u64(24), operation.u64(32));
    if !matches!(kind, PREAD | PWRITE | POLL_ONE | PREADV | PWRITEV) {
        return;
    }
    show.field("aio_buf");
    match kind {
        PREAD => show.pointer(buffer),
        PWRITE => show.data(buffer, length),
        PREADV => files::pieces(show, buffer, length, None),
        PWRITEV => files::pieces(show, buffer, length, Some(u64::MAX)),
        _ => return show.flags(POLL, buffer, "POLL???"),
    }
    if matches!(kind, PREAD | PWRITE) {
        show.field("aio_nbytes");
        show.number(length);
    }
    show.field("aio_offset");
    show.signed(operation.i64(40));
    let flags = operation.u32(56);
    if flags != 0 {
        show.field("aio_flags");
        show.flags(IOCB_FLAG, flags.into(), "IOCB_FLAG_???");
    }
    if flags & 1 != 0 {
        show.field("aio_resfd");
        show.fd(operation.i32(60));
    }
}
