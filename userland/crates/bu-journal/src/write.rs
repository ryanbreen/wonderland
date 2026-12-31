//! The one writer of the journal, which is syslogd.
use crate::{
    line,
    record::{self, Record},
    Source,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A file has at most so many bytes.
pub const FILE: u64 = 4 << 20;
/// What all files together have at most. The oldest ones go first.
pub const ALL: u64 = 64 << 20;
/// A file counts as this part of a full one at least, so that there are never more than 1024.
const LEAST: u64 = 64;
/// How long to wait before another attempt to begin a file.
const PAUSE: Duration = Duration::from_secs(1);
/// The group that may read the logs.
const READERS: &[u8] = b"adm";

struct Live {
    file: File,
    first: u64,
    size: u64,
}

pub struct Writer {
    folder: PathBuf,
    boot: Option<String>,
    sync: bool,
    pub(crate) limits: (u64, u64),
    /// The folder, for as long as nobody else may write there.
    lock: Option<File>,
    live: Option<Live>,
    next: u64,
    /// Entries that could not be written since the last one that was, and why.
    missing: u64,
    failed: Option<(io::ErrorKind, String)>,
    /// When a file was begun, or could not be.
    tried: Option<Instant>,
}

/// Seconds since 1970 and the time since the start, both in microseconds.
fn clocks() -> (Option<i64>, Option<i64>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let since = bu_sys::klog::monotonic();
    let since = since.map(|t| t.tv_sec * 1_000_000 + t.tv_nsec / 1000);
    (now.ok().map(|t| t.as_micros() as i64), since.ok())
}

/// Whether this is still what the name stands for.
fn is_at(file: &File, path: &Path) -> bool {
    let both = file.metadata().ok().zip(fs::symlink_metadata(path).ok());
    both.is_some_and(|(a, b)| a.ino() == b.ino() && a.dev() == b.dev())
}

impl Writer {
    /// A journal in this folder, which is made with the first entry.
    pub fn new(folder: &Path, boot: Option<String>, sync: bool) -> Self {
        Self {
            folder: folder.into(),
            boot: boot.filter(|id| line::is_id(id)),
            sync,
            limits: (FILE, ALL),
            lock: None,
            live: None,
            next: 1,
            missing: 0,
            failed: None,
            tried: None,
        }
    }

    /// Begin a new file with the next entry, unless this one has none yet.
    pub fn rotate(&mut self) {
        self.live = self.live.take().filter(|live| live.size == 0);
    }

    /// Give an entry its number, its times, and its boot, and write it. After an error the next entry that can be
    /// written comes with one that tells how many are missing.
    pub fn put(&mut self, entry: Record<'_>) -> io::Result<()> {
        let size = self.lines(entry).0.len() as u64;
        let result = self.ready(size).and_then(|()| self.append(entry));
        self.failed = result.as_ref().err().map(|e| {
            self.missing += 1;
            (e.kind(), bu_sys::errno::reason(e).to_string())
        });
        result
    }

    /// The entry as the file gets it, after one about those that are missing, and the number for the next one.
    fn lines(&self, entry: Record<'_>) -> (Vec<u8>, u64) {
        let (at, since) = clocks();
        let entry = Record {
            number: self.next,
            at,
            since,
            boot: self.boot.as_deref(),
            ..entry
        };
        let (mut data, mut number) = (Vec::new(), self.next);
        if self.missing > 0 {
            let why = self.failed.as_ref().map_or("", |(_, why)| why);
            let end = if self.missing == 1 { " is" } else { "s are" };
            let text = format!(
                "{} message{end} missing here, which could not be written: {why}",
                self.missing
            );
            let gap = Record {
                priority: Some(5 << 3 | 4),
                pid: Some(std::process::id()),
                uid: None,
                service: None,
                tag: b"syslogd",
                tag_pid: None,
                text: text.as_bytes(),
                ..entry
            };
            gap.encode(&mut data);
            number += 1;
        }
        Record { number, ..entry }.encode(&mut data);
        (data, number + 1)
    }

    fn append(&mut self, entry: Record<'_>) -> io::Result<()> {
        let (data, next) = self.lines(entry);
        let live = self.live.as_mut().ok_or(io::ErrorKind::NotFound)?;
        let mut written = live.file.write_all(&data);
        if self.sync {
            written = written.and_then(|()| live.file.sync_data());
        }
        if let Err(e) = written {
            // A part of a line would spoil the next one.
            if live.file.set_len(live.size).is_err() {
                self.live = None;
            }
            return Err(e);
        }
        live.size += data.len() as u64;
        (self.next, self.missing) = (next, 0);
        Ok(())
    }

    /// Have a file with room for so many bytes. One that somebody removed is not written anymore.
    fn ready(&mut self, more: u64) -> io::Result<()> {
        if self.live.as_ref().is_some_and(|live| {
            (live.size == 0 || live.size + more <= self.limits.0)
                && is_at(&live.file, &record::path(&self.folder, live.first))
        }) {
            return Ok(());
        }
        self.live = None;
        if let Some((kind, why)) = &self.failed {
            if self.tried.is_some_and(|at| at.elapsed() < PAUSE) {
                return Err(io::Error::new(*kind, why.clone()));
            }
        }
        self.tried = Some(Instant::now());
        self.begin()
    }

    /// Begin a file whose name is the next number, after the oldest ones have made room for it. It is a new one in
    /// any case, and the ones before it are never written again.
    fn begin(&mut self) -> io::Result<()> {
        self.own()?;
        let files = record::files(&self.folder)?;
        // What another syslogd wrote before this one, as far as it can be read.
        if let Some(&newest) = files.last().filter(|&&newest| newest >= self.next) {
            self.next = self.last(newest).saturating_add(1);
        }
        self.make_room(&files)?;
        let path = record::path(&self.folder, self.next);
        let mut options = OpenOptions::new();
        let file = options.append(true).create_new(true).mode(0o640);
        let file = file.open(&path)?;
        let ready = file.set_permissions(fs::Permissions::from_mode(0o640));
        if let Err(e) = ready.and_then(|()| give(&file)) {
            fs::remove_file(&path)?;
            return Err(e);
        }
        self.live = Some(Live {
            file,
            first: self.next,
            size: 0,
        });
        Ok(())
    }

    /// The greatest number that a file is known to have.
    fn last(&self, first: u64) -> u64 {
        let mut last = first;
        let path = record::path(&self.folder, first);
        if let Ok(file) = File::open(&path) {
            let _ = Source::new(file, &path).lines(&mut |line, _| {
                last = last.max(Record::decode(line).map_or(0, |record| record.number));
                true
            });
        }
        last
    }

    fn make_room(&self, files: &[u64]) -> io::Result<()> {
        let (one, most) = self.limits;
        let path = |first| record::path(&self.folder, first);
        let size = |&first| {
            let meta = fs::symlink_metadata(path(first));
            meta.map_or(0, |meta| meta.len()).max(one / LEAST)
        };
        let mut all = one + files.iter().map(size).sum::<u64>();
        for first in files {
            if all <= most {
                break;
            }
            all -= size(first);
            fs::remove_file(path(*first))?;
        }
        Ok(())
    }

    /// Have the folder, which only root and the group adm may see, and be the only one who writes there.
    fn own(&mut self) -> io::Result<()> {
        if self
            .lock
            .as_ref()
            .is_some_and(|lock| is_at(lock, &self.folder))
        {
            return Ok(());
        }
        self.lock = None;
        match fs::DirBuilder::new().mode(0o750).create(&self.folder) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        if !fs::symlink_metadata(&self.folder)?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let folder = File::open(&self.folder)?;
        bu_sys::lock_exclusive(folder.as_fd()).map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => io::Error::other("another syslogd writes this journal"),
            _ => e,
        })?;
        folder.set_permissions(fs::Permissions::from_mode(0o750))?;
        give(&folder)?;
        self.lock = Some(folder);
        Ok(())
    }
}

/// A file of the journal is root's and for the group of those who read logs. Only root can give it to them.
fn give(file: &File) -> io::Result<()> {
    if bu_sys::user_ids().1 != 0 {
        return Ok(());
    }
    let group = bu_sys::acl::group_id(READERS).unwrap_or(4);
    std::os::unix::fs::fchown(file, Some(0), Some(group))
}
