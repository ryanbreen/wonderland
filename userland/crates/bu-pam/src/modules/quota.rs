//! pam_setquota(8): the limits of a user on a file system, set as a session begins.
//!
//! Where the page leaves open what a wrong number does, it fails the call: read as 0 it would
//! take a limit away.
use super::*;
use crate::engine::DEBUG;
use bu_sys::{
    quota::{limit, limits, Limits},
    Entry,
};
use std::{ffi::OsStr, fs::File, os::fd::AsFd, os::unix::fs::FileTypeExt};

/// The words of a rule.
struct Wanted {
    first: u32,
    /// None has no end.
    last: Option<u32>,
    blocks: Option<(u64, u64)>,
    files: Option<(u64, u64)>,
}

fn number<T: std::str::FromStr>(call: &Call, word: &str) -> Result<Option<T>, String> {
    let Some(value) = call.value(word) else { return Ok(None) };
    let number = std::str::from_utf8(value).ok().and_then(|value| value.trim_ascii_start().parse().ok());
    number.map(Some).ok_or_else(|| format!("{word}{} is no number that fits", value.escape_ascii()))
}
fn pair(call: &Call, soft: &str, hard: &str) -> Result<Option<(u64, u64)>, String> {
    match (number(call, soft)?, number(call, hard)?) {
        (Some(soft), Some(hard)) => Ok(Some((soft, hard))),
        (None, None) => Ok(None),
        _ => Err(format!("{soft} and {hard} need each other")),
    }
}
impl Wanted {
    fn read(call: &Call) -> Result<Self, String> {
        let first = match number(call, "startuid=")? {
            Some(first) => first,
            None => defined(LOGIN_DEFS, "UID_MIN").and_then(|first| first.parse().ok()).unwrap_or(1000),
        };
        let last = number(call, "enduid=")?.filter(|last| *last != 0);
        let (blocks, files) = (pair(call, "bsoftlimit=", "bhardlimit=")?, pair(call, "isoftlimit=", "ihardlimit=")?);
        Ok(Self { first, last, blocks, files })
    }
}

fn open_folder(path: &Path) -> io::Result<File> {
    Entry { parent: None, name: path }.pin_directory()
}
/// A folder on the file system of a home, which a later module may only be about to make.
fn of_home(home: &Path) -> io::Result<File> {
    let mut found = Err(io::ErrorKind::NotFound.into());
    for path in home.ancestors() {
        found = open_folder(path);
        if !matches!(&found, Err(error) if error.kind() == io::ErrorKind::NotFound) {
            break;
        }
    }
    found
}
/// A mounted file system, by its folder or its device, or by a link to one of them.
fn mounted(name: &Path) -> io::Result<File> {
    let name = if name.is_absolute() { name.canonicalize()? } else { return Err(io::ErrorKind::NotFound.into()) };
    let rows = bu_mount::mounts()?;
    if rows.iter().any(|row| Path::new(&row.target) == name) {
        return open_folder(&name);
    }
    // A device has more names than the one that the table shows, such as those in /dev/mapper of
    // LVM and LUKS, but one number.
    let about = name.metadata()?;
    if !about.file_type().is_block_device() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let device = bu_mount::device(about.rdev());
    let mut folders = rows.iter().filter(|row| row.device == Some(device)).filter_map(|row| open_folder(Path::new(&row.target)).ok());
    // Another file system can lie over the folder of the device.
    folders.find(|folder| folder.metadata().is_ok_and(|found| found.dev() == about.rdev())).ok_or_else(|| io::ErrorKind::NotFound.into())
}

pub fn set(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    match settle(call, &user) {
        Ok(code) => code,
        Err(why) => {
            call.log(ERROR, &format!("no limits for {}: {why}", user.name.escape_ascii()));
            Code::PermDenied
        }
    }
}

fn settle(call: &Call, user: &User) -> Result<Code, String> {
    let wanted = Wanted::read(call)?;
    if user.uid < wanted.first || wanted.last.is_some_and(|last| user.uid > last) {
        return Ok(Code::Success);
    }
    let (named, home) = (call.value("fs="), Path::new(OsStr::from_bytes(&user.home)));
    let place = named.map_or(home, |name| Path::new(OsStr::from_bytes(name)));
    let folder = if named.is_some() { mounted(place) } else { of_home(place) };
    let shown = place.as_os_str().as_bytes().escape_ascii();
    let folder = folder.map_err(|error| format!("the file system {shown}: {}", bu_diag::file_error(&error)))?;
    if wanted.blocks.or(wanted.files).is_none() {
        call.log(ERROR, "the rule has no limits");
        return Ok(Code::Ignore);
    }
    let failed = |what: &str, error: io::Error| format!("cannot {what} the quota on {shown}: {}", bu_diag::file_error(&error));
    let old = limits(folder.as_fd(), user.uid).map_err(|error| failed("read", error))?;
    let level = call.number("debug=").unwrap_or(0);
    let tell = |what: &str, Limits { soft_blocks, hard_blocks, soft_files, hard_files }: Limits| {
        if level > 0 {
            call.log(DEBUG, &format!("{what} {} on {shown}: blocks {soft_blocks} {hard_blocks}, files {soft_files} {hard_files}", user.name.escape_ascii()));
        }
    };
    tell("limits of", old);
    if old != Limits::default() && call.number("overwrite=") != Some(1) {
        return Ok(Code::Ignore);
    }
    let mut new = old;
    if let Some((soft, hard)) = wanted.blocks {
        (new.soft_blocks, new.hard_blocks) = (soft, hard);
    }
    if let Some((soft, hard)) = wanted.files {
        (new.soft_files, new.hard_files) = (soft, hard);
    }
    limit(folder.as_fd(), user.uid, &new).map_err(|error| failed("set", error))?;
    tell("new limits of", new);
    Ok(Code::Success)
}
