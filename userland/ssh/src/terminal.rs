//! The user's terminal: what the far side is told about it, and the mode in which every key goes
//! to the far side.
use bu_ssh::wire::Put;
use bu_sys::{
    screen::DISABLED,
    terminal::{cc, iflag, lflag, oflag, TCSADRAIN},
    Termios,
};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
};

const BSD: bool = cfg!(any(target_os = "macos", target_os = "freebsd"));
/// Linux and Breenix have the same numbers in termios(3), and macOS and FreeBSD have others.
const fn pick(linux: u32, bsd: u32) -> u32 {
    if BSD {
        bsd
    } else {
        linux
    }
}

/// The numbers of RFC 4254 section 8 for the keys, with their places here.
const KEYS: &[(u8, usize)] = &[
    (1, cc::VINTR),
    (2, cc::VQUIT),
    (3, cc::VERASE),
    (4, cc::VKILL),
    (5, cc::VEOF),
    (6, cc::VEOL),
    (7, cc::VEOL2),
    (8, cc::VSTART),
    (9, cc::VSTOP),
    (10, cc::VSUSP),
    (12, REPRINT),
    (13, cc::VWERASE),
    (14, cc::VLNEXT),
    (18, DISCARD),
];
/// Not each system has names for these in `cc`.
const REPRINT: usize = if BSD { 6 } else { 12 };
const DISCARD: usize = if BSD { 15 } else { 13 };
/// The same for the flags of the input, with that of RFC 8160.
const INPUT: [(u8, u32); 13] = [
    (30, 4),
    (31, 8),
    (32, 0x10),
    (33, 0x20),
    (34, 0x40),
    (35, 0x80),
    (36, 0x100),
    (37, pick(0x200, 0)),
    (38, pick(0x400, 0x200)),
    (39, 0x800),
    (40, pick(0x1000, 0x400)),
    (41, 0x2000),
    (42, 0x4000),
];
const LOCAL: [(u8, u32); 13] = [
    (50, pick(1, 0x80)),
    (51, pick(2, 0x100)),
    (52, pick(4, 0)),
    (53, 8),
    (54, pick(0x10, 2)),
    (55, pick(0x20, 4)),
    (56, pick(0x40, 0x10)),
    (57, pick(0x80, 0x8000_0000)),
    (58, pick(0x100, 0x40_0000)),
    (59, pick(0x8000, 0x400)),
    (60, pick(0x200, 0x40)),
    (61, pick(0x800, 1)),
    (62, pick(0x4000, 0x2000_0000)),
];
const OUTPUT: [(u8, u32); 6] = [
    (70, 1),
    (71, pick(2, 0)),
    (72, pick(4, 2)),
    (73, pick(8, 0x10)),
    (74, pick(0x10, 0x20)),
    (75, pick(0x20, 0x40)),
];
/// The size of a character has two bits.
const SIZE: u32 = pick(0x30, 0x300);
const PARITY: [(u8, u32); 2] = [(92, pick(0x100, 0x1000)), (93, pick(0x200, 0x2000))];
const INPUT_SPEED: u8 = 128;
const OUTPUT_SPEED: u8 = 129;
const XON: u32 = iflag::IXON;

/// The modes of a terminal as a message has them.
fn modes(from: &Termios) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |mode: u8, value: u32| {
        out.push(mode);
        out.number(value);
    };
    let speed = speed(from);
    put(OUTPUT_SPEED, speed);
    put(INPUT_SPEED, speed);
    for (mode, at) in KEYS {
        // 255 stands for a key that is off.
        let key = from.c_cc[*at];
        put(*mode, if key == DISABLED { 255 } else { key.into() });
    }
    for (flags, all) in [
        (from.c_iflag, &INPUT[..]),
        (from.c_lflag, &LOCAL),
        (from.c_oflag, &OUTPUT),
        (from.c_cflag, &PARITY),
    ] {
        for (mode, flag) in all.iter().filter(|(_, flag)| *flag != 0) {
            put(*mode, u32::from(flags & flag != 0));
        }
    }
    let size = from.c_cflag & SIZE;
    put(90, u32::from(size == pick(0x20, 0x200)));
    put(91, u32::from(size == SIZE));
    out
}
/// The speed of a line in bits a second. Linux and Breenix have a number for each.
fn speed(from: &Termios) -> u32 {
    const LOW: [u32; 16] = [
        0, 50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400,
    ];
    const HIGH: [u32; 16] = [
        0, 57600, 115_200, 230_400, 460_800, 500_000, 576_000, 921_600, 1_000_000, 1_152_000,
        1_500_000, 2_000_000, 2_500_000, 3_000_000, 3_500_000, 4_000_000,
    ];
    if BSD {
        return from.c_ospeed;
    }
    let table = if from.c_cflag & 0o10000 == 0 {
        LOW
    } else {
        HIGH
    };
    table[(from.c_cflag & 15) as usize]
}

