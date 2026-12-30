//! Which service a process belongs to: what init publishes says it, and never the process itself.
use crate::{below, Service, System, STATE};
use bu_proc::Proc;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// The first user who is a person. Services run as those before.
const PERSON: u32 = 1000;
/// More parents than any process of a service has.
const DEEP: usize = 64;

/// The main process of each service, read again when init publishes something new.
pub struct Owners {
    root: PathBuf,
    seen: Option<(u64, i64, i64)>,
    mains: Vec<(u32, String)>,
}

impl Owners {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            seen: None,
            mains: Vec::new(),
        }
    }

    fn refresh(&mut self) {
        let meta = std::fs::metadata(below(&self.root, STATE)).ok();
        let now = meta.map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec()));
        if now == self.seen {
            return;
        }
        // Without the record, the next message has another look.
        let system = System::read(&self.root).unwrap_or_default();
        self.seen = now.filter(|_| system.running);
        let main = |service: &Service| {
            let run = service.run.as_ref()?;
            Some((run.pid, service.name.clone())).filter(|(pid, _)| *pid > 0)
        };
        self.mains = system.services.iter().filter_map(main).collect();
    }

    fn main(&self, pid: u32) -> Option<&str> {
        let found = self.mains.iter().find(|(main, _)| *main == pid);
        found.map(|(_, name)| name.as_str())
    }

    /// The service whose main process this is, or whose main process started it, maybe through others. What a
    /// person runs is no part of the service that let the person in: a process of a person's or with a terminal is
    /// one of a session, and so is what it starts, also with sudo(8).
    pub fn of(&mut self, pid: u32, uid: u32) -> Option<String> {
        self.refresh();
        if self.mains.is_empty() {
            return None;
        }
        let proc = Proc::new(&*self.root);
        let person = |pid: u32| {
            let status = proc.status(pid).ok()?;
            let ids = std::str::from_utf8(status.get(b"Uid")?).ok()?;
            let ids: Option<Vec<u32>> = ids.split_whitespace().map(|id| id.parse().ok()).collect();
            ids?.into_iter().find(|&id| id >= PERSON).or(Some(0))
        };
        let mut people = vec![if uid >= PERSON { uid } else { 0 }];
        let mut at = pid;
        for _ in 0..DEEP {
            if let Some(name) = self.main(at) {
                // A service can run as a person, and then all of its processes may.
                let own = person(at)?;
                return people
                    .iter()
                    .all(|&uid| uid == 0 || uid == own)
                    .then(|| name.into());
            }
            let stat = proc
                .stat(at)
                .ok()
                .filter(|stat| stat.ppid > 1 && stat.tty == 0)?;
            people.push(person(at)?);
            at = stat.ppid;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_init_says_whose_a_process_is() {
        let root = std::env::temp_dir().join(format!("bu-service-owner-{}", std::process::id()));
        fs::create_dir_all(root.join("run/breenix")).unwrap();
        let state = "supervisor pid=1\nservice sshd state=running pid=20\nservice mine state=running pid=30\n";
        fs::write(below(&root, STATE), state).unwrap();
        // The process, its parent, its user, and its terminal.
        for (pid, parent, uid, tty) in [
            (20, 1, 0, 0),
            (21, 20, 0, 0),
            (22, 21, 1000, 0),
            (23, 22, 0, 0),
            (24, 21, 0, 0x8800),
            (25, 24, 0, 0),
            (30, 1, 1001, 0),
            (31, 30, 1001, 0),
            (40, 1, 0, 0),
        ] {
            let folder = root.join(format!("proc/{pid}"));
            fs::create_dir_all(&folder).unwrap();
            let rest = "-1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0";
            let stat = format!("{pid} (x) S {parent} {pid} {pid} {tty} {rest}\n");
            fs::write(folder.join("stat"), stat).unwrap();
            let status = format!("Name:\tx\nPid:\t{pid}\nUid:\t{uid}\t0\t0\t0\n");
            fs::write(folder.join("status"), status).unwrap();
        }
        let mut owners = Owners::new(&root);
        let mut of = |pid, uid| owners.of(pid, uid);
        let sshd = Some("sshd".to_owned());
        assert_eq!(
            (of(20, 0), of(21, 0), of(21, 105)),
            (sshd.clone(), sshd.clone(), sshd)
        );
        // A person's, one from sudo, one at a terminal, one that this one started, a stranger, and none.
        let sessions = [
            (22, 1000),
            (23, 0),
            (24, 0),
            (25, 0),
            (40, 0),
            (99, 0),
            (20, 1000),
        ];
        assert_eq!(
            sessions.map(|(pid, uid)| of(pid, uid)),
            sessions.map(|_| None)
        );
        assert_eq!((of(31, 1001), of(31, 1000)), (Some("mine".into()), None));
        fs::remove_dir_all(root).unwrap();
    }
}
