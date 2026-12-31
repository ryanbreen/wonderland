//! Files, directories, descriptors, mounts, and memory maps.
use crate::fds::Task;
use crate::show::{Record, Show};
use bu_calls::*;

/// struct stat, whose first members differ between the processors: size, then the places of its members.
#[cfg(target_arch = "x86_64")]
const STAT: [usize; 9] = [144, 24, 16, 28, 32, 40, 48, 56, 64];
#[cfg(not(target_arch = "x86_64"))]
const STAT: [usize; 9] = [128, 16, 20, 24, 28, 32, 48, 56, 64];
const STAT_SIZE: usize = STAT[0];

/// Flags of open(2), whose lowest bits are one value.
pub fn open_flags(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    let write = |show: &mut Show<'_>| {
        show.put(["O_RDONLY", "O_WRONLY", "O_RDWR", "O_ACCMODE"][(value & 3) as usize]);
        let rest = show.add_flags(OPEN, value & !3, false);
        if rest != 0 {
            show.put("|");
            show.hex(rest);
        }
    };
    show.named(|show| show.hex(value), write);
}

/// The flags of openat(2), and the permissions if it can make a file.
pub fn open_mode(show: &mut Show<'_>) -> bool {
    let at = if cfg!(target_arch = "x86_64") && crate::names::name(show.number) == Some("open") { 1 } else { 2 };
    show.next();
    let flags = show.arguments[at];
    open_flags(show, flags);
    // O_CREAT, or the bit that __O_TMPFILE adds to O_DIRECTORY.
    if flags & (0x40 | 0x40_0000) != 0 {
        show.next();
        let mode = show.arguments[at + 1];
        permissions(show, mode);
    }
    true
}

/// What access(2) asks.
pub fn access(show: &mut Show<'_>, value: u64) {
    if value & 0xffff_ffff == 0 {
        return show.named(|show| show.put("0"), |show| show.put("F_OK"));
    }
    show.flags(ACCESS, value & 0xffff_ffff, "?_OK");
}

/// The permissions of a new file.
pub fn permissions(show: &mut Show<'_>, mode: u64) {
    show.octal(mode as u32 & 0xffff);
}

/// struct open_how.
pub fn open_how(show: &mut Show<'_>, address: u64) {
    let size = show.arguments[3];
    if size < 24 {
        return show.pointer(address);
    }
    show.record::<24>(address, |show, how| {
        show.field("flags");
        let flags = how.u64(0);
        open_flags(show, flags);
        if how.u64(8) != 0 || flags & (0x40 | 0x40_0000) != 0 {
            show.field("mode");
            show.octal(how.u64(8) as u32);
        }
        show.field("resolve");
        show.flags(RESOLVE, how.u64(16), "RESOLVE_???");
        show.more_bytes(address, 24, size);
    });
}

/// The type and the permissions of a new node, and the number of the device.
pub fn node(show: &mut Show<'_>) -> bool {
    let at = if crate::names::name(show.number) == Some("mknod") { 1 } else { 2 };
    show.next();
    let mode = show.arguments[at] as u32 & 0xffff;
    if mode & 0o170_000 == 0 {
        show.octal(mode);
    } else {
        show.file_mode(mode);
    }
    if matches!(mode & 0o170_000, 0o020_000 | 0o060_000) {
        show.next();
        let device = show.arguments[at + 1];
        show.device(device & 0xffff_ffff);
    }
    true
}

pub fn stat(show: &mut Show<'_>, address: u64) {
    show.filled::<STAT_SIZE>(address, |show, stat| {
        let [_, mode, links, uid, gid, rdev, size, block, blocks] = STAT;
        let short = show.short;
        if !short {
            show.field("st_dev");
            show.device(stat.u64(0));
            show.field("st_ino");
            show.number(stat.u64(8));
        }
        show.field("st_mode");
        show.file_mode(stat.u32(mode));
        if !short {
            show.field("st_nlink");
            show.number(u64::from(stat.u32(links)));
            show.field("st_uid");
            show.id(stat.u32(uid));
            show.field("st_gid");
            show.id(stat.u32(gid));
            show.field("st_blksize");
            show.number(u64::from(stat.u32(block)));
            show.field("st_blocks");
            show.number(stat.u64(blocks));
        }
        if matches!(stat.u32(mode) & 0o170_000, 0o020_000 | 0o060_000) {
            show.field("st_rdev");
            show.device(stat.u64(rdev));
        } else {
            show.field("st_size");
            show.number(stat.u64(size));
        }
        if short {
            return show.rest();
        }
        for (index, name) in ["st_atime", "st_mtime", "st_ctime"].into_iter().enumerate() {
            let at = blocks + 8 + index * 16;
            show.field(name);
            show.signed(stat.i64(at));
            show.when(stat.i64(at), stat.u64(at + 8));
            show.field(&format!("{name}_nsec"));
            show.number(stat.u64(at + 8));
        }
    });
}

