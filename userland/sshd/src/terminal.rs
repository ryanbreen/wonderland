//! The terminal of a session: a pair of which the program has one side, with the size and the
//! modes that the client asks for (RFC 4254 sections 6.2, 6.7, and 8).
use crate::journal::fault;
use bu_accounts::Account;
use bu_login::session::{grant_terminal, return_terminal, terminal_name};
use bu_ssh::{modes::set_modes, wire::Fields};
use bu_sys::terminal::{iflag, oflag, set_window_size, Winsize, O_NOCTTY, TCSANOW};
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
        settings.c_oflag |= oflag::OPOST | oflag::ONLCR;
        settings.c_iflag |= iflag::ICRNL;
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
