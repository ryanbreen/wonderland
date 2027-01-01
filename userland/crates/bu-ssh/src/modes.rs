//! The modes of a terminal as messages have them (RFC 4254 section 8, and RFC 8160 for UTF-8),
//! and their places in termios(3), for the client and for the server.
use crate::wire::{Fields, Put};
use bu_sys::{screen::DISABLED, terminal::cc, Termios};

const BSD: bool = cfg!(any(target_os = "macos", target_os = "freebsd"));
/// Linux and Breenix have the same numbers in termios(3), and macOS and FreeBSD have others.
/// 0 stands for a flag that a system does not have.
const fn pick(linux: u32, bsd: u32) -> u32 {
    if BSD {
        bsd
    } else {
        linux
    }
}

/// The numbers of RFC 4254 section 8 for the keys, with their places here.
const KEYS: [(u8, usize); 14] = [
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
/// VSWTCH is on Linux and Breenix alone, and VDSUSP and VSTATUS on the two others.
const OWN_KEYS: &[(u8, usize)] = if BSD {
    &[(11, 11), (17, 18)]
} else {
    &[(16, 7)]
};
/// Not each system has names for these in `cc`.
const REPRINT: usize = if BSD { 6 } else { 12 };
const DISCARD: usize = if BSD { 15 } else { 13 };
/// The same for the flags of the input, with that of RFC 8160.
pub const INPUT: [(u8, u32); 13] = [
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
pub const LOCAL: [(u8, u32); 13] = [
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
const SEVEN: u32 = pick(0x20, 0x200);
const PARITY: [(u8, u32); 2] = [(92, pick(0x100, 0x1000)), (93, pick(0x200, 0x2000))];
const INPUT_SPEED: u8 = 128;
const OUTPUT_SPEED: u8 = 129;

/// A terminal with each mode and each key off.
pub fn off() -> Termios {
    let mut off = Termios::default();
    off.c_cc.fill(DISABLED);
    off
}

/// The modes of a terminal as a message has them.
pub fn modes(from: &Termios) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |mode: u8, value: u32| {
        out.push(mode);
        out.number(value);
    };
    let speed = speed(from);
    put(OUTPUT_SPEED, speed);
    put(INPUT_SPEED, speed);
    for (mode, at) in KEYS.iter().chain(OWN_KEYS) {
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
    put(90, u32::from(size == SEVEN));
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

fn put(flags: &mut u32, flag: u32, on: bool) {
    *flags = if on { *flags | flag } else { *flags & !flag };
}
/// Take over the modes of the client's terminal. The list ends at 0, and at a number that has
/// no meaning yet. What this system does not have is passed over.
pub fn set_modes(to: &mut Termios, modes: &[u8]) {
    let mut fields = Fields(modes);
    while let Ok(mode @ 1..=159) = fields.byte() {
        let Ok(value) = fields.number() else { return };
        if let Some((_, at)) = KEYS.iter().chain(OWN_KEYS).find(|(own, _)| *own == mode) {
            // 255 stands for a key that is off.
            let key = u8::try_from(value).ok().filter(|key| *key != 255);
            to.c_cc[*at] = key.unwrap_or(DISABLED);
        }
        for (flags, all) in [
            (&mut to.c_iflag, &INPUT[..]),
            (&mut to.c_lflag, &LOCAL),
            (&mut to.c_oflag, &OUTPUT),
            (&mut to.c_cflag, &PARITY),
        ] {
            if let Some((_, flag)) = all.iter().find(|(own, _)| *own == mode) {
                put(flags, *flag, value != 0);
            }
        }
        match mode {
            90 if value != 0 => to.c_cflag = to.c_cflag & !SIZE | SEVEN,
            91 if value != 0 => to.c_cflag |= SIZE,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_sys::terminal::{iflag, lflag, oflag};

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
        for mode in [36, 38, 50, 53, 70, 72, 91] {
            assert_eq!(value(mode), Some(1), "{mode}");
        }
        for mode in [33, 40, 51, 54, 73, 90, 92] {
            assert_eq!(value(mode), Some(0), "{mode}");
        }
        assert_eq!((value(1), value(2)), (Some(3), Some(255)));
        // The far side has the same after that.
        let mut there = Termios {
            c_lflag: u32::MAX,
            ..Termios::default()
        };
        set_modes(&mut there, &[&modes[..], &[0]].concat());
        assert_eq!(
            (there.c_iflag, there.c_oflag, there.c_cflag),
            (from.c_iflag, from.c_oflag, from.c_cflag)
        );
        let known = LOCAL.iter().fold(0, |all, (_, flag)| all | flag);
        assert_eq!(
            (there.c_lflag & known, there.c_cc),
            (from.c_lflag, from.c_cc)
        );
    }

    /// As a message of OpenSSH 10.0p1 left a terminal: `stty -a` shows each key as <undef>, each flag with a
    /// minus sign, and cs8, which nobody turned off.
    #[test]
    fn everything_is_off() {
        let mut there = Termios {
            c_iflag: u32::MAX,
            c_oflag: u32::MAX,
            c_lflag: u32::MAX,
            ..Termios::default()
        };
        there.c_cflag = SIZE;
        there.c_cc[cc::VINTR] = 3;
        set_modes(&mut there, &[&modes(&off())[..], &[0]].concat());
        assert_eq!((there.c_cc[cc::VINTR], there.c_cflag), (DISABLED, SIZE));
        assert_eq!(there.c_iflag & (iflag::ICRNL | iflag::IXON), 0);
        assert_eq!(there.c_oflag & (oflag::OPOST | oflag::ONLCR), 0);
        assert_eq!(
            there.c_lflag & (lflag::ISIG | lflag::ICANON | lflag::ECHO),
            0
        );
    }

    /// What clients on Linux, macOS, and FreeBSD send for their usual modes. Each sends what it has.
    #[test]
    fn modes_of_each_client() {
        let shared = [
            (1, 3),
            (2, 28),
            (3, 127),
            (4, 21),
            (5, 4),
            (6, 255),
            (7, 255),
            (8, 17),
            (9, 19),
            (10, 26),
            (12, 18),
            (13, 23),
            (14, 22),
            (18, 15),
            (36, 1),
            (38, 1),
            (50, 1),
            (51, 1),
            (53, 1),
            (57, 0),
            (59, 1),
            (70, 1),
            (72, 1),
            (90, 1),
            (91, 1),
        ];
        let linux = [(16, 255), (30, 0), (37, 0), (39, 0), (52, 0), (71, 0)];
        let bsd = [(11, 25), (17, 20), (39, 1), (62, 0)];
        for own in [&linux[..], &bsd] {
            let mut to = Termios {
                c_lflag: LOCAL[7].1,
                ..Termios::default()
            };
            let mut message = Vec::new();
            for (mode, value) in shared.iter().chain(own) {
                message.push(*mode);
                message.number(*value);
            }
            message.extend([0, 53, 0, 0, 0, 0]);
            set_modes(&mut to, &message);
            let keys = [
                cc::VINTR,
                cc::VQUIT,
                cc::VERASE,
                cc::VEOF,
                cc::VSTART,
                cc::VSTOP,
                cc::VSUSP,
                cc::VEOL,
            ];
            assert_eq!(
                keys.map(|at| to.c_cc[at]),
                [3, 28, 127, 4, 17, 19, 26, DISABLED]
            );
            assert_eq!(
                to.c_lflag,
                lflag::ISIG | lflag::ICANON | lflag::ECHO | LOCAL[9].1
            );
            assert_eq!(to.c_oflag, oflag::OPOST | oflag::ONLCR);
            assert_eq!(
                (to.c_iflag & (iflag::ICRNL | iflag::IXON), to.c_cflag),
                (iflag::ICRNL | iflag::IXON, SIZE)
            );
        }
    }

    /// A change of ISIG or of NOFLSH is no change of the other.
    #[test]
    fn one_flag_at_a_time() {
        for (mode, flag) in LOCAL.iter().filter(|(_, flag)| *flag != 0) {
            for (from, value) in [(0, 1), (u32::MAX, 0)] {
                let mut to = Termios {
                    c_lflag: from,
                    ..Termios::default()
                };
                set_modes(&mut to, &[*mode, 0, 0, 0, value]);
                assert_eq!(to.c_lflag ^ from, *flag, "{mode}");
            }
        }
    }
}