pub fn statx(show: &mut Show<'_>, address: u64) {
    const ATTRIBUTES: Set = &[
        ("STATX_ATTR_COMPRESSED", 4),
        ("STATX_ATTR_IMMUTABLE", 0x10),
        ("STATX_ATTR_APPEND", 0x20),
        ("STATX_ATTR_NODUMP", 0x40),
        ("STATX_ATTR_ENCRYPTED", 0x800),
        ("STATX_ATTR_AUTOMOUNT", 0x1000),
        ("STATX_ATTR_MOUNT_ROOT", 0x2000),
        ("STATX_ATTR_VERITY", 0x10_0000),
        ("STATX_ATTR_DAX", 0x20_0000),
        ("STATX_ATTR_WRITE_ATOMIC", 0x40_0000),
    ];
    // STATX_TYPE | STATX_MODE, and so on: statx(2).
    const MODE: u32 = 3;
    const BASIC: u32 = 0x7ff;
    show.filled::<256>(address, |show, stat| {
        let mask = stat.u32(0);
        let short = show.short;
        show.field("stx_mask");
        if mask & BASIC == BASIC {
            let write = |show: &mut Show<'_>| {
                show.put(if mask & 0xfff == 0xfff { "STATX_ALL" } else { "STATX_BASIC_STATS" });
                let rest = u64::from(mask & !(if mask & 0xfff == 0xfff { 0xfff } else { BASIC }));
                show.add_all_flags(STATX, rest);
            };
            show.named(|show| show.hex(u64::from(mask)), write);
        } else {
            const PARTS: Set = &[
                ("STATX_TYPE", 1),
                ("STATX_MODE", 2),
                ("STATX_NLINK", 4),
                ("STATX_UID", 8),
                ("STATX_GID", 0x10),
                ("STATX_ATIME", 0x20),
                ("STATX_MTIME", 0x40),
                ("STATX_CTIME", 0x80),
                ("STATX_INO", 0x100),
                ("STATX_SIZE", 0x200),
                ("STATX_BLOCKS", 0x400),
                ("STATX_BTIME", 0x800),
                ("STATX_MNT_ID", 0x1000),
                ("STATX_DIOALIGN", 0x2000),
                ("STATX_MNT_ID_UNIQUE", 0x4000),
                ("STATX_SUBVOL", 0x8000),
                ("STATX_WRITE_ATOMIC", 0x1_0000),
            ];
            show.flags(PARTS, u64::from(mask), "STATX_???");
        }
        if !short {
            show.field("stx_blksize");
            show.number(u64::from(stat.u32(4)));
        }
        show.field("stx_attributes");
        show.flags(ATTRIBUTES, stat.u64(8), "STATX_ATTR_???");
        // The kernel says in the mask what else it filled in.
        if !short && mask & 4 != 0 {
            show.field("stx_nlink");
            show.number(u64::from(stat.u32(16)));
        }
        for (name, bit, at) in [("stx_uid", 8, 20), ("stx_gid", 0x10, 24)] {
            if !short && mask & bit != 0 {
                show.field(name);
                show.id(stat.u32(at));
            }
        }
        if mask & MODE != 0 {
            show.field("stx_mode");
            show.file_mode(u32::from(stat.u16(28)));
        }
        if !short && mask & 0x100 != 0 {
            show.field("stx_ino");
            show.number(stat.u64(32));
        }
        if mask & 0x200 != 0 {
            show.field("stx_size");
            show.number(stat.u64(40));
        }
        if short {
            return show.rest();
        }
        if mask & 0x400 != 0 {
            show.field("stx_blocks");
            show.number(stat.u64(48));
        }
        show.field("stx_attributes_mask");
        show.flags(ATTRIBUTES, stat.u64(56), "STATX_ATTR_???");
        let times = [("stx_atime", 0x20, 64), ("stx_btime", 0x800, 80), ("stx_ctime", 0x80, 96), ("stx_mtime", 0x40, 112)];
        for (name, bit, at) in times {
            if mask & bit != 0 {
                show.field(name);
                show.put("{");
                show.field("tv_sec");
                show.signed(stat.i64(at));
                show.field("tv_nsec");
                show.number(u64::from(stat.u32(at + 8)));
                show.put("}");
                show.when(stat.i64(at), u64::from(stat.u32(at + 8)));
            }
        }
        for (name, at) in [("stx_rdev", 128), ("stx_dev", 136)] {
            for (part, at) in [("major", at), ("minor", at + 4)] {
                show.field(&format!("{name}_{part}"));
                show.number(u64::from(stat.u32(at)));
            }
        }
        if mask & 0x5000 != 0 {
            show.field("stx_mnt_id");
            show.hex(stat.u64(144));
        }
        if mask & 0x2000 != 0 {
            show.field("stx_dio_mem_align");
            show.number(u64::from(stat.u32(152)));
            show.field("stx_dio_offset_align");
            show.number(u64::from(stat.u32(156)));
        }
        if mask & 0x8000 != 0 {
            show.field("stx_subvol");
            show.hex(stat.u64(160));
        }
    });
}

