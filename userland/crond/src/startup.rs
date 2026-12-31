//! What has to run once after a start of the system, in a file that only root can read.
//!
//! The file only grows, by whole lines, until nothing waits any more. So a daemon that is
//! started again goes on where the last one ended: a table that could not be read is still
//! waited for, and a job whose start is noted does not start a second time.
//!
//! The daemon has all of it in memory too, so a disk that is full keeps no job from its start.
//! What the file lacks is added once there is room. Only the daemon writes: a worker asks it
//! before each start.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
};

/// A file that can lack what belongs there, and what the log was told of that last. It is told
/// once, and again when it changes.
pub struct Fault {
    program: &'static str,
    path: &'static str,
    told: Option<String>,
}

impl Fault {
    pub fn new(program: &'static str, path: &'static str) -> Self {
        Self { program, path, told: None }
    }
    pub fn tell(&mut self, done: io::Result<()>) {
        let now = done.err().map(|e| format!("{}: {}", self.path, bu_diag::file_error(&e)));
        if now != self.told {
            let text = match &now {
                Some(why) => format!("(CRON) error ({why})"),
                None => format!("(CRON) INFO ({} is written again)", self.path),
            };
            crate::log(self.program, text.as_bytes());
            self.told = now;
        }
    }
}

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

pub struct Notes {
    path: PathBuf,
    file: Option<File>,
    text: Vec<u8>,
    /// So much of the text is in the file.
    kept: usize,
    fault: Fault,
    /// The file stays as it is.
    test: bool,
}

impl Notes {
    /// The notes of this start of the system, or new ones in which `first` waits. Those of an
    /// `earlier` start do not count. A `test` only reads them.
    pub fn open(path: &Path, first: &[Item], earlier: bool, fault: Fault, test: bool) -> Self {
        let mut notes = Self { path: path.to_owned(), file: None, text: Vec::new(), kept: 0, fault, test };
        let found = Self::options().write(!test).open(path).and_then(|mut file| {
            if !earlier {
                file.read_to_end(&mut notes.text)?;
            }
            Ok(file)
        });
        match found {
            Ok(file) => notes.file = Some(file),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => notes.fault.tell(Err(e)),
        }
        // A disk without room can have the first part of a line.
        let whole = notes.text.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
        notes.text.truncate(whole);
        notes.kept = whole;
        if whole == 0 {
            notes.add(first.iter().map(|item| item.line("wait")));
        }
        notes
    }

    fn options() -> std::fs::OpenOptions {
        let mut options = File::options();
        options.read(true).write(true).custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
        options
    }

    fn add(&mut self, lines: impl Iterator<Item = Vec<u8>>) {
        for line in lines {
            self.text.extend(line);
            self.text.push(b'\n');
        }
        self.write();
    }

    /// Bring the file up to date, as far as there is room.
    pub fn write(&mut self) {
        let done = self.try_write();
        self.fault.tell(done);
    }

    fn try_write(&mut self) -> io::Result<()> {
        if self.kept == self.text.len() || self.test {
            return Ok(());
        }
        let file = match &mut self.file {
            Some(file) => file,
            none => none.insert(Self::options().create(true).mode(0o600).open(&self.path)?),
        };
        // What an attempt without enough room left there, or an earlier start of the system.
        if file.metadata()?.len() != self.kept as u64 {
            file.set_len(self.kept as u64)?;
        }
        file.write_all_at(&self.text[self.kept..], self.kept as u64)?;
        self.kept = self.text.len();
        Ok(())
    }

    /// What nobody has done yet, in the order in which it was found.
    pub fn waiting(&self) -> Vec<Item> {
        let mut found = Vec::new();
        for line in self.text.split(|&b| b == b'\n') {
            let fields: Vec<_> = line.split(|&b| b == 0).map(OsStr::from_bytes).collect();
            match fields[..] {
                [what, path, user] if what == "wait" => found.push(Item::new(path, user)),
                [what, path, user] if what == "done" => found.retain(|item| *item != Item::new(path, user)),
                _ => (),
            }
        }
        found
    }

