//! What has to run once after a start of the system, in a file that only root can read.
//!
//! The file only grows, by whole lines, until nothing waits any more. So a daemon that is
//! started again goes on where the last one ended: a table that could not be read is still
//! waited for, and a job whose start is noted does not start a second time.
use bu_sys::process::{flock, LOCK_EX, LOCK_UN};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// A folder or a system table, with no account, or an account's jobs of a table.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub user: OsString,
}

impl Item {
    pub fn new(path: impl Into<PathBuf>, user: impl Into<OsString>) -> Self {
        Self { path: path.into(), user: user.into() }
    }
    /// Neither part of it can have a zero byte.
    fn line(&self, what: &str) -> Vec<u8> {
        let (path, user) = (self.path.as_os_str().as_bytes(), self.user.as_bytes());
        [what.as_bytes(), path, user].join(&0)
    }
}

pub struct Notes(File);

impl Notes {
    /// The notes of this start of the system, or new ones in which `first` waits. Without
    /// `first` there have to be some.
    pub fn open(path: &Path, first: &[Item]) -> io::Result<Self> {
        let file = File::options()
            .read(true)
            .append(true)
            .create(!first.is_empty())
            .mode(0o600)
            .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32)
            .open(path)?;
        let notes = Self(file);
        notes.locked(|notes| match notes.text()?.is_empty() {
            true => notes.add(first.iter().map(|item| item.line("wait"))),
            false => Ok(()),
        })?;
        Ok(notes)
    }

    /// No other process reads or adds until `work` is done.
    fn locked<T>(&self, work: impl FnOnce(&Self) -> io::Result<T>) -> io::Result<T> {
        flock(self.0.as_fd(), LOCK_EX)?;
        let done = work(self);
        flock(self.0.as_fd(), LOCK_UN)?;
        done
    }

    fn text(&self) -> io::Result<Vec<u8>> {
        let mut text = Vec::new();
        let mut file = &self.0;
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut text)?;
        Ok(text)
    }

    /// Add all of the lines, or none.
    fn add(&self, lines: impl Iterator<Item = Vec<u8>>) -> io::Result<()> {
        let text: Vec<u8> = lines.flat_map(|line| [line, b"\n".to_vec()].concat()).collect();
        let length = self.0.metadata()?.len();
        (&self.0).write_all(&text).inspect_err(|_| {
            let _ = self.0.set_len(length);
        })
    }

    /// What nobody has done yet, in the order in which it was found.
    pub fn waiting(&self) -> io::Result<Vec<Item>> {
        let text = self.locked(Self::text)?;
        let mut found = Vec::new();
        for line in text.split(|&b| b == b'\n') {
            let fields: Vec<_> = line.split(|&b| b == 0).map(OsStr::from_bytes).collect();
            match fields[..] {
                [what, path, user] if what == "wait" => found.push(Item::new(path, user)),
                [what, path, user] if what == "done" => found.retain(|item| *item != Item::new(path, user)),
                _ => (),
            }
        }
        Ok(found)
    }

    /// Nothing is left to do for the item but what it led to.
    pub fn done(&self, item: &Item, found: &[Item]) -> io::Result<()> {
        let more = found.iter().map(|item| item.line("wait"));
        self.locked(|notes| notes.add(more.chain([item.line("done")])))
    }

    /// Note the start of a job, the `number`th with this text in its table. The answer is
    /// false if it is noted already.
    pub fn claim(&self, item: &Item, number: usize, job: &[u8]) -> io::Result<bool> {
        let line = [&item.line("job")[..], number.to_string().as_bytes(), job].join(&0);
        self.locked(|notes| {
            let new = !notes.text()?.split(|&b| b == b'\n').any(|noted| noted == line);
            if new {
                notes.add([line].into_iter())?;
            }
            Ok(new)
        })
    }
}

#[test]
fn a_second_daemon_goes_on_where_the_first_ended() {
    let path = std::env::temp_dir().join(format!("crond-notes-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let [table, folder] = ["/etc/crontab", "/etc/cron.d"].map(|path| Item::new(path, ""));
    let first = [table.clone(), folder.clone()];
    let notes = Notes::open(&path, &first).unwrap();
    assert_eq!(notes.waiting().unwrap(), first);
    // The table has jobs of one account. The first of them starts, and the daemon ends.
    let own = Item::new("/etc/crontab", "ann");
    notes.done(&table, std::slice::from_ref(&own)).unwrap();
    assert!(notes.claim(&own, 0, b"echo a").unwrap());
    drop(notes);
    let notes = Notes::open(&path, &first).unwrap();
    assert_eq!(notes.waiting().unwrap(), [folder.clone(), own.clone()]);
    assert!(!notes.claim(&own, 0, b"echo a").unwrap());
    // The same line a second time in the table is a job of its own.
    assert!(notes.claim(&own, 1, b"echo a").unwrap());
    assert!(notes.claim(&own, 0, b"echo b").unwrap());
    notes.done(&own, &[]).unwrap();
    notes.done(&folder, &[]).unwrap();
    assert_eq!(notes.waiting().unwrap(), []);
    std::fs::remove_file(path).unwrap();
}
