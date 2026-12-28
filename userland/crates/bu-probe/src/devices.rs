//! Byte-oriented enumeration from /proc/partitions and bounded sysfs attributes.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
pub struct Device {
    pub major: u32,
    pub minor: u32,
    pub bytes: u64,
    pub name: OsString,
}
impl Device {
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join("dev").join(&self.name)
    }
}
pub fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut v = Vec::new();
    let limit = limit.min(1024 * 1024);
    File::open(path)?.take(limit + 1).read_to_end(&mut v)?;
    if v.len() as u64 > limit {
        return Err(io::Error::other("oversized device record"));
    }
    Ok(v)
}
pub fn number(bytes: &[u8]) -> io::Result<u64> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| io::Error::other("invalid device number"))
}
pub fn list(root: &Path) -> io::Result<Vec<Device>> {
    let table = root.join("proc/partitions");
    if cfg!(target_os = "freebsd") && root == Path::new("/") && !table.exists() {
        let reason = "the disks cannot be listed on FreeBSD";
        return Err(io::Error::new(io::ErrorKind::Unsupported, reason));
    }
    let data = read(&table, 1024 * 1024)?;
    let mut items = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        let mut fields = line
            .split(u8::is_ascii_whitespace)
            .filter(|v| !v.is_empty());
        let Some(first) = fields.next() else { continue };
        if first == b"major" {
            continue;
        }
        let bad = || io::Error::other("invalid or oversized partition table");
        let major = number(first)?.try_into().map_err(|_| bad())?;
        let minor = number(fields.next().ok_or_else(bad)?)?
            .try_into()
            .map_err(|_| bad())?;
        let bytes = number(fields.next().ok_or_else(bad)?)?
            .checked_mul(1024)
            .ok_or_else(bad)?;
        let name = fields.next().ok_or_else(bad)?;
        if items.len() >= 4096
            || name.len() > 255
            || name.contains(&b'/')
            || matches!(name, b"." | b"..")
            || fields.next().is_some()
        {
            return Err(bad());
        }
        items.push(Device {
            major,
            minor,
            bytes,
            name: OsStr::from_bytes(name).to_owned(),
        });
    }
    Ok(items)
}
/// The first device that TAG names.
pub fn resolve(root: &Path, tag: &OsStr) -> io::Result<Option<PathBuf>> {
    Ok(named(root, tag)?.next())
}
/// Each device that TAG names: UUID= or LABEL= for what is on it, and PARTUUID= or
/// PARTLABEL= for what the table of its disk says of it.
pub fn named<'a>(root: &'a Path, tag: &'a OsStr) -> io::Result<impl Iterator<Item = PathBuf> + 'a> {
    let tag = tag.as_bytes();
    let end = tag.iter().position(|&b| b == b'=').unwrap_or(tag.len());
    let (tag, key) = (&tag[..end], tag.get(end + 1..).unwrap_or_default());
    let known = matches!(tag, b"UUID" | b"LABEL" | b"PARTUUID" | b"PARTLABEL");
    let devices = match known && !key.is_empty() {
        true => list(root)?,
        false => Vec::new(),
    };
    let fits = move |dev: &Device| -> Option<bool> {
        if tag.starts_with(b"PART") {
            let found = super::entry::entry(root, dev.major.into(), dev.minor.into())?;
            return Some(match tag {
                b"PARTUUID" => found.uuid.as_bytes().eq_ignore_ascii_case(key),
                _ => found.name.as_bytes() == key,
            });
        }
        let found = super::identify(&mut File::open(dev.path(root)).ok()?).ok()?;
        Some(found.iter().any(|s| {
            !s.partition
                && match tag {
                    b"UUID" => s.uuid.as_bytes().eq_ignore_ascii_case(key),
                    _ => s.label == key,
                }
        }))
    };
    Ok(devices
        .into_iter()
        .filter(move |dev| fits(dev) == Some(true) && dev.path(root).exists())
        .map(|dev| dev.path(Path::new("/"))))
}
