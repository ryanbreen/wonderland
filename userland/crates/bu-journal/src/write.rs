//! The one writer of the journal, which is syslogd.
use crate::{
    line,
    record::{self, Record, STARTS},
};
use bu_time::Zone;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A file takes no more entries at this size.
pub const FILE: u64 = 4 << 20;
/// What all files together have at most, whether packed or not. The oldest ones go first.
pub const ALL: u64 = 64 << 20;
/// How long to wait before another attempt to begin a file.
const PAUSE: Duration = Duration::from_secs(1);
/// The group that may read the logs.
const READERS: &[u8] = b"adm";
/// The logs that syslogd wrote before there was a journal.
const OLD: [&str; 2] = ["syslog", "auth.log"];

struct Live {
    file: File,
    first: u64,
    size: u64,
}

pub struct Writer {
    folder: PathBuf,
    /// Where the logs from before the journal are, if they are to come into it.
    old: Option<PathBuf>,
    boot: Option<String>,
    sync: bool,
    pub(crate) limits: (u64, u64),
    live: Option<Live>,
    next: u64,
    starts: Vec<(String, u64)>,
    /// Entries that could not be written since the last one that was.
    missing: u64,
    failed: Option<(Instant, io::ErrorKind, String)>,
}

/// Seconds since 1970 and the time since the start, both in microseconds.
fn clocks() -> (Option<i64>, Option<i64>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let since = bu_sys::klog::monotonic();
    let since = since.map(|t| t.tv_sec * 1_000_000 + t.tv_nsec / 1000);
    (now.ok().map(|t| t.as_micros() as i64), since.ok())
}

/// What a file has: the number of its last entry, and whether all of it is entries.
struct Scan {
    last: Option<u64>,
    clean: bool,
    empty: bool,
}

impl Writer {
    /// A journal in this folder, which is made with the first entry.
    pub fn new(folder: &Path, old: Option<&Path>, boot: Option<String>, sync: bool) -> Self {
        Self {
            folder: folder.into(),
            old: old.map(Path::to_owned),
            boot: boot.filter(|id| line::is_id(id)),
            sync,
            limits: (FILE, ALL),
            live: None,
            next: 1,
            starts: Vec::new(),
            missing: 0,
            failed: None,
        }
    }

    /// Give an entry its number, its times, and its boot, and write it. After an error the next entry that can be
    /// written comes with one that tells how many are missing.
    pub fn put(&mut self, entry: Record<'_>) -> io::Result<()> {
        let result = self.ready().and_then(|()| self.append(entry));
        if let Err(e) = &result {
            self.missing += 1;
            let reason = bu_sys::errno::reason(e).to_string();
            let at = self.failed.take().map_or_else(Instant::now, |(at, ..)| at);
            self.failed = Some((at, e.kind(), reason));
        } else {
            self.failed = None;
        }
        result
    }

    fn append(&mut self, entry: Record<'_>) -> io::Result<()> {
        let (at, since) = clocks();
        let boot = self.boot.clone();
        let entry = Record {
            number: self.next,
            at,
            since,
            boot: boot.as_deref(),
            ..entry
        };
        let mut data = Vec::new();
        let mut number = self.next;
        if self.missing > 0 {
            let why = self.failed.as_ref().map_or("", |(_, _, why)| why);
            let (count, end) = (
                self.missing,
                if self.missing == 1 { " is" } else { "s are" },
            );
            let text =
                format!("{count} message{end} missing here, which could not be written: {why}");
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
        let Some(live) = &mut self.live else {
            return Err(io::ErrorKind::NotFound.into());
        };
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
        if let Some(boot) = boot.filter(|boot| self.starts.last().is_none_or(|(id, _)| id != boot))
        {
            self.starts.push((boot, self.next));
            self.starts
                .drain(..self.starts.len().saturating_sub(STARTS));
        }
        self.next = number + 1;
        self.missing = 0;
        Ok(())
    }

    /// Have a file with room. One that somebody removed is not written anymore.
    fn ready(&mut self) -> io::Result<()> {
        let there = |live: &Live| {
            let here = live.file.metadata();
            let named = fs::symlink_metadata(record::path(&self.folder, live.first));
            here.ok()
                .zip(named.ok())
                .is_some_and(|(a, b)| a.ino() == b.ino() && a.dev() == b.dev())
        };
        if !self.live.as_ref().is_some_and(there) {
            self.live = None;
            if let Some((at, kind, why)) = &self.failed {
                if at.elapsed() < PAUSE {
                    return Err(io::Error::new(*kind, why.clone()));
                }
                self.failed = Some((Instant::now(), *kind, why.clone()));
            }
            self.open()?;
        }
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.size >= self.limits.0)
        {
            // Without room for another file the last one goes on.
            let begun = self.begin();
            if self.live.is_none() {
                return begun;
            }
        }
        Ok(())
    }

    /// Go on with the newest file, or begin one.
    fn open(&mut self) -> io::Result<()> {
        self.folder()?;
        let files = record::files(&self.folder)?;
        let Some((first, path)) = files.last() else {
            if let Some(old) = self.old.clone() {
                self.import(&old)?;
            }
            return self.begin();
        };
        let scan = self.scan(path)?;
        let used = if scan.empty { 0 } else { *first };
        self.next = self.next.max(scan.last.unwrap_or(used) + 1);
        let (plain, meta) = (
            record::path(&self.folder, *first),
            fs::symlink_metadata(path)?,
        );
        let ours =
            |mode| meta.is_file() && mode & 0o7777 == 0o640 && meta.uid() == bu_sys::user_ids().1;
        if *first > 0
            && *path == plain
            && scan.clean
            && meta.len() < self.limits.0
            && ours(meta.mode())
        {
            let mut options = OpenOptions::new();
            options
                .append(true)
                .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
            let file = options.open(path)?;
            self.live = Some(Live {
                file,
                first: *first,
                size: meta.len(),
            });
            return Ok(());
        }
        self.begin()
    }