pub fn statfs(show: &mut Show<'_>, address: u64) {
    show.filled::<120>(address, |show, stat| {
        show.field("f_type");
        show.choice_plain(FS_MAGIC, stat.u64(0));
        for (index, name) in ["f_bsize", "f_blocks", "f_bfree", "f_bavail", "f_files", "f_ffree"].iter().enumerate() {
            show.field(name);
            show.number(stat.u64(8 + index * 8));
        }
        show.field("f_fsid");
        show.put("{val=[");
        show.hex(u64::from(stat.u32(56)));
        show.put(", ");
        show.hex(u64::from(stat.u32(60)));
        show.put("]}");
        show.field("f_namelen");
        show.number(stat.u64(64));
        show.field("f_frsize");
        show.number(stat.u64(72));
        if stat.u64(80) != 0 {
            show.field("f_flags");
            show.flags(ST_FLAGS, stat.u64(80), "ST_???");
        }
    });
}

/// The flags of preadv2(2) and pwritev2(2), which come after the two halves of the offset.
pub fn write_flags(show: &mut Show<'_>, _: u64) {
    show.flags(RWF, show.arguments[5] & 0xffff_ffff, "RWF_???");
}

/// The entries of a directory: struct linux_dirent64.
pub fn entries64(show: &mut Show<'_>, address: u64) {
    entries(show, address, true);
}
/// struct linux_dirent, whose type stands in the last byte.
#[cfg(target_arch = "x86_64")]
pub fn entries32(show: &mut Show<'_>, address: u64) {
    entries(show, address, false);
}
fn entries(show: &mut Show<'_>, address: u64, wide: bool) {
    if show.failed() || !show.follow {
        return show.pointer(address);
    }
    // What the kernel wrote, which is no more than it was asked for.
    let length = show.result().clamp(0, (show.arguments[2] & 0xffff_ffff) as i64).min(1 << 20) as usize;
    let mut bytes = vec![0; length];
    let is_read = address != 0 && show.follow && show.read(address, &mut bytes) == length;
    let short = show.short || !is_read;
    if short {
        show.pointer(address);
    } else {
        show.put("[");
    }
    let mut count = 0;
    let mut at = 0;
    while is_read && at + 19 <= length {
        let entry = Record(&bytes[at..]);
        let size = usize::from(entry.u16(16));
        if size < 19 {
            break;
        }
        count += 1;
        if !short {
            show.next();
            show.put("{");
            show.field("d_ino");
            show.number(entry.u64(0));
            show.field("d_off");
            show.signed(entry.i64(8));
            show.field("d_reclen");
            show.number(size as u64);
            let kind = entry.u8(if wide { 18 } else { size - 1 });
            let name = entry.bytes(if wide { 19 } else { 18 }, size - 19);
            let name = &name[..name.iter().position(|&byte| byte == 0).unwrap_or(name.len())];
            if wide {
                show.field("d_type");
                show.choice(DT, u64::from(kind), "DT_???");
            }
            show.field("d_name");
            show.quoted(name);
            if !wide {
                show.field("d_type");
                show.choice(DT, u64::from(kind), "DT_???");
            }
            show.put("}");
        }
        at += size;
    }
    if short {
        show.write(format_args!(" /* {count} entries */"));
    } else {
        show.put("]");
    }
}

/// An array of struct iovec. `length` is how much of what the pieces point to is worth showing, and None that
/// only their addresses are.
pub fn pieces(show: &mut Show<'_>, address: u64, count: u64, length: Option<u64>) {
    let mut left = length;
    show.array::<16>(address, count, |show, piece, _| {
        show.put("{");
        show.field("iov_base");
        let (base, size) = (piece.u64(0), piece.u64(8));
        match &mut left {
            None => show.pointer(base),
            Some(left) => {
                let there = size.min(*left);
                // Without a limit the lengths can add up to more than there is a number for.
                if *left != u64::MAX {
                    *left -= there;
                }
                show.buffer(base, there);
            }
        }
        show.field("iov_len");
        show.number(size);
        show.put("}");
    });
}
/// What a call is about to write.
pub fn pieces_out(show: &mut Show<'_>, address: u64) {
    let count = show.arguments[2];
    pieces(show, address, count, Some(u64::MAX));
}
/// What a call has read.
pub fn pieces_in(show: &mut Show<'_>, address: u64) {
    let length = (!show.failed()).then(|| show.result() as u64);
    let count = show.arguments[2];
    pieces(show, address, count, length);
}
/// The pieces in the memory of another process, and those of the caller of process_vm_writev(2).
pub fn pieces_plain(show: &mut Show<'_>, address: u64) {
    let is_count = show.arguments.iter().position(|&argument| argument == address).unwrap_or(1);
    let count = show.arguments[(is_count + 1).min(5)];
    pieces(show, address, count, None);
}

