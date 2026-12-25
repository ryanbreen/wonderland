//! The names of accounts, for a program that lists many files and then ends.
use std::{cell::RefCell, collections::HashMap, ffi::OsString, io};

/// The answers so far. Each question reads the whole database, and the files of
/// a directory have few owners. A question that failed is asked again.
#[derive(Default)]
struct Known(RefCell<HashMap<u32, Option<OsString>>>);
impl Known {
    fn name(
        &self,
        id: u32,
        find: impl FnOnce(u32) -> io::Result<Option<OsString>>,
    ) -> Option<OsString> {
        if let Some(name) = self.0.borrow().get(&id) {
            return name.clone();
        }
        let name = find(id).ok()?;
        self.0.borrow_mut().insert(id, name.clone());
        name
    }
}
thread_local! {
    static OWNERS: Known = Known::default();
    static GROUPS: Known = Known::default();
}

/// The name of a user, as it was when this thread first got an answer.
pub fn listed_owner(uid: u32) -> Option<OsString> {
    OWNERS.with(|known| known.name(uid, crate::find_owner))
}
/// The name of a group, as it was when this thread first got an answer.
pub fn listed_group(gid: u32) -> Option<OsString> {
    GROUPS.with(|known| known.name(gid, crate::find_group))
}

#[test]
fn a_failure_is_no_answer() {
    let known = Known::default();
    let failed = |_| Err(io::ErrorKind::ConnectionRefused.into());
    let named = |_| Ok(Some("someone".into()));
    assert_eq!(known.name(1, failed), None);
    assert_eq!(known.name(1, named), Some("someone".into()));
    assert_eq!(known.name(1, failed), Some("someone".into()));
    assert_eq!(known.name(2, |_| Ok(None)), None);
    assert_eq!(known.name(2, named), None);
}