    /// Only root and the group adm see the journal, whatever was here before.
    fn folder(&self) -> io::Result<()> {
        let made = fs::DirBuilder::new().mode(0o750).create(&self.folder);
        made.or_else(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(e)
            }
        })?;
        let meta = fs::symlink_metadata(&self.folder)?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let folder = File::open(&self.folder)?;
        if meta.mode() & 0o7777 != 0o750 {
            folder.set_permissions(fs::Permissions::from_mode(0o750))?;
        }
        give(&folder)
    }

    fn scan(&mut self, path: &Path) -> io::Result<Scan> {
        let mut scan = Scan {
            last: None,
            clean: true,
            empty: true,
        };
        let mut top = true;
        let mut starts = Vec::new();
        crate::each_line(path, 0, &mut |line, whole| {
            let known = if std::mem::take(&mut top) {
                record::starts(line)
            } else {
                None
            };
            if let Some(known) = known {
                starts = known;
                return true;
            }
            scan.empty = false;
            let Some(record) = Record::decode(line).filter(|_| whole) else {
                scan.clean = false;
                return true;
            };
            scan.last = scan.last.max(Some(record.number));
            if let Some(boot) = record
                .boot
                .filter(|id| starts.last().is_none_or(|(last, _)| last != id))
            {
                starts.push((boot.into(), record.number));
            }
            true
        })?;
        self.starts = starts;
        Ok(scan)
    }

    /// Begin a file with the next number, and remove the oldest ones that are over the limit.
    fn begin(&mut self) -> io::Result<()> {
        let path = record::path(&self.folder, self.next);
        let (file, size) = self.create(&path, &[])?;
        self.live = Some(Live {
            file,
            first: self.next,
            size,
        });
        // What cannot be removed now is with the next file.
        let _ = self.prune();
        Ok(())
    }

    fn prune(&self) -> io::Result<()> {
        let mut files = Vec::new();
        for (first, path) in record::files(&self.folder)? {
            files.push((
                fs::symlink_metadata(&path).map_or(0, |m| m.len()),
                first,
                path,
            ));
        }
        let mut all: u64 = files.iter().map(|(size, ..)| size).sum();
        for (size, first, path) in files {
            if all + self.limits.0 <= self.limits.1 || first >= self.next {
                break;
            }
            fs::remove_file(&path)?;
            all -= size;
        }
        Ok(())
    }

    /// Make a file with a header and these lines. It is new: one that is there has no entry, as the number is new.
    fn create(&self, path: &Path, lines: &[u8]) -> io::Result<(File, u64)> {
        let mut options = OpenOptions::new();
        options.append(true).create_new(true).mode(0o640);
        let mut file = match options.open(path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                fs::remove_file(path)?;
                options.open(path)?
            }
            file => file?,
        };
        let data = [record::header(&self.starts).as_bytes(), lines].concat();
        let ready = file
            .set_permissions(fs::Permissions::from_mode(0o640))
            .and_then(|()| give(&file));
        if let Err(e) = ready.and_then(|()| file.write_all(&data)) {
            fs::remove_file(path)?;
            return Err(e);
        }
        Ok((file, data.len() as u64))
    }

    /// Bring the lines of the old logs into a file of their own before the first entry. They have no number, no boot,
    /// and no sender. Each log keeps its order, and the times of both only say which line of the two comes next.
    fn import(&self, logs: &Path) -> io::Result<()> {
        let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        let mut both = Vec::new();
        for name in OLD {
            let mut lines = Vec::new();
            for path in (0..10).rev().flat_map(|age| {
                let plain = if age == 0 {
                    name.to_owned()
                } else {
                    format!("{name}.{age}")
                };
                [format!("{plain}.gz"), plain]
            }) {
                let path = logs.join(path);
                let changed = fs::metadata(&path).map_or(0, |meta| meta.mtime() * 1_000_000);
                let mut last = 0;
                // One that cannot be read is where it was. The others come without it.
                let _ = crate::each_line(&path, 0, &mut |line, _| {
                    let found = line::system(line, &zone, changed);
                    last = found.at.unwrap_or(last);
                    let mut data = Vec::new();
                    let record = Record {
                        at: found.at,
                        priority: found.priority,
                        host: found.host.as_deref().unwrap_or_default(),
                        tag: &found.tag,
                        tag_pid: found.pid,
                        text: &found.text,
                        ..Record::default()
                    };
                    record.encode(&mut data);
                    lines.push((last, data));
                    true
                });
            }
            both.push(lines.into_iter().peekable());
        }
        let mut data = Vec::new();
        while let Some(next) = (0..both.len())
            .filter_map(|log| both[log].peek().map(|(at, _)| (*at, log)))
            .min()
            .and_then(|(_, log)| both[log].next())
        {
            data.extend(next.1);
        }
        if data.is_empty() {
            return Ok(());
        }
        let staged = self.folder.join(".messages.new");
        self.create(&staged, &data)?;
        fs::rename(staged, record::path(&self.folder, 0))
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