/// An array of descriptors, such as that of pipe(2).
pub fn two_descriptors(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.array::<4>(address, 2, |show, fd, _| show.fd(fd.i32(0)));
}

/// A place in a file that the call moves on: `[5]`, or `[5] => [105]` for sendfile(2).
pub fn offset(show: &mut Show<'_>, address: u64) {
    show.pointed::<8>(address, |show, offset| show.signed(offset.i64(0)));
}
pub fn sent_from(show: &mut Show<'_>) -> bool {
    let address = show.arguments[2];
    if show.outcome.is_none() {
        show.next();
        offset(show, address);
        if address != 0 {
            return false;
        }
    } else if address != 0 && !show.failed() && show.result() != 0 {
        show.put(" => ");
        offset(show, address);
    }
    show.next();
    let count = show.arguments[3];
    show.number(count);
    true
}

/// Numbers of the kernel's own time beside the calendar's.
pub fn change_times(show: &mut Show<'_>, address: u64) {
    if address == 0 || !show.follow {
        return show.pointer(address);
    }
    show.array::<16>(address, 2, |show, time, _| {
        // utimensat(2): UTIME_NOW and UTIME_OMIT.
        match time.i64(8) {
            0x3fff_ffff => show.named(|show| show.time_alone(time, "tv_nsec"), |show| show.put("UTIME_NOW")),
            0x3fff_fffe => show.named(|show| show.time_alone(time, "tv_nsec"), |show| show.put("UTIME_OMIT")),
            nanoseconds => {
                show.time_alone(time, "tv_nsec");
                show.when(time.i64(0), nanoseconds as u64);
            }
        }
    });
}

/// The command and the argument of fcntl(2).
pub fn control(show: &mut Show<'_>) -> bool {
    let command = show.arguments[1] & 0xffff_ffff;
    let argument = show.arguments[2];
    if show.outcome.is_none() {
        show.next();
        show.choice32(FCNTL, command, "F_???");
    }
    let name = FCNTL.iter().find(|known| known.1 == command).map_or("", |known| known.0);
    match name {
        "F_GETFD" | "F_GETFL" | "F_GETOWN" | "F_GETSIG" | "F_GETLEASE" | "F_GETPIPE_SZ" | "F_GET_SEALS" => {
            if show.outcome.is_none() {
                return false;
            }
            if show.failed() {
                return true;
            }
            let result = show.result() as u64;
            match name {
                "F_GETFD" if result != 0 => show.noted_flags("flags ", FD_FLAGS, result),
                "F_GETFL" => {
                    let note = show.aside(|show| show.with_names(|show| open_flags(show, result)));
                    show.hex_result = true;
                    show.say(" (flags ");
                    show.note.extend(note);
                    show.say(")");
                }
                "F_GETSIG" if result != 0 => {
                    let note = show.aside(|show| show.with_names(|show| show.signal(result)));
                    show.say(" (");
                    show.note.extend(note);
                    show.say(")");
                }
                "F_GETLEASE" => show.noted_choice(LOCK_TYPE, result),
                "F_GET_SEALS" if result != 0 => show.noted_flags("seals ", SEAL, result),
                "F_GETOWN" => {}
                _ => {}
            }
            return true;
        }
        "F_GETLK" | "F_OFD_GETLK" | "F_GETOWN_EX" | "F_GET_RW_HINT" | "F_GET_FILE_RW_HINT" if show.outcome.is_none() => {
            show.next();
            return false;
        }
        _ if show.outcome.is_none() => show.next(),
        _ => {}
    }
    let lock = |show: &mut Show<'_>, whose: bool| {
        show.record::<32>(argument, |show, lock| {
            show.field("l_type");
            show.choice(LOCK_TYPE, u64::from(lock.u16(0)), "F_???");
            show.field("l_whence");
            show.choice(SEEK, u64::from(lock.u16(2)), "SEEK_???");
            show.field("l_start");
            show.signed(lock.i64(8));
            show.field("l_len");
            show.signed(lock.i64(16));
            if whose {
                show.field("l_pid");
                show.pid(lock.i32(24));
            }
        });
    };
    match name {
        "F_SETFD" => show.flags(FD_FLAGS, argument & 0xffff_ffff, "FD_???"),
        "F_SETFL" => open_flags(show, argument),
        "F_SETOWN" => show.process_or_group(argument as i32),
        "F_SETSIG" => show.signal(argument),
        "F_DUPFD" | "F_DUPFD_CLOEXEC" => {
            show.number(argument & 0xffff_ffff);
            show.is_descriptor = true;
        }
        "F_DUPFD_QUERY" | "F_SETPIPE_SZ" => show.number(argument & 0xffff_ffff),
        "F_SETLEASE" => show.choice32(LOCK_TYPE, argument, "F_???"),
        "F_NOTIFY" => show.flags(NOTIFY, argument & 0xffff_ffff, "DN_???"),
        "F_ADD_SEALS" => show.flags(SEAL, argument & 0xffff_ffff, "F_SEAL_???"),
        "F_SETLK" | "F_SETLKW" | "F_OFD_SETLK" | "F_OFD_SETLKW" => lock(show, false),
        "F_GETLK" | "F_OFD_GETLK" if !show.failed() => lock(show, true),
        "F_SETOWN_EX" | "F_GETOWN_EX" if !show.failed() => show.record::<8>(argument, |show, owner| {
            show.field("type");
            show.choice(OWNER, u64::from(owner.u32(0)), "F_OWNER_???");
            show.field("pid");
            let kind = match owner.u32(0) {
                0 => Task::Thread,
                2 => Task::Group,
                _ => Task::Process,
            };
            show.task(kind, owner.i32(4));
        }),
        "F_SET_RW_HINT" | "F_SET_FILE_RW_HINT" | "F_GET_RW_HINT" | "F_GET_FILE_RW_HINT" if !show.failed() => {
            show.pointed::<8>(argument, |show, hint| show.choice(RWH, hint.u64(0), "RWH_WRITE_LIFE_???"));
        }
        _ => show.hex(argument),
    }
    true
}

