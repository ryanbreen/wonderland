//! The commands of ioctl(2) that everyday programs give: terminals, files, block devices, and network interfaces.
//! Any other command is shown by its name, or by its parts, with its argument as a number.
use super::sockets::address_of;
use crate::fds::Task;
use crate::options::Names;
use crate::show::{Record, Show};
use bu_calls::*;

/// What the argument of a command is.
#[derive(Clone, Copy)]
enum Form {
    /// The command takes none.
    Nothing,
    Number,
    /// The number of a task that the thread knows, and one that the call returns.
    TaskId(Task),
    GivesTask(Task),
    Descriptor,
    /// One of these.
    Choice(Set, &'static str),
    /// A pointer to what the program gives.
    In(Value),
    /// A pointer to what the call fills in.
    Out(Value),
    Extents,
}

/// What a pointer points to.
#[derive(Clone, Copy)]
enum Value {
    Int,
    Short,
    Long,
    /// Two of them: where something starts, and its length.
    Range,
    Character,
    Flags(Set),
    Choice(Set, &'static str),
    Window,
    Terminal(usize),
    Interface(Request),
    Interfaces,
    CloneRange,
    Trim,
    Loop,
    Date,
}

/// The member of struct ifreq that a command is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Address(&'static str),
    Hardware,
    Flags,
    Number(&'static str),
    /// The number is given, and the name is asked for.
    Name,
    Map,
}

/// asm-generic/termios.h.
const LINES: Set = &[
    ("TIOCM_LE", 1),
    ("TIOCM_DTR", 2),
    ("TIOCM_RTS", 4),
    ("TIOCM_ST", 8),
    ("TIOCM_SR", 0x10),
    ("TIOCM_CTS", 0x20),
    ("TIOCM_CAR", 0x40),
    ("TIOCM_RNG", 0x80),
    ("TIOCM_DSR", 0x100),
    ("TIOCM_OUT1", 0x2000),
    ("TIOCM_OUT2", 0x4000),
    ("TIOCM_LOOP", 0x8000),
];
const FLUSH: Set = &[("TCIFLUSH", 0), ("TCOFLUSH", 1), ("TCIOFLUSH", 2)];
const FLOW: Set = &[("TCOOFF", 0), ("TCOON", 1), ("TCIOFF", 2), ("TCION", 3)];
/// linux/kd.h.
const KEYBOARDS: Set = &[("KB_84", 1), ("KB_101", 2), ("KB_OTHER", 3)];
/// linux/fs.h.
const FILE_FLAGS: Set = &[
    ("FS_SECRM_FL", 1),
    ("FS_UNRM_FL", 2),
    ("FS_COMPR_FL", 4),
    ("FS_SYNC_FL", 8),
    ("FS_IMMUTABLE_FL", 0x10),
    ("FS_APPEND_FL", 0x20),
    ("FS_NODUMP_FL", 0x40),
    ("FS_NOATIME_FL", 0x80),
    ("FS_DIRTY_FL", 0x100),
    ("FS_COMPRBLK_FL", 0x200),
    ("FS_NOCOMP_FL", 0x400),
    ("FS_ENCRYPT_FL", 0x800),
    ("FS_INDEX_FL", 0x1000),
    ("FS_IMAGIC_FL", 0x2000),
    ("FS_JOURNAL_DATA_FL", 0x4000),
    ("FS_NOTAIL_FL", 0x8000),
    ("FS_DIRSYNC_FL", 0x1_0000),
    ("FS_TOPDIR_FL", 0x2_0000),
    ("FS_HUGE_FILE_FL", 0x4_0000),
    ("FS_EXTENT_FL", 0x8_0000),
    ("FS_VERITY_FL", 0x10_0000),
    ("FS_EA_INODE_FL", 0x20_0000),
    ("FS_EOFBLOCKS_FL", 0x40_0000),
    ("FS_NOCOW_FL", 0x80_0000),
    ("FS_DAX_FL", 0x200_0000),
    ("FS_INLINE_DATA_FL", 0x1000_0000),
    ("FS_PROJINHERIT_FL", 0x2000_0000),
    ("FS_CASEFOLD_FL", 0x4000_0000),
    ("FS_RESERVED_FL", 0x8000_0000),
];

/// The sizes of struct termios and struct termios2 of the kernel, and of struct termio.
const TERMIOS: usize = 36;
const TERMIOS2: usize = 44;
const TERMIO: usize = 18;

fn form(name: &str) -> Option<Form> {
    use Form::*;
    use Value::*;
    Some(match name {
        "FIOCLEX" | "FIONCLEX" | "TIOCEXCL" | "TIOCNXCL" | "TIOCNOTTY" | "TIOCSBRK" | "TIOCCBRK" | "TIOCVHANGUP" | "TIOCCONS"
        | "BLKTRACESTART" | "BLKTRACESTOP" | "BLKTRACETEARDOWN" | "KDENABIO" | "KDDISABIO" | "KDMAPDISP" | "KDUNMAPDISP"
        | "PIO_FONTRESET" | "LOOP_SET_CAPACITY" | "RNDZAPENTCNT" | "RNDCLEARPOOL" | "RNDRESEEDCRNG" | "RTC_AIE_ON"
        | "RTC_AIE_OFF" | "RTC_UIE_ON" | "RTC_UIE_OFF" | "RTC_PIE_ON" | "RTC_PIE_OFF" | "RTC_WIE_ON" | "RTC_WIE_OFF"
        | "RTC_VL_CLR" | "BTRFS_IOC_SYNC" | "BTRFS_IOC_SCRUB_CANCEL" | "BTRFS_IOC_QUOTA_RESCAN_WAIT" | "NBD_DO_IT"
        | "NBD_CLEAR_SOCK" | "NBD_CLEAR_QUE" | "NBD_PRINT_DEBUG" | "NBD_DISCONNECT" | "WDIOC_KEEPALIVE" | "BLKFLSBUF" | "BLKRRPART" | "LOOP_CLR_FD" | "LOOP_CTL_GET_FREE" | "FITHAW" | "FIFREEZE" | "NS_GET_PARENT"
        | "NS_GET_USERNS" | "NS_GET_NSTYPE" => Nothing,
        "TCSBRK" | "TCSBRKP" | "TIOCSCTTY" | "LOOP_CTL_ADD" | "LOOP_CTL_REMOVE" | "KVM_CREATE_VM"
        | "KVM_CREATE_VCPU" => Number,
        "NS_GET_PID_FROM_PIDNS" => GivesTask(Task::Thread),
        "NS_GET_TGID_FROM_PIDNS" => GivesTask(Task::Process),
        "NS_GET_PID_IN_PIDNS" => TaskId(Task::Thread),
        "NS_GET_TGID_IN_PIDNS" => TaskId(Task::Process),
        "LOOP_SET_FD" | "LOOP_CHANGE_FD" | "FICLONE" => Descriptor,
        "TCFLSH" => Form::Choice(FLUSH, "TC???FLUSH"),
        "TCXONC" => Form::Choice(FLOW, "TC???"),
        "PERF_EVENT_IOC_ENABLE" | "PERF_EVENT_IOC_DISABLE" | "PERF_EVENT_IOC_RESET" => {
            Form::Choice(&[("0", 0), ("PERF_IOC_FLAG_GROUP", 1)], "PERF_IOC_FLAG_???")
        }
        "FIONBIO" | "FIOASYNC" | "TIOCSETD" | "TIOCSPTLCK" | "TIOCPKT" | "TIOCSSOFTCAR" | "BLKROSET" => In(Int),
        "FIOSETOWN" | "SIOCSPGRP" | "TIOCSPGRP" => In(Int),
        "FIOGETOWN" | "SIOCGPGRP" | "TIOCGPGRP" | "TIOCGSID" => Out(Int),
        "FIONREAD" | "TIOCOUTQ" | "TIOCGPTN" | "TIOCGETD" | "TIOCGDEV" | "TIOCGPKT" | "TIOCGPTLCK" | "TIOCGEXCL"
        | "SIOCATMARK" | "BLKROGET" | "BLKSSZGET" | "BLKPBSZGET" | "BLKIOMIN" | "BLKIOOPT" | "BLKALIGNOFF"
        | "TIOCGSOFTCAR" => Out(Int),
        "BLKSECTGET" | "BLKROTATIONAL" => Out(Short),
        "BLKGETSIZE" | "BLKGETSIZE64" | "PERF_EVENT_IOC_ID" => Out(Long),
        "BLKDISCARD" | "BLKSECDISCARD" | "BLKZEROOUT" => In(Range),
        "TIOCSTI" => In(Character),
        "TIOCMGET" => Out(Flags(LINES)),
        "TIOCMSET" | "TIOCMBIS" | "TIOCMBIC" => In(Flags(LINES)),
        "FS_IOC_GETFLAGS" => Out(Flags(FILE_FLAGS)),
        "FS_IOC_SETFLAGS" => In(Flags(FILE_FLAGS)),
        "KDGKBTYPE" => Out(Value::Choice(KEYBOARDS, "KB_???")),
        "TIOCGWINSZ" => Out(Window),
        "TIOCSWINSZ" => In(Window),
        "TCGETS" => Out(Terminal(TERMIOS)),
        "TCSETS" | "TCSETSW" | "TCSETSF" => In(Terminal(TERMIOS)),
        "TCGETS2" => Out(Terminal(TERMIOS2)),
        "TCSETS2" | "TCSETSW2" | "TCSETSF2" => In(Terminal(TERMIOS2)),
        "TCGETA" => Out(Terminal(TERMIO)),
        "TCSETA" | "TCSETAW" | "TCSETAF" => In(Terminal(TERMIO)),
        "FICLONERANGE" => In(CloneRange),
        "FITRIM" => In(Trim),
        "FS_IOC_FIEMAP" => Extents,
        "LOOP_SET_STATUS64" => In(Loop),
        "LOOP_GET_STATUS64" => Out(Loop),
        "RTC_RD_TIME" => Out(Date),
        "SIOCGIFCONF" => Out(Interfaces),
        _ => return interface_form(name),
    })
}
fn interface_form(name: &str) -> Option<Form> {
    let (is_set, what) = match name.strip_prefix("SIOCGIF") {
        Some(what) => (false, what),
        None => (true, name.strip_prefix("SIOCSIF")?),
    };
    let request = match what {
        "ADDR" => Request::Address("ifr_addr"),
        "DSTADDR" => Request::Address("ifr_dstaddr"),
        "BRDADDR" => Request::Address("ifr_broadaddr"),
        "NETMASK" => Request::Address("ifr_netmask"),
        "HWADDR" => Request::Hardware,
        "FLAGS" => Request::Flags,
        "METRIC" => Request::Number("ifr_metric"),
        "MTU" => Request::Number("ifr_mtu"),
        "INDEX" => Request::Number("ifr_ifindex"),
        "TXQLEN" => Request::Number("ifr_qlen"),
        "NAME" if !is_set => Request::Name,
        "MAP" => Request::Map,
        _ => return None,
    };
    Some(if is_set { Form::In(Value::Interface(request)) } else { Form::Out(Value::Interface(request)) })
}

/// The name of a command, with those that share its number.
fn command(show: &mut Show<'_>, number: u64) -> Option<Form> {
    let mut names: Vec<&str> = IOCTL.iter().filter(|known| known.1 == number).map(|known| known.0).collect();
    if !names.is_empty() {
        names.sort_unstable();
        show.named(|show| show.hex(number), |show| show.put(&names.join(" or ")));
        return names.into_iter().find_map(form);
    }
    if show.names == Names::Raw {
        show.hex(number);
        return None;
    }
    // asm-generic/ioctl.h: who reads, the size of the argument, the kind of device, and a number.
    show.put("_IOC(");
    show.put(["_IOC_NONE", "_IOC_WRITE", "_IOC_READ", "_IOC_READ|_IOC_WRITE"][(number >> 30 & 3) as usize]);
    for part in [number >> 8 & 0xff, number & 0xff, number >> 16 & 0x3fff] {
        show.next();
        show.hex(part);
    }
    show.put(")");
    None
}

pub fn control(show: &mut Show<'_>) -> bool {
    let [_, number, argument, ..] = show.arguments;
    let number = number & 0xffff_ffff;
    let begins = show.outcome.is_none();
    let form = if begins {
        show.next();
        let form = command(show, number);
        if matches!(form, Some(Form::Nothing)) {
            return true;
        }
        show.next();
        form
    } else {
        IOCTL.iter().filter(|known| known.1 == number).find_map(|known| form(known.0))
    };
    match form {
        None | Some(Form::Nothing) => show.hex(argument),
        Some(Form::Number) => show.signed(i64::from(argument as i32)),
        Some(Form::TaskId(kind)) => show.task(kind, argument as i32),
        Some(Form::GivesTask(kind)) => {
            if begins {
                show.signed(i64::from(argument as i32));
                return false;
            }
            show.result_task = Some(kind);
        }
        Some(Form::Descriptor) => show.fd(argument as i32),
        Some(Form::Choice(set, unknown)) => show.choice(set, argument, unknown),
        Some(Form::In(value)) => pointed(show, argument, value),
        Some(Form::Out(value)) => {
            if begins {
                return false;
            }
            if !show.failed() {
                pointed(show, argument, value);
            } else if let Value::Interface(request) = value {
                show.record::<IFREQ>(argument, |show, given| {
                    if request == Request::Name {
                        show.field("ifr_ifindex");
                        show.signed(i64::from(given.i32(16)));
                    } else {
                        show.field("ifr_name");
                        show.held(&given.bytes(0, 16));
                    }
                });
            } else {
                show.pointer(argument);
            }
        }
        Some(Form::Extents) => return extents(show, argument),
    }
    true
}

const IFREQ: usize = 40;

fn pointed(show: &mut Show<'_>, address: u64, value: Value) {
    match value {
        Value::Int => show.pointed::<4>(address, |show, value| show.signed(i64::from(value.i32(0)))),
        Value::Short => show.pointed::<2>(address, |show, value| show.number(u64::from(value.u16(0)))),
        Value::Long => show.pointed::<8>(address, |show, value| show.number(value.u64(0))),
        Value::Range => show.array::<8>(address, 2, |show, value, _| show.number(value.u64(0))),
        Value::Character => show.data(address, 1),
        Value::Flags(set) => show.pointed::<4>(address, |show, value| show.flags(set, u64::from(value.u32(0)), "???")),
        Value::Choice(set, unknown) => {
            show.pointed::<4>(address, |show, value| show.choice(set, u64::from(value.u32(0)), unknown));
        }
        Value::Window => show.record::<8>(address, |show, window| {
            for (index, name) in ["ws_row", "ws_col", "ws_xpixel", "ws_ypixel"].iter().enumerate() {
                show.field(name);
                show.number(u64::from(window.u16(index * 2)));
            }
        }),
        Value::Terminal(TERMIO) => show.record::<TERMIO>(address, |show, state| {
            let flags = [0, 2, 4, 6].map(|at| state.u16(at).into());
            terminal(show, flags, state.u8(8), &state.bytes(9, 8), None);
        }),
        Value::Terminal(size) => {
            let mut bytes = [0; TERMIOS2];
            if !show.follow || address == 0 || show.read(address, &mut bytes[..size]) < size {
                return show.pointer(address);
            }
            let state = Record(&bytes);
            show.put("{");
            let flags = [0, 4, 8, 12].map(|at| state.u32(at).into());
            let speeds = (size == TERMIOS2).then(|| (state.u32(36), state.u32(40)));
            terminal(show, flags, state.u8(16), &state.bytes(17, 19), speeds);
            show.put("}");
        }
        Value::Interface(request) => show.record::<IFREQ>(address, |show, value| interface_request(show, value, request)),
        Value::Interfaces => interfaces(show, address),
        Value::CloneRange => show.record::<32>(address, |show, range| {
            show.field("src_fd");
            show.fd(range.i64(0) as i32);
            for (name, at) in [("src_offset", 8), ("src_length", 16), ("dest_offset", 24)] {
                show.field(name);
                show.number(range.u64(at));
            }
        }),
        Value::Trim => show.record::<24>(address, |show, range| {
            for (name, at) in [("start", 0), ("len", 8), ("minlen", 16)] {
                show.field(name);
                show.number(range.u64(at));
            }
        }),
        Value::Loop => show.record::<232>(address, |show, state| {
            const FLAGS: Set =
                &[("LO_FLAGS_READ_ONLY", 1), ("LO_FLAGS_AUTOCLEAR", 4), ("LO_FLAGS_PARTSCAN", 8), ("LO_FLAGS_DIRECT_IO", 16)];
            let short = show.short;
            if !short {
                show.field("lo_device");
                show.device(state.u64(0));
                show.field("lo_inode");
                show.number(state.u64(8));
                show.field("lo_rdevice");
                show.device(state.u64(16));
            }
            show.field("lo_offset");
            show.hex(state.u64(24));
            if !short {
                show.field("lo_sizelimit");
                show.number(state.u64(32));
            }
            show.field("lo_number");
            show.number(u64::from(state.u32(40)));
            if !short {
                show.field("lo_encrypt_type");
                show.choice(&[("LO_CRYPT_NONE", 0)], u64::from(state.u32(44)), "LO_CRYPT_???");
                show.field("lo_encrypt_key_size");
                show.number(u64::from(state.u32(48)));
            }
            show.field("lo_flags");
            show.flags(FLAGS, u64::from(state.u32(52)), "LO_FLAGS_???");
            show.field("lo_file_name");
            show.held(&state.bytes(56, 64));
            if short {
                return show.rest();
            }
            show.field("lo_crypt_name");
            show.held(&state.bytes(120, 64));
            show.field("lo_encrypt_key");
            show.quoted(&state.bytes(184, state.u32(48).min(32) as usize));
            show.field("lo_init");
            show.write(format_args!("[{:#x}, {:#x}]", state.u64(216), state.u64(224)));
        }),
        Value::Date => show.record::<36>(address, |show, date| {
            for (index, name) in ["sec", "min", "hour", "mday", "mon", "year"].iter().enumerate() {
                show.field(&format!("tm_{name}"));
                show.signed(i64::from(date.i32(index * 4)));
            }
            if show.short {
                return show.rest();
            }
            for (name, at) in [("tm_wday", 24), ("tm_yday", 28), ("tm_isdst", 32)] {
                show.field(name);
                show.signed(i64::from(date.i32(at)));
            }
        }),
    }
}

/// Names of flags with bars between them, and nothing for none.
fn plain_flags(show: &mut Show<'_>, set: Set, value: u64) {
    let start = show.text.len();
    let rest = show.add_flags(set, value, true);
    if rest != 0 {
        if show.text.len() != start {
            show.put("|");
        }
        show.hex(rest);
    }
}
/// The settings of a terminal, whose flags have several values in one: asm-generic/termbits.h.
fn terminal(show: &mut Show<'_>, flags: [u64; 4], line: u8, characters: &[u8], speeds: Option<(u32, u32)>) {
    let [input, output, control, local] = flags;
    show.field("c_iflag");
    show.kinds(input, |show, value| plain_flags(show, IFLAG, value));
    show.field("c_oflag");
    show.kinds(output, |show, value| {
        for (shift, names) in [
            (8, &["NL0", "NL1"][..]),
            (9, &["CR0", "CR1", "CR2", "CR3"]),
            (11, &["TAB0", "TAB1", "TAB2", "XTABS"]),
            (13, &["BS0", "BS1"]),
            (14, &["VT0", "VT1"]),
            (15, &["FF0", "FF1"]),
        ] {
            show.put(names[(value >> shift) as usize & (names.len() - 1)]);
            show.put("|");
        }
        plain_flags(show, OFLAG, value & !0xff00);
    });
    show.field("c_cflag");
    show.kinds(control, |show, value| {
        const RATE: u64 = 0x100f;
        show.choice_plain(BAUD, value & RATE);
        let input = value >> 16 & RATE;
        if input != 0 {
            show.put("|");
            show.choice_plain(BAUD, input);
            show.put("<<IBSHIFT");
        }
        show.put(["|CS5|", "|CS6|", "|CS7|", "|CS8|"][(value >> 4 & 3) as usize]);
        plain_flags(show, CFLAG, value & !(RATE | RATE << 16 | 0x30));
    });
    show.field("c_lflag");
    show.kinds(local, |show, value| plain_flags(show, LFLAG, value));
    if show.short {
        return show.rest();
    }
    show.field("c_line");
    const LINES: Set = &[("N_TTY", 0), ("N_SLIP", 1), ("N_MOUSE", 2), ("N_PPP", 3), ("N_HDLC", 13), ("N_GSM0710", 21)];
    show.choice(LINES, u64::from(line), "N_???");
    show.field("c_cc");
    show.put("[");
    for (index, &character) in characters.iter().enumerate() {
        show.next();
        match CC.iter().find(|known| known.1 == index as u64) {
            Some((name, _)) => show.write(format_args!("[{name}]=")),
            None => show.write(format_args!("[{index}]=")),
        }
        show.hex(u64::from(character));
    }
    show.put("]");
    if let Some((input, output)) = speeds {
        show.write(format_args!(", c_ispeed={input}, c_ospeed={output}"));
    }
}

fn interface_request(show: &mut Show<'_>, value: Record<'_>, request: Request) {
    if request == Request::Name {
        show.field("ifr_ifindex");
        show.signed(i64::from(value.i32(16)));
        show.field("ifr_name");
        return show.held(&value.bytes(0, 16));
    }
    show.field("ifr_name");
    show.held(&value.bytes(0, 16));
    match request {
        Request::Address(name) => {
            show.field(name);
            show.put("{");
            address_of(show, &value.bytes(16, 16));
            show.put("}");
        }
        Request::Hardware => {
            show.field("ifr_hwaddr");
            show.put("{");
            show.field("sa_family");
            show.choice(ARPHRD, u64::from(value.u16(16)), "ARPHRD_???");
            show.field("sa_data");
            // Ethernet and loopback have six bytes.
            let length = if matches!(value.u16(16), 1 | 772) { 6 } else { 7 };
            for (index, byte) in value.bytes(18, length).into_iter().enumerate() {
                show.write(format_args!("{}{byte:02x}", if index == 0 { "" } else { ":" }));
            }
            show.put("}");
        }
        Request::Flags => {
            show.field("ifr_flags");
            show.flags(IFF, u64::from(value.u16(16)), "IFF_???");
        }
        Request::Number(name) => {
            show.field(name);
            show.signed(i64::from(value.i32(16)));
        }
        Request::Map => {
            show.field("ifr_map");
            show.put("{");
            for (name, value) in [
                ("mem_start", value.u64(16)),
                ("mem_end", value.u64(24)),
                ("base_addr", u64::from(value.u16(32))),
                ("irq", u64::from(value.u8(34))),
                ("dma", u64::from(value.u8(35))),
                ("port", u64::from(value.u8(36))),
            ] {
                show.field(name);
                show.hex(value);
            }
            show.put("}");
        }
        Request::Name => {}
    }
}
fn interfaces(show: &mut Show<'_>, address: u64) {
    show.record::<16>(address, |show, list| {
        let length = list.i32(0);
        let count = length.max(0) as u64 / IFREQ as u64;
        show.field("ifc_len");
        show.signed(i64::from(length));
        if length as usize % IFREQ == 0 && count != 0 {
            show.write(format_args!(" /* {count} * sizeof(struct ifreq) */"));
        }
        show.field("ifc_buf");
        show.array::<IFREQ>(list.u64(8), count, |show, entry, _| {
            show.put("{");
            interface_request(show, entry, Request::Address("ifr_addr"));
            show.put("}");
        });
    });
}

/// struct fiemap: what is asked for, and what comes back.
fn extents(show: &mut Show<'_>, address: u64) -> bool {
    if show.outcome.is_none() {
        show.record::<32>(address, |show, map| {
            show.field("fm_start");
            show.number(map.u64(0));
            show.field("fm_length");
            show.number(map.u64(8));
            show.field("fm_flags");
            show.flags(FIEMAP, u64::from(map.u32(16)), "FIEMAP_FLAG_???");
            show.field("fm_extent_count");
            show.number(u64::from(map.u32(24)));
        });
        return false;
    }
    if show.failed() || !show.follow || show.get::<32>(address).is_none() {
        return true;
    }
    show.put(" => ");
    show.record::<32>(address, |show, map| {
        show.field("fm_flags");
        show.flags(FIEMAP, u64::from(map.u32(16)), "FIEMAP_FLAG_???");
        show.field("fm_mapped_extents");
        let count = u64::from(map.u32(20));
        show.number(count);
        if show.short {
            return show.rest();
        }
        const FLAGS: Set = &[
            ("FIEMAP_EXTENT_LAST", 1),
            ("FIEMAP_EXTENT_UNKNOWN", 2),
            ("FIEMAP_EXTENT_DELALLOC", 4),
            ("FIEMAP_EXTENT_ENCODED", 8),
            ("FIEMAP_EXTENT_DATA_ENCRYPTED", 0x80),
            ("FIEMAP_EXTENT_NOT_ALIGNED", 0x100),
            ("FIEMAP_EXTENT_DATA_INLINE", 0x200),
            ("FIEMAP_EXTENT_DATA_TAIL", 0x400),
            ("FIEMAP_EXTENT_UNWRITTEN", 0x800),
            ("FIEMAP_EXTENT_MERGED", 0x1000),
            ("FIEMAP_EXTENT_SHARED", 0x2000),
        ];
        show.field("fm_extents");
        show.array::<56>(address.wrapping_add(32), count, |show, extent, _| {
            show.put("{");
            for (name, at) in [("fe_logical", 0), ("fe_physical", 8), ("fe_length", 16)] {
                show.field(name);
                show.number(extent.u64(at));
            }
            show.field("fe_flags");
            show.flags(FLAGS, u64::from(extent.u32(40)), "FIEMAP_EXTENT_???");
            show.put("}");
        });
    });
    true
}
