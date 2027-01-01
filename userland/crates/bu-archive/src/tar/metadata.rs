//! GNU tar manual 4.3.1 (overrides) and 8 (atime).
use super::*;
use bu_sys::Status;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::os::unix::ffi::OsStringExt;

#[derive(Default, PartialEq)]
pub(crate) enum Sort {
    #[default]
    None,
    Name,
    Inode,
}

#[derive(Default, PartialEq)]
enum Atime {
    #[default]
    Normal,
    Replace,
    System,
}

/// The names of the accounts asked for so far. Most files have the same few owners.
#[derive(Default)]
pub(crate) struct Known(RefCell<HashMap<(bool, u32), Vec<u8>>>);

impl Known {
    pub(crate) fn user(&self, id: u32) -> Vec<u8> {
        self.name(true, id, bu_sys::owner_name)
    }
    pub(crate) fn group(&self, id: u32) -> Vec<u8> {
        self.name(false, id, bu_sys::group_name)
    }
    fn name(&self, user: bool, id: u32, find: fn(u32) -> Option<OsString>) -> Vec<u8> {
        let mut known = self.0.borrow_mut();
        // An archive chooses the numbers, so it does not choose the memory.
        if known.len() == 4096 {
            known.clear();
        }
        known
            .entry((user, id))
            .or_insert_with(|| find(id).unwrap_or_default().into_vec())
            .clone()
    }
}

#[derive(Default)]
pub(crate) struct Settings {
    pub(crate) known: Known,
    owners: idmap::Map,
    groups: idmap::Map,
    owner: Option<Vec<u8>>,
    group: Option<Vec<u8>>,
    mode: Option<String>,
    date: Option<Vec<u8>>,
    time: Option<(i64, i64)>,
    clamp: bool,
    pub sort: Sort,
    atime: Atime,
    pub(crate) remove: bool,
    pub(super) pending: RefCell<remove::Removal>,
    own: RefCell<BTreeMap<Identity, (State, State)>>,
    pub raw: bool,
    pub(super) version: sparse::Version,
    pub pax: keywords::Keywords,
}

pub(crate) fn usage(message: &str) -> io::Error {
    io::Error::other(format!("{message}\n{}", blocking::hint()))
}

pub(crate) fn choice(value: &[u8], key: &str, values: &[&str]) -> Result<usize> {
    if let Some(index) = values.iter().position(|s| s.as_bytes() == value) {
        return Ok(index);
    }
    let mut found = values
        .iter()
        .enumerate()
        .filter(|(_, s)| s.as_bytes().starts_with(value));
    let first = found.next();
    let several = found.next().is_some();
    if let (Some((index, _)), false) = (first, several) {
        return Ok(index);
    }
    use bu_bytes::ByteSlice;
    let mut text = format!(
        "{} argument ‘{}’ for ‘--{key}’\nValid arguments are:",
        if several { "ambiguous" } else { "invalid" },
        value.diagnostic()
    );
    for item in values {
        text.push_str(&format!("\n  - ‘{item}’"));
    }
    Err(io::Error::other(text))
}

fn account(arg: &[u8], table: Table) -> Result<(Option<Vec<u8>>, Option<u32>)> {
    use bu_bytes::ByteSlice;
    let (name, id) = if let Some(pos) = arg.iter().position(|&c| c == b':') {
        (&arg[..pos], &arg[pos + 1..])
    } else if arg.iter().all(u8::is_ascii_digit) {
        (&[][..], arg)
    } else {
        (arg, &[][..])
    };
    let id = if !id.is_empty() {
        Some(digits(id, 10).and_then(number).map_err(|_| {
            io::Error::other(format!(
                "{}: Invalid owner or group ID\ntar: Error is not recoverable: exiting now",
                id.diagnostic()
            ))
        })?)
    } else {
        // Unknown names keep the source ID. Resolve a name only once per option.
        let n = extract::Accounts::default().resolve(table, name, extract::NOBODY).map_err(|why| {
            io::Error::other(format!("{why}\ntar: Error is not recoverable: exiting now"))
        })?;
        (n != extract::NOBODY).then_some(n)
    };
    Ok(((!name.is_empty()).then(|| name.to_vec()), id))
}