/// The flags of mount(2). An old kernel wanted a mark in the upper half of them.
pub fn mount_flags(show: &mut Show<'_>, value: u64) {
    let (mark, flags) = if value & 0xffff_0000 == 0xc0ed_0000 { (true, value & 0xffff) } else { (false, value) };
    if !mark {
        return show.flags(MS, flags, "MS_???");
    }
    show.choice(&[("MS_MGC_VAL", 0xc0ed_0000)], 0xc0ed_0000, "");
    show.more_flags(MS, flags);
}
/// What is mounted, the place, the type, the flags, and the options.
pub fn mount(show: &mut Show<'_>) -> bool {
    let [source, _, kind, flags, options, _] = show.arguments;
    // For these the kernel ignores the type and the options: mount(2).
    let ignored = flags & (0x1000 | 0x2000 | 0xe_0000 | 0x10_0000) != 0 && flags & 0xffff_0000 != 0xc0ed_0000;
    show.path(source);
    show.next();
    let place = show.arguments[1];
    show.path(place);
    show.next();
    if ignored || flags & 0x20 != 0 {
        show.pointer(kind);
    } else {
        show.string(kind);
    }
    show.next();
    mount_flags(show, flags);
    show.next();
    if ignored {
        show.pointer(options);
    } else {
        show.string(options);
    }
    true
}

/// struct mount_attr.
pub fn mount_attributes(show: &mut Show<'_>, address: u64) {
    let size = show.arguments[4];
    if size < 32 {
        return show.pointer(address);
    }
    show.record::<32>(address, |show, attributes| {
        for (name, at) in [("attr_set", 0), ("attr_clr", 8)] {
            show.field(name);
            show.flags(MOUNT_ATTR, attributes.u64(at), "MOUNT_ATTR_???");
        }
        show.field("propagation");
        show.flags(MS, attributes.u64(16), "MS_???");
        show.field("userns_fd");
        show.fd(attributes.u64(24) as i32);
        show.more_bytes(address, 32, size);
    });
}
/// The attributes of fsmount(2), whose access time is one value.
pub fn mount_attribute_flags(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    let time = match value & 0x70 {
        0x10 => "MOUNT_ATTR_NOATIME",
        0x20 => "MOUNT_ATTR_STRICTATIME",
        0 => return show.flags(MOUNT_ATTR, value, "MOUNT_ATTR_???"),
        _ => return show.flags(MOUNT_ATTR, value, "MOUNT_ATTR_???"),
    };
    show.named(
        |show| show.hex(value),
        |show| {
            // The flags below the access time come before it, and the ones above it after.
            let start = show.text.len();
            show.add_flags(MOUNT_ATTR, value & 0xf, true);
            if show.text.len() != start {
                show.put("|");
            }
            show.put(time);
            show.add_all_flags(MOUNT_ATTR, value & !0x7f);
        },
    );
}

