//! Account lookups and the change of user. Every caller treats a failed
//! change as fatal, so nothing meant for another user runs as root.
use bu_sys::process;
use std::io;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub uid: u32,
    pub gid: u32,
    pub groups: Vec<u32>,
}

impl Identity {
    /// This user and group only, with no supplementary groups besides it.
    pub fn alone(uid: u32, gid: u32) -> Self {
        Self {
            uid,
            gid,
            groups: vec![gid],
        }
    }
    /// Become this user for good: groups first, while root still may.
    pub fn assume(&self) -> io::Result<()> {
        if self.uid == u32::MAX || self.gid == u32::MAX {
            // setuid(2) and setgid(2) take -1 for no change on some systems.
            return Err(io::ErrorKind::InvalidInput.into());
        }
        process::setgroups(&self.groups)?;
        process::setgid(self.gid)?;
        process::setuid(self.uid)?;
        if bu_sys::user_ids() != (self.uid, self.uid) || bu_sys::effective_gid() != self.gid {
            return Err(io::Error::other("the change of user had no effect"));
        }
        Ok(())
    }
}

fn number(text: &[u8]) -> Option<u32> {
    let digits = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(text)
        .ok()
        .filter(|_| digits)?
        .parse()
        .ok()
}

/// The user with this name, and with all of its groups. With `numeric`, a
/// number that isn't a name is a user ID that must have an account.
#[cfg(not(target_os = "breenix"))]
pub fn user(name: &[u8], numeric: bool) -> io::Result<Option<Identity>> {
    use bu_sys::identity::{user_by_name, user_by_uid};
    let by_number = || user_by_uid(number(name).filter(|_| numeric)?);
    let Some(account) = user_by_name(name).or_else(by_number) else {
        return Ok(None);
    };
    let groups = account.group_list()?;
    #[cfg(target_os = "macos")]
    let groups = bu_sys::identity::limit_credential_groups(groups)?;
    Ok(Some(Identity {
        uid: account.uid,
        gid: account.gid,
        groups,
    }))
}

/// The group with this name, or, with `numeric`, with this number.
#[cfg(not(target_os = "breenix"))]
pub fn group(name: &[u8], numeric: bool) -> io::Result<Option<u32>> {
    use bu_sys::identity::{group_id, group_name};
    Ok(group_id(name).or_else(|| {
        let id = number(name).filter(|_| numeric)?;
        group_name(id).map(|_| id)
    }))
}

#[cfg(target_os = "breenix")]
pub fn user(name: &[u8], numeric: bool) -> io::Result<Option<Identity>> {
    use libbreenix::accounts::{lookup, parse::Passwd};
    let passwd = bu_inet::config("/etc/passwd")?;
    let groups = bu_inet::config("/etc/group")?;
    let entries = || passwd.split(|&b| b == b'\n').filter_map(Passwd::parse);
    let id = number(name).filter(|_| numeric);
    let Some(entry) = entries()
        .find(|p| p.fields[0] == name)
        .or_else(|| entries().find(|p| Some(p.uid) == id))
    else {
        return Ok(None);
    };
    let text = |b| std::str::from_utf8(b).map_err(io::Error::other);
    Ok(
        lookup(text(&passwd)?, text(&groups)?, text(entry.fields[0])?).map(|account| Identity {
            uid: account.uid,
            gid: account.gid,
            groups: account.groups,
        }),
    )
}

#[cfg(target_os = "breenix")]
pub fn group(name: &[u8], numeric: bool) -> io::Result<Option<u32>> {
    use libbreenix::accounts::parse::Group;
    let groups = bu_inet::config("/etc/group")?;
    let entries = || groups.split(|&b| b == b'\n').filter_map(Group::parse);
    let id = number(name).filter(|_| numeric);
    Ok(entries()
        .find(|g| g.fields[0] == name)
        .or_else(|| entries().find(|g| Some(g.gid) == id))
        .map(|g| g.gid))
}

/// `USER` or `USER:GROUP`, by name or by number, as the BusyBox servers take
/// it. A number needs no account. The one group replaces every supplementary
/// group, root's included. `None` is an unknown name.
pub fn server(spec: &[u8]) -> io::Result<Option<Identity>> {
    let (name, wanted) = match spec.iter().position(|&b| b == b':') {
        Some(at) => (&spec[..at], Some(&spec[at + 1..])),
        None => (spec, None),
    };
    let gid = match wanted {
        Some(word) => match group(word, false)?.or_else(|| number(word)) {
            Some(gid) => Some(gid),
            None => return Ok(None),
        },
        None => None,
    };
    Ok(match (user(name, true)?, gid, number(name)) {
        (Some(known), gid, _) => Some(Identity::alone(known.uid, gid.unwrap_or(known.gid))),
        (None, gid, Some(uid)) => Some(Identity::alone(uid, gid.unwrap_or(uid))),
        (None, _, None) => None,
    })
}

/// runit's `:UID:GID[:GID...]`, without its first colon. Every part must be a
/// number, so an empty group never means group 0.
pub fn numeric(spec: &[u8]) -> Option<Identity> {
    let ids: Vec<u32> = spec
        .split(|&b| b == b':')
        .map(number)
        .collect::<Option<_>>()?;
    let [uid, groups @ ..] = ids.as_slice() else {
        return None;
    };
    Some(Identity {
        uid: *uid,
        gid: *groups.first()?,
        groups: groups.to_vec(),
    })
}