impl Options {
    pub(crate) fn metadata_option(&mut self, key: &[u8], arg: Vec<u8>) -> Result<()> {
        let m = &mut self.metadata;
        match key {
            b"owner-map" => m.owners = idmap::Map::read(&arg, Table::Users)?,
            b"group-map" => m.groups = idmap::Map::read(&arg, Table::Groups)?,
            b"owner" => (m.owner, self.uid) = account(&arg, Table::Users)?,
            b"group" => (m.group, self.gid) = account(&arg, Table::Groups)?,
            b"mode" => {
                m.mode = Some(String::from_utf8(arg).ok()
                    .filter(|s| chown::mode(s, 0, false, 0).is_some())
                    .ok_or_else(|| bad("Invalid mode given on option\ntar: Error is not recoverable: exiting now"))?);
            }
            b"mtime" => m.date = Some(arg),
            b"sort" => {
                m.sort = match choice(&arg, "sort", &["none", "name", "inode"])? {
                    0 => Sort::None,
                    1 => Sort::Name,
                    _ => Sort::Inode,
                }
            }
            b"pax-option" => m.pax.parse(&arg)?,
            b"hole-detection" => {
                m.raw = choice(&arg, "hole-detection", &["raw", "seek"])? == 0;
                self.sparse = true;
            }
            b"sparse-version" => {
                m.version = match arg.as_slice() {
                    b"0" | b"0.0" => sparse::Version::Zero,
                    b"0.1" => sparse::Version::Map,
                    b"1" | b"1.0" => sparse::Version::One,
                    _ => return Err(usage("Invalid sparse version value")),
                };
                self.sparse = true;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(crate) fn finish_metadata(&mut self) -> Result<()> {
        let m = &mut self.metadata;
        if let Some(date) = m.date.take() {
            m.time = Some(
                selection::parse_date(&date, "mtime", self.verbose)?.unwrap_or((-i64::MAX, 0)),
            );
        } else if m.clamp {
            return Err(usage("--clamp-mtime needs a date specified using --mtime"));
        }
        if m.pax.active && *self.format.get_or_insert(Format::Pax) != Format::Pax {
            return Err(usage("--pax-option can be used only on POSIX archives"));
        }
        if self.op == b'c' && self.sparse && matches!(self.format, Some(Format::Ustar | Format::V7))
        {
            return Err(usage("GNU features wanted on incompatible archive format"));
        }
        Ok(())
    }
}

impl Settings {
    pub(crate) fn clamp(&mut self) {
        self.clamp = true;
    }
    pub(crate) fn remove_files(&mut self) {
        self.remove = true;
    }
    pub(crate) fn preserve(&mut self, value: Option<&[u8]>) -> Result<()> {
        self.atime = match choice(
            value.unwrap_or(b"replace"),
            "atime-preserve",
            &["replace", "system"],
        )? {
            0 => Atime::Replace,
            _ => Atime::System,
        };
        Ok(())
    }

    pub(crate) fn apply(&self, e: &mut Entry, numeric: bool, source: &Status) -> Result<()> {
        if let Some(mode) = &self.mode {
            e.mode = e.kind()
                | chown::mode(mode, e.mode & 0o7777, e.kind() == DIR, 0)
                    .ok_or_else(|| bad("invalid mode"))?;
        }
        if let Some(t) = self.time {
            if !self.clamp || e.mtime > t {
                e.own_time = Some(e.mtime);
                e.mtime = t;
            }
        }
        let owner = self.owners.translate(source.st_uid, &mut e.uid, &self.owner);
        let group = self.groups.translate(source.st_gid, &mut e.gid, &self.group);
        if !numeric {
            e.user = owner.unwrap_or_else(|| self.known.user(e.uid));
            e.group = group.unwrap_or_else(|| self.known.group(e.gid));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn prepare_reads(&self) -> Result<()> {
        if self.atime == Atime::System {
            bu_sys::disable_atime_updates()?;
        }
        Ok(())
    }

    /// Open a file, or only a folder, to read it.
    pub(crate) fn open(&self, at: bu_sys::Entry, follow: bool, directory: bool) -> Result<File> {
        #[cfg(not(target_os = "macos"))]
        if self.atime == Atime::System {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            return at.open_read_unseen(follow, directory);
            #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
            return Err(bad("system atime preservation is unavailable"));
        }
        at.open_read(follow, directory)
    }

    pub(crate) fn sets_atime(&self) -> bool {
        self.atime == Atime::Replace
    }

    pub(crate) fn restore(&self, file: &File, m: &Metadata) -> Result<()> {
        if self.atime == Atime::Replace {
            // Use the open descriptor in case the path changed during the read.
            #[cfg(target_os = "breenix")]
            {
                use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
                // utimensat(2), UTIME_OMIT, as in touch. Preserve concurrent writes.
                const OMIT: (i64, i64) = (0, 0x3fff_fffe);
                bu_sys::datetime::set_fd_times(
                    file.as_raw_fd(),
                    (m.atime(), m.atime_nsec()),
                    OMIT,
                )?;
            }
            #[cfg(not(target_os = "breenix"))]
            file.set_times(std::fs::FileTimes::new().set_accessed(m.accessed()?))?;
        }
        Ok(())
    }

    /// The state that a file was found in. What tar itself did to its status does not count.
    pub(crate) fn found(&self, m: &Status) -> State {
        let now = State::of(m);
        match self.own.borrow().get(&(m.st_dev, m.st_ino)) {
            Some(&(first, last)) if last == now => first,
            _ => now,
        }
    }

    /// Note that tar changed the status of a file: it set the access time back, or removed
    /// another name.
    pub(crate) fn touched(&self, was: &Status, now: &Status) {
        let id = (now.st_dev, now.st_ino);
        let (first, last) = (self.found(was), State::of(now));
        if (was.st_dev, was.st_ino) == id && first.data() == last.data() {
            self.own.borrow_mut().insert(id, (first, last));
        }
    }

    /// Queue a file for removal. `state` is that of the file which the archive has for it.
    pub(crate) fn remember(&self, way: &mut way::Way, spot: &way::Spot, m: &Status, state: State) {
        if self.remove {
            self.pending.borrow_mut().add(way, spot, m, state);
        }
    }
}

/// The size and the times that a file had.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct State {
    size: u64,
    time: (i64, i64),
    status: (i64, i64),
}
impl State {
    pub(crate) fn of(m: &Status) -> Self {
        Self {
            size: m.st_size as u64,
            time: (m.st_mtime, m.st_mtime_nsec),
            status: (m.st_ctime, m.st_ctime_nsec),
        }
    }
    /// What changes with the data. A new link or mode changes only the status.
    pub(crate) fn data(&self) -> (u64, (i64, i64)) {
        (self.size, self.time)
    }
}