/// The command and what it sets, of fsconfig(2).
pub fn configure(show: &mut Show<'_>) -> bool {
    let [_, command, key, value, number, _] = show.arguments;
    show.next();
    show.choice32(FSCONFIG, command, "FSCONFIG_???");
    show.next();
    match command as u32 {
        // FSCONFIG_SET_FLAG, _STRING, _BINARY, _PATH, _PATH_EMPTY, and _FD.
        0..=5 => show.string(key),
        _ => show.pointer(key),
    }
    show.next();
    match command as u32 {
        1 => show.string(value),
        2 => show.data_in_hex(value, number & 0xffff_ffff),
        3 | 4 => show.path(value),
        _ => show.pointer(value),
    }
    show.next();
    match command as u32 {
        3 | 4 => show.directory(number as i32),
        5 => show.fd(number as i32),
        _ => show.signed(i64::from(number as i32)),
    }
    true
}

/// struct file_handle, whose size the caller gives.
pub fn handle_in(show: &mut Show<'_>, address: u64) {
    handle(show, address);
}
pub fn handle_out(show: &mut Show<'_>, address: u64) {
    // EOVERFLOW says that more room is needed.
    if show.failed() && show.error() != 75 {
        show.record::<4>(address, |show, handle| {
            show.field("handle_bytes");
            show.number(u64::from(handle.u32(0)));
        });
        return;
    }
    handle(show, address);
}
fn handle(show: &mut Show<'_>, address: u64) {
    show.record::<8>(address, |show, handle| {
        show.field("handle_bytes");
        show.number(u64::from(handle.u32(0)));
        if show.failed() {
            return;
        }
        show.field("handle_type");
        show.signed(i64::from(handle.i32(4)));
        show.field("f_handle");
        // MAX_HANDLE_SZ.
        let mut bytes = vec![0; handle.u32(0).min(128) as usize];
        if show.read(address.wrapping_add(8), &mut bytes) == bytes.len() {
            show.all_in_hex(&bytes);
        } else {
            show.pointer(address.wrapping_add(8));
        }
    });
}
pub fn mount_id(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    show.pointed::<4>(address, |show, id| show.signed(i64::from(id.i32(0))));
}

/// The value of an extended attribute. The zero after a text goes without saying, except where -x shows the bytes.
fn attribute(show: &mut Show<'_>, address: u64, size: u64) {
    // XATTR_SIZE_MAX. No call takes more.
    if size > 65536 {
        return show.pointer(address);
    }
    let ends = size.checked_sub(1).filter(|_| address != 0).map(|last| address.wrapping_add(last));
    let has_zero = ends.and_then(|last| show.get::<1>(last)).is_some_and(|last| last == [0]);
    show.data(address, size - u64::from(has_zero && !show.config.hex.is_for_strings()));
}
/// The value that a call sets or got.
pub fn attribute_in(show: &mut Show<'_>) -> bool {
    show.next();
    let [_, _, value, size, flags, _] = show.arguments;
    attribute(show, value, size);
    show.next();
    show.number(size);
    show.next();
    show.flags(XATTR, flags & 0xffff_ffff, "XATTR_???");
    true
}
pub fn attribute_out(show: &mut Show<'_>, address: u64) {
    // With no room the call only tells the size.
    if show.failed() || show.arguments[3] == 0 && show.result() != 0 {
        return show.pointer(address);
    }
    let length = show.result() as u64;
    attribute(show, address, length);
}
pub fn attribute_names(show: &mut Show<'_>, address: u64) {
    let names_at = if crate::names::name(show.number) == Some("listxattrat") { 4 } else { 2 };
    if show.failed() || show.arguments[names_at] == 0 && show.result() != 0 {
        return show.pointer(address);
    }
    let length = show.result() as u64;
    show.data(address, length);
}
/// struct xattr_args.
pub fn attribute_arguments(show: &mut Show<'_>, address: u64) {
    if show.arguments[5] < 16 || show.failed() {
        return show.pointer(address);
    }
    show.record::<16>(address, |show, part| {
        show.field("value");
        let size = u64::from(part.u32(8));
        attribute(show, part.u64(0), size);
        show.field("size");
        show.number(size);
        show.field("flags");
        show.flags(XATTR, u64::from(part.u32(12)), "XATTR_???");
    });
}

