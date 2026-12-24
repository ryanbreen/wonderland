//! PTY, and the terminal modes that an address option sets.
use super::{
    address::{own, path, remove_early, Cleanup, Use},
    channel::{End, Reader, Shut, Way, Writer},
    log::*,
    options::Options,
    Context,
};
use bu_sys::terminal::{
    iflag::{ICRNL, IGNCR, INLCR, ISTRIP, IXON},
    lflag::{ECHO, ICANON, ISIG},
    oflag::{ONLCR, OPOST},
    TCSANOW,
};
use std::{
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::{ffi::OsStrExt, fs::symlink},
    },
    path::Path,
    time::Duration,
};

/// Set the modes in the order given, so that raw,echo=0 and echo=0,raw both
/// do what they say.
pub(super) fn modes(fd: BorrowedFd<'_>, o: &Options) -> Result<()> {
    let known = [
        "raw",
        "rawer",
        "cfmakeraw",
        "speed",
        "ispeed",
        "ospeed",
        "echo",
        "icanon",
        "isig",
        "opost",
        "onlcr",
        "icrnl",
        "inlcr",
        "igncr",
        "istrip",
        "ixon",
    ];
    if !o.order().any(|name| known.contains(&name)) {
        return Ok(());
    }
    let mut t = bu_sys::terminal_attributes(fd)
        .map_err(|e| fail(format!("tcgetattr(): {}", bu_inet::reason(&e))))?;
    for name in o.order() {
        let on = o.on(name);
        let mut flag = |word: fn(&mut bu_sys::Termios) -> &mut u32, bit: u32| {
            let word = word(&mut t);
            *word = if on { *word | bit } else { *word & !bit };
        };
        match name {
            "raw" | "cfmakeraw" => bu_sys::screen::raw(&mut t)?,
            "rawer" => {
                bu_sys::screen::raw(&mut t)?;
                t.c_lflag &= !ECHO;
            }
            "echo" => flag(|t| &mut t.c_lflag, ECHO),
            "icanon" => flag(|t| &mut t.c_lflag, ICANON),
            "isig" => flag(|t| &mut t.c_lflag, ISIG),
            "opost" => flag(|t| &mut t.c_oflag, OPOST),
            "onlcr" => flag(|t| &mut t.c_oflag, ONLCR),
            "icrnl" => flag(|t| &mut t.c_iflag, ICRNL),
            "inlcr" => flag(|t| &mut t.c_iflag, INLCR),
            "igncr" => flag(|t| &mut t.c_iflag, IGNCR),
            "istrip" => flag(|t| &mut t.c_iflag, ISTRIP),
            "ixon" => flag(|t| &mut t.c_iflag, IXON),
            "speed" | "ispeed" | "ospeed" => {
                speed(&mut t, o.number(name).unwrap_or(0) as u32)?;
            }
            _ => {}
        }
    }
    bu_sys::set_terminal_attributes(fd, TCSANOW, &t)
        .map_err(|e| fail(format!("tcsetattr(): {}", bu_inet::reason(&e))))
}

#[cfg(target_os = "linux")]
fn speed(t: &mut bu_sys::Termios, rate: u32) -> Result<()> {
    use bu_sys::terminal::{BAUD, RATES};
    let at = RATES.iter().position(|&known| known == rate);
    let at = at.ok_or_else(|| fail(format!("unsupported baud rate {rate}")))? as u32;
    // The codes from 16 up have a bit of their own.
    let code = if at < 16 { at } else { 0x1000 | (at - 16) };
    t.c_cflag = t.c_cflag & !(BAUD | BAUD << 16) | code;
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn speed(t: &mut bu_sys::Termios, rate: u32) -> Result<()> {
    t.c_ispeed = rate;
    t.c_ospeed = rate;
    Ok(())
}

pub(super) fn open(ctx: &mut Context, o: &Options, way: Use) -> Result<End> {
    let (master, slave) = bu_sys::process::terminal_pair()?;
    modes(slave.as_fd(), o)?;
    let line = bu_sys::identity::session::terminal_name(slave.as_raw_fd())
        .ok_or_else(|| fail("the new terminal has no name"))?;
    let device = Path::new("/dev").join(line);
    ctx.log
        .say(Notice, [b"PTY is ", device.as_os_str().as_bytes()].concat());
    own(&slave, o)?;
    if let Some(link) = o.text("link") {
        let link = path(link);
        // The original replaces what is there. Only a link is ours to replace.
        if link.symlink_metadata().is_ok_and(|m| m.is_symlink()) || o.on("unlink-early") {
            remove_early(link)?;
        }
        symlink(&device, link).map_err(|e| {
            fail(format!(
                "symlink(\"{}\", \"{}\"): {}",
                device.display(),
                link.display(),
                bu_inet::reason(&e)
            ))
        })?;
        if !o.unset("unlink-close") && o.number("unlink-close") != Some(0) {
            ctx.cleanups.push(Cleanup::new(link)?);
        }
    }
    let mut end = End::default();
    if o.on("wait-slave") {
        // Without a user of the other side, the master reports a hangup.
        drop(slave);
        let interval = o.time("pty-interval").unwrap_or(Duration::from_secs(1));
        ctx.guard()?;
        while !terminal_in_use(&master)? {
            ctx.pause(interval)?;
        }
    } else {
        end.keep.push(slave);
    }
    if way.reading {
        end.reader = Some(Reader::new(Way::Stream(master.try_clone()?)));
    }
    if way.writing {
        end.writer = Some(Writer::new(Way::Stream(master), Shut::Nothing));
    }
    Ok(end)
}

/// Whether something has the other side of a terminal open.
fn terminal_in_use(master: &std::fs::File) -> Result<bool> {
    use bu_sys::accounts::session::{wait_ready, Ready};
    // Only a hangup shows, for neither input nor room for output is asked for.
    let mut fds = [Ready::new(master.as_fd(), false, false)];
    match wait_ready(&mut fds, Some(Duration::ZERO)) {
        Err(e) if e.kind() != std::io::ErrorKind::Interrupted => Err(e.into()),
        _ => Ok(!fds[0].ready),
    }
}
