//! --poll: what was mounted, unmounted, moved, and changed since the last look.
use crate::Failure;
use bu_mount::Mount;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    time::Duration,
};

pub const ACTIONS: [&str; 4] = ["mount", "umount", "remount", "move"];

/// The actions that a list asks for, or all where it is empty.
pub fn actions(list: Option<&OsStr>) -> Result<Vec<&'static str>, Failure> {
    let list = list.unwrap_or_default().as_bytes();
    if list.is_empty() {
        return Ok(ACTIONS.to_vec());
    }
    let words = list.split(|&b| b == b',').map(|word| {
        let known = ACTIONS.into_iter().find(|name| name.as_bytes() == word);
        known.ok_or_else(|| Some([b"unknown action: ", word].concat()))
    });
    words.collect()
}

/// One thing that happened to a mount.
#[derive(Debug, PartialEq)]
pub struct Event {
    pub action: &'static str,
    /// Its row in the old table and in the new one.
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// How two tables differ: what is new or changed in the order of the new table, after what
/// is gone in the order of the old one.
pub fn differences(old: &[Mount], new: &[Mount]) -> Vec<Event> {
    // The kernel uses a number again soon. A table without numbers has only names.
    type Key<'a> = (Option<u64>, Option<(u64, u64)>, &'a OsStr, &'a OsStr);
    fn key(m: &Mount) -> Key<'_> {
        let name = if m.id.is_some() {
            OsStr::new("")
        } else {
            &m.target
        };
        (m.id, m.device, &m.source, name)
    }
    let mut before = HashMap::<_, Vec<usize>>::new();
    for (i, m) in old.iter().enumerate().rev() {
        before.entry(key(m)).or_default().push(i);
    }
    let mut kept = HashSet::new();
    let mut events = Vec::new();
    for (i, m) in new.iter().enumerate() {
        let was = before.get_mut(&key(m)).and_then(Vec::pop);
        kept.extend(was);
        let mut push = |action| {
            events.push(Event {
                action,
                old: was,
                new: Some(i),
            })
        };
        match was.map(|was| &old[was]) {
            None => push("mount"),
            Some(was) => {
                if was.target != m.target {
                    push("move");
                }
                if was.options != m.options {
                    push("remount");
                }
            }
        }
    }
    let gone = (0..old.len()).filter(|i| !kept.contains(i));
    let gone = gone.map(|i| Event {
        action: "umount",
        old: Some(i),
        new: None,
    });
    gone.chain(events).collect()
}

/// Wait until the table may have changed, or for `limit`.
pub fn wait(table: Option<&File>, limit: Option<Duration>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(table) = table {
        use std::os::fd::AsFd;
        // proc_pid_mountinfo(5) cannot be written, and a change is an error to poll(2). A
        // file that can be written at once is not the kernel's.
        let limit = limit.map_or(-1, |limit| {
            i32::try_from(limit.as_millis()).unwrap_or(i32::MAX)
        });
        match bu_sys::terminal::poll_output(table.as_fd(), limit) {
            Ok(true) => {}
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => return Ok(()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = table;
    // Without word from the kernel, look at the table each second.
    const LOOK: Duration = Duration::from_secs(1);
    std::thread::sleep(limit.unwrap_or(LOOK).min(LOOK));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_between_two_tables() {
        let parse = |text: &str| bu_mount::parse(text.as_bytes(), true).unwrap();
        let old = parse(
            "1 0 0:1 / / rw - ext4 /dev/a rw\n\
             2 1 0:2 / /two rw - tmpfs two rw\n\
             3 1 0:3 / /three rw - tmpfs three rw\n\
             4 1 0:4 / /four rw - tmpfs four rw\n",
        );
        // The number 2 was given to another mount.
        let new = parse(
            "1 0 0:1 / / rw - ext4 /dev/a rw\n\
             2 1 0:5 / /two rw - tmpfs five rw\n\
             4 1 0:4 / /moved ro - tmpfs four rw\n",
        );
        let event = |action, old, new| Event { action, old, new };
        let expected = [
            event("umount", Some(1), None),
            event("umount", Some(2), None),
            event("mount", None, Some(1)),
            event("move", Some(3), Some(2)),
            event("remount", Some(3), Some(2)),
        ];
        assert_eq!(differences(&old, &new), expected);
        assert_eq!(differences(&old, &old), []);
    }

    #[test]
    fn lists_of_actions() {
        assert_eq!(actions(None).unwrap(), ACTIONS);
        assert_eq!(
            actions(Some(OsStr::new("move,mount"))).unwrap(),
            ["move", "mount"]
        );
        let bad = actions(Some(OsStr::new("mount,=x"))).unwrap_err();
        assert_eq!(bad.unwrap(), b"unknown action: =x");
    }
}