/// The type of a map, its flags, and the size of its pages.
pub fn map_flags(show: &mut Show<'_>, value: u64) {
    show.kinds(value & 0xffff_ffff, |show, value| {
        // MAP_FILE is what remains of an old flag, and is what a map without a type is shown as.
        match value & 0xf {
            0 => show.put("MAP_FILE"),
            1 => show.put("MAP_SHARED"),
            2 => show.put("MAP_PRIVATE"),
            3 => show.put("MAP_SHARED_VALIDATE"),
            8 => show.put("MAP_DROPPABLE"),
            kind => show.write(format_args!("{kind:#x} /* MAP_??? */")),
        }
        page_size(show, value & !0xf, MAP, "MAP_HUGE_SHIFT");
    });
}
/// Flags, of which the six highest bits are the power of two of the size of huge pages.
fn page_size(show: &mut Show<'_>, value: u64, set: Set, name: &str) {
    const SHIFT: u32 = 26;
    let size = value >> SHIFT & 0x3f;
    show.add_all_flags(set, value & !(0x3f << SHIFT));
    if size != 0 {
        show.write(format_args!("|{size}<<{name}"));
    }
}
pub fn map(show: &mut Show<'_>) -> bool {
    show.next();
    let [_, _, _, flags, fd, offset] = show.arguments;
    map_flags(show, flags);
    show.next();
    show.fd(fd as i32);
    show.next();
    show.hex(offset);
    true
}
pub fn memory_file_flags(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    if value >> 26 == 0 {
        return show.flags(MFD, value, "MFD_???");
    }
    show.kinds(value, |show, value| {
        let rest = show.add_flags(MFD, value & 0x3ff_ffff, true);
        if rest != 0 {
            show.write(format_args!("|{rest:#x}"));
        }
        if !matches!(show.text.last(), Some(b'(' | b' ')) {
            show.put("|");
        }
        show.write(format_args!("{}<<MFD_HUGE_SHIFT", value >> 26));
    });
}
/// The new size, the flags, and the new address of mremap(2) if there is one.
pub fn remap(show: &mut Show<'_>) -> bool {
    let [.., flags, address, _] = show.arguments;
    show.next();
    show.flags(MREMAP, flags, "MREMAP_???");
    // MREMAP_FIXED and MREMAP_DONTUNMAP.
    if flags & 6 != 0 {
        show.next();
        show.pointer(address);
    }
    true
}

/// Which pages are in memory.
pub fn resident(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let pages = show.arguments[1].div_ceil(4096);
    show.array::<1>(address, pages, |show, page, _| show.number(u64::from(page.u8(0) & 1)));
}
pub fn cache_range(show: &mut Show<'_>, address: u64) {
    show.record::<16>(address, |show, range| {
        show.field("off");
        show.number(range.u64(0));
        show.field("len");
        show.number(range.u64(8));
    });
}
pub fn cache_numbers(show: &mut Show<'_>, address: u64) {
    show.filled::<40>(address, |show, numbers| {
        for (index, name) in ["cache", "dirty", "writeback", "evicted", "recently_evicted"].iter().enumerate() {
            show.field(&format!("nr_{name}"));
            show.number(numbers.u64(index * 8));
        }
    });
}

/// What a move of the place in a file starts from.
pub fn whence(show: &mut Show<'_>, value: u64) {
    show.choice32(SEEK, value, "SEEK_???");
}
pub fn swap_flags(show: &mut Show<'_>, value: u64) {
    let value = value & 0xffff_ffff;
    // The lowest 15 bits are the priority.
    if value & !0x7fff == 0 {
        return show.number(value);
    }
    show.flags(SWAP, value & !0x7fff, "SWAP_FLAG_???");
    if value & 0x8000 != 0 {
        show.write(format_args!("|{}", value & 0x7fff));
    }
}
/// What fanotify_init(2) takes first: a class, which is one value, and flags.
pub fn notify_flags(show: &mut Show<'_>, value: u64) {
    show.kinds(value & 0xffff_ffff, |show, value| {
        match value & 0xc {
            0 => show.put("FAN_CLASS_NOTIF"),
            4 => show.put("FAN_CLASS_CONTENT"),
            8 => show.put("FAN_CLASS_PRE_CONTENT"),
            class => show.write(format_args!("{class:#x} /* FAN_CLASS_??? */")),
        }
        show.add_all_flags(FAN_INIT, value & !0xc);
    });
}