/// The terminal at the standard input, if there is one.
pub struct Terminal {
    /// How it was.
    old: Option<Termios>,
    /// Whether every key goes to the far side now.
    raw: bool,
}
impl Terminal {
    pub fn new() -> Self {
        Self {
            old: bu_sys::terminal_attributes(fd()).ok(),
            raw: false,
        }
    }
    pub fn is_raw(&self) -> bool {
        self.raw
    }
    /// The modes for the far side, with the byte that ends them.
    pub fn modes(&self) -> Vec<u8> {
        let mut out = self.old.as_ref().map(modes).unwrap_or_default();
        out.push(0);
        out
    }
    /// Columns, rows, and both in pixels, as messages have them.
    pub fn size(&self) -> Vec<u8> {
        let size = bu_sys::terminal::window_size(fd()).unwrap_or_default();
        let mut out = Vec::new();
        for number in [size.ws_col, size.ws_row, size.ws_xpixel, size.ws_ypixel] {
            out.number(number.into());
        }
        out
    }
    /// Let each key through, and all that comes to the screen.
    pub fn enter(&mut self) {
        let Some(old) = &self.old else { return };
        let new = through(old);
        self.raw = bu_sys::set_terminal_attributes(fd(), TCSADRAIN, &new).is_ok();
    }
    /// Set it back to what it was.
    pub fn leave(&mut self) {
        if let Some(old) = self.old.as_ref().filter(|_| self.raw) {
            let _ = bu_sys::set_terminal_attributes(fd(), TCSADRAIN, old);
        }
        self.raw = false;
    }
    /// The terminal may have other modes after a stop.
    pub fn look(&mut self) {
        self.old = bu_sys::terminal_attributes(fd()).ok().or(self.old);
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.leave();
    }
}
fn fd() -> BorrowedFd<'static> {
    // The number stays open as long as the program runs.
    static INPUT: std::sync::OnceLock<io::Stdin> = std::sync::OnceLock::new();
    INPUT.get_or_init(io::stdin).as_fd()
}
fn through(old: &Termios) -> Termios {
    let mut new = *old;
    new.c_iflag |= INPUT[0].1;
    let off = [33, 34, 35, 36, 37, 38, 39, 40];
    for (_, flag) in INPUT.iter().filter(|(mode, _)| off.contains(mode)) {
        new.c_iflag &= !flag;
    }
    debug_assert_eq!(new.c_iflag & XON, 0);
    new.c_lflag &= !(lflag::ISIG | lflag::ICANON | lflag::ECHO | lflag::ECHOE);
    new.c_lflag &= !(lflag::ECHOK | lflag::ECHONL | LOCAL[9].1);
    new.c_oflag &= !oflag::OPOST;
    new.c_cc[cc::VMIN] = 1;
    new.c_cc[cc::VTIME] = 0;
    new
}

#[test]
fn modes_for_the_far_side() {
    let mut from = Termios::default();
    from.c_cc[cc::VINTR] = 3;
    from.c_cc[cc::VQUIT] = DISABLED;
    from.c_iflag = iflag::ICRNL | iflag::IXON;
    from.c_lflag = lflag::ECHO | lflag::ISIG;
    from.c_oflag = oflag::OPOST | oflag::ONLCR;
    from.c_cflag = SIZE;
    let modes = modes(&from);
    let value = |mode: u8| {
        let one = modes.chunks(5).find(|one| one[0] == mode);
        one.map(|one| u32::from_be_bytes(one[1..].try_into().unwrap()))
    };
    let on = [36, 38, 50, 53, 70, 72, 91];
    for mode in on {
        assert_eq!(value(mode), Some(1), "{mode}");
    }
    for mode in [33, 40, 51, 54, 73, 90, 92] {
        assert_eq!(value(mode), Some(0), "{mode}");
    }
    assert_eq!((value(1), value(2)), (Some(3), Some(255)));
    let raw = through(&from);
    assert_eq!((raw.c_iflag, raw.c_lflag), (INPUT[0].1, 0));
    assert_eq!(raw.c_oflag & oflag::OPOST, 0);
}
