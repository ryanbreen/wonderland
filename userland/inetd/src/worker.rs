//! The child drops credentials before dispatch. Only standard descriptors
//! survive exec, so no other listening socket reaches the service.
use super::*;
use bu_sys::{
    accounts::{self, Table},
    process,
};
use std::time::{SystemTime, UNIX_EPOCH};

/// Whom a service runs as.
#[derive(Default)]
pub(super) struct Identity {
    uid: u32,
    gid: u32,
    /// The name and the groups of the account.
    name: Vec<u8>,
    groups: Vec<u32>,
}

pub(super) fn resolve(spec: &OsStr) -> io::Result<Identity> {
    let mut parts = spec.as_bytes().splitn(2, |b| matches!(b, b':' | b'.'));
    let user = parts.next().unwrap();
    let group = parts.next();
    // An explicit request to retain our own unprivileged credentials also
    // works in a sandbox with no access to the account database.
    let current = bu_sys::user_ids().1;
    if current != 0 && group.is_none() && number::<u32>(user) == Some(current) {
        return Ok(Identity { uid: current, gid: bu_sys::effective_gid(), ..Identity::default() });
    }
    let missing = || {
        bad(&format!(
            "unknown service user {:?}",
            OsStr::from_bytes(user)
        ))
    };
    let missing_group = |name| {
        bad(&format!(
            "unknown service group {:?}",
            OsStr::from_bytes(name)
        ))
    };
    let account = accounts::named_user(user)?
        .or_else(|| accounts::user_by_id(number(user)?))
        .ok_or_else(missing)?;
    let uid = account.uid;
    let gid = match group {
        Some(g) => Table::Groups
            .named_id(g)?
            .or_else(|| Some(accounts::group_by_id(number(g)?)?.gid))
            .ok_or_else(|| missing_group(g))?,
        None => account.gid,
    };
    if uid == u32::MAX || gid == u32::MAX {
        return Err(bad("invalid service identity"));
    }
    Ok(Identity { uid, gid, groups: account.group_ids(), name: account.name })
}

fn identity(spec: &OsStr) -> io::Result<()> {
    let Identity { uid, gid, name, groups } = resolve(spec)?;
    let current = bu_sys::user_ids().1;
    if current != 0 {
        return if current == uid && bu_sys::effective_gid() == gid {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        };
    }
    process::setgid(gid)?;
    process::take_account_groups(&name, gid, &groups)?;
    process::setuid(uid)
}

pub fn run(args: &[OsString]) -> io::Result<()> {
    let [user, kind, program, words @ ..] = args else {
        return Err(bad("missing service"));
    };
    identity(user)?;
    if program != "internal" {
        let Some((zero, args)) = words.split_first() else {
            return Err(bad("missing argument zero"));
        };
        return Err(Command::new(program).arg0(zero).args(args).exec());
    }
    let fd = io::stdin().as_fd().try_clone_to_owned()?;
    if kind == "udp" {
        let s = UdpSocket::from(fd);
        let mut buf = [0; 65535];
        let (n, peer) = s.recv_from(&mut buf)?;
        let data = match s.local_addr()?.port() {
            7 => buf[..n].to_owned(),
            9 => return Ok(()),
            p => response(p, 0)?,
        };
        s.send_to(&data, peer)?;
    } else {
        let mut stream = if kind == "accept" {
            TcpListener::from(fd).accept()?.0
        } else {
            std::net::TcpStream::from(fd)
        };
        match stream.local_addr()?.port() {
            7 => {
                io::copy(&mut &stream, &mut &stream)?;
            }
            9 => {
                io::copy(&mut stream, &mut io::sink())?;
            }
            19 => {
                for n in (0..95).cycle() {
                    stream.write_all(&response(19, n)?)?
                }
            }
            p => stream.write_all(&response(p, 0)?)?,
        }
    }
    Ok(())
}

fn response(port: u16, offset: u8) -> io::Result<Vec<u8>> {
    if port == 19 {
        let mut row: Vec<_> = (0..72).map(|n| 32 + (offset + n) % 95).collect();
        row.extend(b"\r\n");
        return Ok(row);
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    match port {
        37 => Ok((seconds as u32)
            .wrapping_add(2208988800)
            .to_be_bytes()
            .into()),
        13 => bu_time::Timestamp::new(seconds as i64, 0)
            .and_then(|t| bu_time::Zone::utc().format(t, "%a %b %e %T %Y\r\n"))
            .map(String::into_bytes)
            .map_err(|_| bad("bad time")),
        _ => Err(bad("unknown internal service")),
    }
}
