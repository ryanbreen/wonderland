//! -i, -u, -N, and -P: what the daemon gives up, and how it is scheduled.
use bu_privilege::{Accounts, System};
use std::{ffi::OsStr, io, os::unix::ffi::OsStrExt};

/// Elsewhere only the superuser can set the clock.
pub(super) const CONFINES: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

#[cfg_attr(not(any(target_os = "linux", target_os = "breenix")), allow(dead_code))]
pub(super) struct Account {
    name: Vec<u8>,
    uid: u32,
    gid: u32,
    groups: Vec<u32>,
}

impl Account {
    pub fn ids(&self) -> (u32, u32) {
        (self.uid, self.gid)
    }
}

/// Look up USER or USER:GROUP, by names or numbers.
pub(super) fn find(text: &OsStr) -> io::Result<Account> {
    let bad = |what: &str, name: &[u8]| {
        io::Error::other(format!("{what} {}", bu_quote::locale(OsStr::from_bytes(name))))
    };
    let mut parts = text.as_bytes().splitn(2, |b| *b == b':');
    let name = parts.next().unwrap_or_default();
    let group = parts.next();
    let uid = bu_privilege::uid(&System, OsStr::from_bytes(name))
        .map_err(|_| bad("cannot find user", name))?;
    let user = System.user_by_id(uid);
    let mut groups = match &user {
        Some(user) => System.groups(user)?,
        None => Vec::new(),
    };
    let gid = match (group, &user) {
        (Some(group), _) => bu_privilege::gid(&System, OsStr::from_bytes(group))
            .map_err(|_| bad("cannot find group", group))?,
        (None, Some(user)) => user.gid,
        (None, None) => return Err(bad("no group is known for user", name)),
    };
    // A group that is named takes the place of the user's own ones.
    if group.is_some() {
        groups = vec![gid];
    }
    let name = user.map_or_else(|| name.to_vec(), |user| user.name.into_encoded_bytes());
    Ok(Account { name, uid, gid, groups })
}

/// The rights to set the clock and to open port 123.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const KEPT: u64 = 1 << 25 | 1 << 10;

/// Move into the jail, and become the account but for the two rights that the
/// daemon needs.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub(super) fn confine(jail: Option<&OsStr>, account: Option<&Account>) -> io::Result<()> {
    use bu_sys::privilege::{capabilities, keep_capabilities, set_capabilities, Capabilities};
    let told = |what: &str, e: io::Error| {
        io::Error::other(format!("{what}: {}", bu_diag::file_error(&e)))
    };
    if let Some(jail) = jail {
        let name = bu_quote::locale(jail);
        let path = std::ffi::CString::new(jail.as_bytes())?;
        bu_sys::process::chroot(&path)
            .and_then(|()| std::env::set_current_dir("/"))
            .map_err(|e| told(&format!("cannot change the root to {name}"), e))?;
    }
    let Some(account) = account else { return Ok(()) };
    keep_capabilities(true).map_err(|e| told("cannot keep the right to set the clock", e))?;
    bu_sys::process::take_account_groups(&account.name, account.gid, &account.groups)
        .and_then(|()| bu_sys::process::setgid(account.gid))
        .and_then(|()| bu_sys::process::setuid(account.uid))
        .map_err(|e| told("cannot change to the account of -u", e))?;
    let kept = capabilities()?.permitted & KEPT;
    let sets = Capabilities { effective: kept, permitted: kept, inheritable: 0 };
    set_capabilities(sets).map_err(|e| told("cannot keep the right to set the clock", e))
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub(super) fn confine(_: Option<&OsStr>, _: Option<&Account>) -> io::Result<()> {
    Ok(())
}

/// Run ahead of other programs: first in, first out with this priority.
pub(super) fn hurry(priority: Option<i32>) -> io::Result<()> {
    use bu_sys::{klog, process::Scope};
    const FIFO: u32 = 1;
    let real = match priority {
        Some(priority) => Ok(priority),
        None => klog::sched_priority_range(FIFO).map(|(_, most)| most),
    };
    let done = real.and_then(|priority| klog::sched_setscheduler(0, FIFO, priority));
    match done {
        // Without such a scheduler, be as little nice as can be.
        Err(_) if priority.is_none() => bu_sys::process::setpriority(Scope::Process, 0, -20),
        done => done,
    }
}