    /// Nothing is left to do for the item but what it led to.
    pub fn done(&mut self, item: &Item, found: &[Item]) {
        let more = found.iter().map(|item| item.line("wait"));
        self.add(more.chain([item.line("done")]));
    }

    /// Note the start of a job, which its worker names by its text and by how many before it in
    /// the table have the same. The answer is false if it is noted already.
    fn claim(&mut self, item: &Item, job: &[u8]) -> bool {
        let line = [&item.line("job")[..], job].join(&0);
        let new = !self.text.split(|&b| b == b'\n').any(|noted| noted == line);
        if new {
            self.add([line].into_iter());
        }
        new
    }
}

/// Listen to the worker of an item until it ends. It names each job before its start and waits for
/// the answer, and an empty line says that it has seen to all of them.
pub fn hear(notes: &Mutex<Notes>, item: &Item, from: impl Read, mut to: impl Write) {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    while from.read_until(b'\n', &mut line).is_ok() && line.pop() == Some(b'\n') {
        let start = {
            let mut notes = notes.lock().unwrap_or_else(|e| e.into_inner());
            if line.is_empty() {
                notes.done(item, &[]);
            }
            !line.is_empty() && notes.claim(item, &line)
        };
        if to.write_all(if start { b"y" } else { b"n" }).is_err() {
            break;
        }
        line.clear();
    }
}

/// Ask the daemon whether to start a job, or tell it with an empty one that none is left. An error
/// means that it has ended: the next one sees to what has not started.
pub fn ask(job: &[u8]) -> io::Result<bool> {
    let mut out = io::stdout();
    out.write_all(&[job, b"\n"].concat())?;
    out.flush()?;
    let mut answer = [0];
    io::stdin().read_exact(&mut answer)?;
    Ok(answer == *b"y")
}

#[test]
fn a_second_daemon_goes_on_where_the_first_ended() {
    let path = std::env::temp_dir().join(format!("crond-notes-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let [table, folder] = ["/etc/crontab", "/etc/cron.d"].map(|path| Item::new(path, ""));
    let first = [table.clone(), folder.clone()];
    let open = || Notes::open(&path, &first, false, Fault::new("cron", "notes"), false);
    let mut notes = open();
    assert_eq!(notes.waiting(), first);
    // The table has jobs of one account. The first of them starts, and the daemon ends.
    let own = Item::new("/etc/crontab", "ann");
    notes.done(&table, std::slice::from_ref(&own));
    assert!(notes.claim(&own, b"0\0echo a"));
    drop(notes);
    // The disk was full in the middle of a line.
    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(b"done\0/etc/cr").unwrap();
    let mut notes = open();
    assert_eq!(notes.waiting(), [folder.clone(), own.clone()]);
    assert!(!notes.claim(&own, b"0\0echo a"));
    // The same line a second time in the table is a job of its own.
    assert!(notes.claim(&own, b"1\0echo a"));
    assert!(notes.claim(&own, b"0\0echo b"));
    notes.done(&own, &[]);
    notes.done(&folder, &[]);
    assert_eq!(notes.waiting(), []);
    assert_eq!(open().waiting(), []);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn notes_that_cannot_be_written_count_and_are_written_later() {
    let folder = std::env::temp_dir().join(format!("crond-no-notes-{}", std::process::id()));
    let own = Item::new("/etc/crontab", "ann");
    let open = || {
        let first = std::slice::from_ref(&own);
        Notes::open(&folder.join("notes"), first, false, Fault::new("cron", "notes"), false)
    };
    let notes = Mutex::new(open());
    let mut answers = Vec::new();
    hear(&notes, &own, &b"0\0echo a\n0\0echo a\n1\0echo a\n"[..], &mut answers);
    assert_eq!(answers, b"yny");
    let mut notes = notes.into_inner().unwrap();
    assert!(notes.fault.told.is_some());
    assert_eq!(notes.waiting(), std::slice::from_ref(&own));
    std::fs::create_dir(&folder).unwrap();
    notes.write();
    assert!(notes.fault.told.is_none());
    let mut next = open();
    assert!(!next.claim(&own, b"1\0echo a") && next.claim(&own, b"2\0echo a"));
    std::fs::remove_dir_all(folder).unwrap();
}