/// The attributes that statmount(2) and listmount(2) ask for.
pub fn mount_request(show: &mut Show<'_>, address: u64) {
    show.record::<24>(address, |show, request| {
        const PARTS: Set = &[
            ("STATMOUNT_SB_BASIC", 1),
            ("STATMOUNT_MNT_BASIC", 2),
            ("STATMOUNT_PROPAGATE_FROM", 4),
            ("STATMOUNT_MNT_ROOT", 8),
            ("STATMOUNT_MNT_POINT", 0x10),
            ("STATMOUNT_FS_TYPE", 0x20),
            ("STATMOUNT_MNT_NS_ID", 0x40),
            ("STATMOUNT_MNT_OPTS", 0x80),
        ];
        let is_list = crate::names::name(show.number) == Some("listmount");
        show.field("size");
        show.number(u64::from(request.u32(0)));
        show.field("mnt_id");
        if request.u64(8) == u64::MAX {
            show.named(|show| show.hex(u64::MAX), |show| show.put("LSMT_ROOT"));
        } else {
            show.hex(request.u64(8));
        }
        show.field("param");
        if is_list {
            show.hex(request.u64(16));
        } else {
            show.flags(PARTS, request.u64(16), "STATMOUNT_???");
        }
    });
}
pub fn mount_list(show: &mut Show<'_>, address: u64) {
    if show.failed() {
        return show.pointer(address);
    }
    let count = show.result().max(0) as u64;
    show.array::<8>(address, count, |show, id, _| show.hex(id.u64(0)));
}

/// What landlock_create_ruleset(2) handles.
pub fn rule_set(show: &mut Show<'_>, address: u64) {
    let size = show.arguments[1];
    // With LANDLOCK_CREATE_RULESET_VERSION the call only tells a number.
    show.is_descriptor = show.arguments[2] == 0;
    if size < 8 {
        return show.pointer(address);
    }
    show.record::<8>(address, |show, rules| {
        show.field("handled_access_fs");
        show.flags(LANDLOCK_FS, rules.u64(0), "LANDLOCK_ACCESS_FS_???");
        if size >= 16 {
            if let Some(net) = show.get_u64(address.wrapping_add(8)) {
                show.field("handled_access_net");
                show.flags(LANDLOCK_NET, net, "LANDLOCK_ACCESS_NET_???");
            }
            show.more_bytes(address, 16, size);
        }
    });
}
pub fn rule(show: &mut Show<'_>) -> bool {
    show.next();
    let [_, kind, address, flags, ..] = show.arguments;
    show.choice32(LANDLOCK_RULE, kind, "LANDLOCK_RULE_???");
    show.next();
    match kind as u32 {
        1 => show.record::<12>(address, |show, rule| {
            show.field("allowed_access");
            show.flags(LANDLOCK_FS, rule.u64(0), "LANDLOCK_ACCESS_FS_???");
            show.field("parent_fd");
            show.fd(rule.i32(8));
        }),
        2 => show.record::<16>(address, |show, rule| {
            show.field("allowed_access");
            show.flags(LANDLOCK_NET, rule.u64(0), "LANDLOCK_ACCESS_NET_???");
            show.field("port");
            show.number(rule.u64(8));
        }),
        _ => show.pointer(address),
    }
    show.next();
    show.hex(flags & 0xffff_ffff);
    true
}

/// The command of quotactl(2), which has a type in its lowest byte.
fn quota_command(show: &mut Show<'_>, value: u64) {
    const COMMANDS: Set = &[
        ("Q_SYNC", 0x80_0001),
        ("Q_QUOTAON", 0x80_0002),
        ("Q_QUOTAOFF", 0x80_0003),
        ("Q_GETFMT", 0x80_0004),
        ("Q_GETINFO", 0x80_0005),
        ("Q_SETINFO", 0x80_0006),
        ("Q_GETQUOTA", 0x80_0007),
        ("Q_SETQUOTA", 0x80_0008),
        ("Q_GETNEXTQUOTA", 0x80_0009),
        ("Q_XQUOTAON", 0x5801),
        ("Q_XQUOTAOFF", 0x5802),
        ("Q_XGETQUOTA", 0x5803),
        ("Q_XSETQLIM", 0x5804),
        ("Q_XGETQSTAT", 0x5805),
        ("Q_XQUOTARM", 0x5806),
        ("Q_XQUOTASYNC", 0x5807),
        ("Q_XGETQSTATV", 0x5808),
        ("Q_XGETNEXTQUOTA", 0x5809),
    ];
    const KINDS: Set = &[("USRQUOTA", 0), ("GRPQUOTA", 1), ("PRJQUOTA", 2)];
    show.named(
        |show| show.number(value & 0xffff_ffff),
        |show| {
            show.put("QCMD(");
            show.choice(COMMANDS, value >> 8 & 0xff_ffff, "Q_???");
            show.put(", ");
            show.choice(KINDS, value & 0xff, "???QUOTA");
            show.put(")");
        },
    );
}
pub fn quota(show: &mut Show<'_>) -> bool {
    let is_open = crate::names::name(show.number) == Some("quotactl_fd");
    let [first, second, id, address, ..] = show.arguments;
    if is_open {
        show.fd(first as i32);
        show.next();
        quota_command(show, second);
    } else {
        quota_command(show, first);
        show.next();
        show.path(second);
    }
    show.next();
    show.signed(i64::from(id as i32));
    show.next();
    show.pointer(address);
    true
}
