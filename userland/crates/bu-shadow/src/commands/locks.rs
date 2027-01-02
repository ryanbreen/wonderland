//! The record lock serializes native writers. The journal links a private PID
//! file into the four shadow lock names, so an interrupted acquisition can
//! be undone without unlinking another writer's lock.
use super::*;
use ac::journal::{no_hook, open, reclaim};

pub(super) fn write(root: &Path, old: &Db, op: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let operate = || {
        let _lock = ac::Lock::acquire_prefix(root)?;
        locked(root, |dir| {
            if Db::load(root)? != *old {
                return Err("account database changed".into());
            }
            op(dir)
        })
    };
    cleanup::journaled(root, operate)
}

/// Under .pwd.lock, take the lock of each database, and end the journal of what
/// `op` does. It gets the private directory.
pub fn locked(root: &Path, op: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let opened = open(root, &mut no_hook).map_err(Failure::from);
    let result = opened.and_then(|dir| op(&dir));
    // This keeps a committed set, and puts back the files of any other.
    match (result, reclaim(root, &mut no_hook)) {
        (Err(why), Err(kept)) => Err(why.said(|why| text!("%s; %s", why, kept).into())),
        (result, ended) => result.and(ended.map_err(Failure::from)),
    }
}
