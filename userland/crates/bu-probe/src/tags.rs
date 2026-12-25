//! Labels and UUIDs of devices, from the links that udev makes in /dev/disk,
//! or from what a device that can be read says itself.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

const DISK: &str = "/dev/disk";

fn directory(tag: &str) -> PathBuf {
    Path::new(DISK).join(format!("by-{}", tag.to_ascii_lowercase()))
}

/// The tag and the value of a source such as LABEL=home.
pub fn split(source: &OsStr) -> Option<(&'static str, &[u8])> {
    let source = source.as_bytes();
    let tags = ["LABEL", "UUID", "PARTLABEL", "PARTUUID", "ID"];
    tags.into_iter().find_map(|tag| {
        let value = source.strip_prefix(tag.as_bytes())?.strip_prefix(b"=")?;
        // fstab(5) lets quotes stand around the value.
        let bare = value
            .strip_prefix(b"\"")
            .and_then(|v| v.strip_suffix(b"\""));
        Some((tag, bare.unwrap_or(value)))
    })
}

/// The device that a tag names.
pub fn device(source: &OsStr) -> Option<PathBuf> {
    let (tag, value) = split(source)?;
    if value.is_empty() {
        return None;
    }
    let link = directory(tag).join(OsString::from_vec(encode(value)));
    if let Ok(device) = link.canonicalize() {
        return Some(device);
    }
    let plain = [tag.as_bytes(), b"=", value].concat();
    crate::devices::resolve(Path::new("/"), OsStr::from_bytes(&plain))
        .ok()
        .flatten()
}

/// Each device that a tag names, with the one that `device` gives first.
pub fn devices(source: &OsStr) -> Vec<PathBuf> {
    let mut found = Vec::from_iter(device(source));
    let Some((tag, value)) = split(source).filter(|_| !found.is_empty()) else {
        return found;
    };
    let plain = [tag.as_bytes(), b"=", value].concat();
    let named = crate::devices::named(Path::new("/"), OsStr::from_bytes(&plain));
    for more in named.into_iter().flatten() {
        if !found.contains(&more) {
            found.push(more);
        }
    }
    found
}

/// The value of a tag for a source.
pub fn of(source: &OsStr, tag: &str) -> Option<Vec<u8>> {
    let device = match split(source) {
        Some((name, value)) if name == tag => return Some(value.to_vec()),
        Some(_) => device(source)?,
        None => Path::new(source)
            .is_absolute()
            .then(|| Path::new(source).canonicalize().ok())??,
    };
    let entries = fs::read_dir(directory(tag)).into_iter().flatten();
    for entry in entries.flatten() {
        if entry.path().canonicalize().is_ok_and(|to| to == device) {
            return Some(decode(entry.file_name().as_bytes()));
        }
    }
    if !is_block(&device) {
        return None;
    }
    if tag.starts_with("PART") {
        let root = Path::new("/");
        let all = crate::devices::list(root).ok()?;
        let d = all.iter().find(|d| d.path(root) == device)?;
        let found = crate::entry::entry(root, d.major.into(), d.minor.into())?;
        let value = if tag == "PARTUUID" { found.uuid } else { found.name };
        return Some(value.into_bytes());
    }
    let found = crate::identify(&mut File::open(device).ok()?).ok()?;
    let found = found.into_iter().find(|s| !s.partition)?;
    Some(if tag == "LABEL" {
        found.label
    } else {
        found.uuid.into_bytes()
    })
}

fn is_block(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|m| m.file_type().is_block_device())
}

/// A value as the name of its link: udev writes what may upset a shell as
/// `\xHH`.
fn encode(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in value {
        if b.is_ascii_alphanumeric() || b"#+-.:=@_".contains(&b) || b >= 0x80 {
            out.push(b);
        } else {
            out.extend(format!("\\x{b:02x}").into_bytes());
        }
    }
    out
}

fn decode(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = name;
    while let Some((&first, tail)) = rest.split_first() {
        let digit = |at: usize| (*tail.get(at)? as char).to_digit(16);
        match (first, tail.first(), digit(1), digit(2)) {
            (b'\\', Some(b'x'), Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                rest = &tail[3..];
            }
            _ => {
                out.push(first);
                rest = tail;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_names() {
        assert_eq!(encode(b"my disk/1"), b"my\\x20disk\\x2f1");
        assert_eq!(decode(b"my\\x20disk\\x2f1\\x"), b"my disk/1\\x");
        let tag = split(OsStr::new("PARTUUID=12-3"));
        assert_eq!(tag, Some(("PARTUUID", &b"12-3"[..])));
        assert_eq!(split(OsStr::new("label=x")), None);
        let tag = split(OsStr::new("LABEL=\"home\""));
        assert_eq!(tag, Some(("LABEL", &b"home"[..])));
    }
}
