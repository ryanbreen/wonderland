//! The terminal of a session: a pair of which the program has one side, with the size and the
//! modes that the client asks for (RFC 4254 sections 6.2, 6.7, and 8).
use crate::journal::fault;
use bu_accounts::Account;
use bu_login::session::{grant_terminal, return_terminal, terminal_name};
use bu_ssh::wire::Fields;
use bu_sys::terminal::{set_window_size, Termios, Winsize, O_NOCTTY, TCSANOW};
use bu_utmp::session::{Origin, Store};
use std::{
    fs::File,
    io,
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
    path::Path,
};

pub struct Terminal {
    pub master: File,
    /// The side of the program, until it has it.
    pub slave: Option<File>,
    /// The name below /dev.
    pub name: String,
    pub term: String,
    /// Whether the session is in the records of logins.
    pub recorded: bool,
}
impl Terminal {
    pub fn open(account: &Account, term: &[u8], size: Winsize, modes: &[u8]) -> io::Result<Self> {
        let (master, slave) = bu_sys::process::terminal_pair()?;
        bu_sys::nonblocking(master.as_fd())?;
        set_window_size(master.as_fd(), &size)?;
        let mut settings = bu_sys::terminal_attributes(slave.as_fd())?;
        settings.c_oflag |= OPOST | ONLCR;
        settings.c_iflag |= ICRNL;
        set_modes(&mut settings, modes);
        bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &settings)?;
        let name = terminal_name(slave.as_fd());
        let name = name.ok_or_else(|| io::Error::other("the terminal has no name"))?;
        if bu_sys::user_ids().1 == 0 {
            grant_terminal(slave.as_fd(), account).map_err(io::Error::other)?;
        }
        Ok(Self {
            master,
            slave: Some(slave),
            name,
            term: String::from_utf8_lossy(term).into_owned(),
            recorded: false,
        })
    }
    pub fn resize(&self, size: Winsize) -> io::Result<()> {
        set_window_size(self.master.as_fd(), &size)
    }
}
impl Drop for Terminal {
    /// Give the line back while this end of it still keeps it.
    fn drop(&mut self) {
        if self.recorded {
            if let Err(e) = Store(Path::new("/")).ended(&Origin::local(self.name.as_bytes())) {
                fault!("sshd: logout record: {}", bu_diag::file_error(&e));
            }
        }
        if bu_sys::user_ids().1 != 0 {
            return;
        }
        let path = Path::new("/dev").join(&self.name);
        let mut options = File::options();
        let slave = options
            .read(true)
            .write(true)
            .custom_flags(O_NOCTTY)
            .open(path);
        if let Ok(slave) = slave {
            if let Err(why) = return_terminal(slave.as_fd()) {
                fault!("sshd: cannot take {} back: {why}", self.name);
            }
        }
    }
}

/// The size in a message: columns, rows, and both in pixels.
pub fn size(fields: &mut Fields) -> bu_ssh::Result<Winsize> {
    let mut next = || {
        fields
            .number()
            .map(|n| u16::try_from(n).unwrap_or(u16::MAX))
    };
    Ok(Winsize {
        ws_col: next()?,
        ws_row: next()?,
        ws_xpixel: next()?,
        ws_ypixel: next()?,
    })
}

const ICRNL: u32 = 0x100;
const OPOST: u32 = 1;
const ONLCR: u32 = 4;
/// The numbers of section 8, and RFC 8160 for UTF-8, with the places in termios(3), which are the
/// same on Linux and on Breenix.
const KEYS: [(u8, usize); 15] = [
    (1, 0),
    (2, 1),
    (3, 2),
    (4, 3),
    (5, 4),
    (6, 11),
    (7, 16),
    (8, 8),
    (9, 9),
    (10, 10),
    (12, 12),
    (13, 14),
    (14, 15),
    (16, 7),
    (18, 13),
];
const INPUT: std::ops::RangeInclusive<u8> = 30..=42;
const LOCAL: [(u8, u32); 13] = [
    (50, 1),
    (51, 2),
    (52, 4),
    (53, 8),
    (54, 0x10),
    (55, 0x20),
    (56, 0x40),
    (57, 0x80),
    (58, 0x100),
    (59, 0x8000),
    (60, 0x200),
    (61, 0x800),
    (62, 0x4000),
];
const OUTPUT: std::ops::RangeInclusive<u8> = 70..=75;
const CONTROL: [(u8, u32); 4] = [(90, 0x20), (91, 0x30), (92, 0x100), (93, 0x200)];

fn put(flags: &mut u32, flag: u32, on: bool) {
    *flags = if on { *flags | flag } else { *flags & !flag };
}
/// Take over the modes of the client's terminal. The list ends at 0, and at a number that has
/// no meaning yet.
fn set_modes(to: &mut Termios, modes: &[u8]) {
    let mut fields = Fields(modes);
    while let Ok(mode @ 1..=159) = fields.byte() {
        let Ok(value) = fields.number() else { return };
        let on = value != 0;
        if let Some((_, at)) = KEYS.iter().find(|(own, _)| *own == mode) {
            // 255 stands for a key that is off, for which these systems have 0.
            to.c_cc[*at] = u8::try_from(value)
                .ok()
                .filter(|key| *key != 255)
                .unwrap_or(0);
        } else if INPUT.contains(&mode) {
            put(&mut to.c_iflag, 4 << (mode - INPUT.start()), on);
        } else if let Some((_, flag)) = LOCAL.iter().find(|(own, _)| *own == mode) {
            put(&mut to.c_lflag, *flag, on);
        } else if OUTPUT.contains(&mode) {
            put(&mut to.c_oflag, 1 << (mode - OUTPUT.start()), on);
        } else if let Some((_, flag)) = CONTROL.iter().find(|(own, _)| *own == mode) {
            match mode {
                90 | 91 if on => to.c_cflag = to.c_cflag & !0x30 | flag,
                90 | 91 => {}
                _ => put(&mut to.c_cflag, *flag, on),
            }
        }
    }
}

#[test]
fn modes_of_the_client() {
    let mut termios = Termios {
        c_lflag: 0x8,
        c_cflag: 0x30,
        ..Termios::default()
    };
    let modes = [
        [3, 0, 0, 0, 127],
        [9, 0, 0, 0, 255],
        [36, 0, 0, 0, 1],
        [42, 0, 0, 0, 1],
        [53, 0, 0, 0, 0],
        [51, 0, 0, 0, 1],
        [72, 0, 0, 0, 1],
        [90, 0, 0, 0, 1],
        [0, 53, 0, 0, 0],
    ];
    set_modes(&mut termios, &modes.concat());
    assert_eq!((termios.c_cc[2], termios.c_cc[9]), (127, 0));
    assert_eq!((termios.c_iflag, termios.c_oflag), (0x4100, 4));
    assert_eq!((termios.c_lflag, termios.c_cflag), (2, 0x20));
}
