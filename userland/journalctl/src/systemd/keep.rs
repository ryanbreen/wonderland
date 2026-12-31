//! --vacuum-size, --vacuum-files, and --vacuum-time: old files go, the oldest first. Those that
//! journald writes to stay.
use super::{Error, Options};
use bu_journal::Old;
use bu_sdjournal::Namespace;
use bu_sys::below::Folder;
use std::io::Read;

/// None is no limit, as a zero is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    size: u64,
    files: u64,
    /// In microseconds.
    age: u64,
}
impl Limits {
    pub fn none(&self) -> bool {
        *self == Self::default()
    }
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        let (place, found) = match name {
            "vacuum-size" => (&mut self.size, bytes(value)),
            "vacuum-files" => (&mut self.files, value.parse().ok()),
            _ => {
                let span = bu_service::when::span(value);
                (
                    &mut self.age,
                    span.and_then(|span| u64::try_from(span).ok()),
                )
            }
        };
        found.map(|found| *place = found).is_some()
    }
}

/// A size like 500M or 1.5G, with units of 1024.
fn bytes(text: &str) -> Option<u64> {
    let text = text.strip_suffix('B').unwrap_or(text);
    let units = "KMGTPE";
    let (number, power) = match text.chars().next_back().and_then(|last| units.find(last)) {
        Some(at) => (&text[..text.len() - 1], at as u32 + 1),
        None => (text, 0),
    };
    let unit = 1u64 << (10 * power);
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (whole, part) = match number.trim_end().split_once('.') {
        Some((whole, part)) if digits(part) => (whole, format!("0.{part}").parse::<f64>().ok()?),
        Some(_) => return None,
        None => (number.trim_end(), 0.),
    };
    if !digits(whole) {
        return None;
    }
    let whole = whole.parse::<u64>().ok()?.checked_mul(unit)?;
    whole.checked_add((part * unit as f64) as u64)
}

/// When a file that is no longer written to began, by its name: `NAME@ID-NUMBER-TIME.journal`,
/// or `NAME@TIME-RANDOM.journal~` for one that was not closed well.
fn begun(name: &str) -> Option<u64> {
    let hex = |text: &str, length: usize| {
        let good = text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit());
        u64::from_str_radix(&text[text.len().saturating_sub(16)..], 16)
            .ok()
            .filter(|_| good)
    };
    if let Some(name) = name.strip_suffix(".journal") {
        let parts: Vec<_> = name.rsplit_once('@')?.1.split('-').collect();
        let [id, number, time] = parts[..] else {
            return None;
        };
        hex(id, 32)?;
        hex(number, 16)?;
        return hex(time, 16);
    }
    let name = name.strip_suffix(".journal~")?;
    let (time, random) = name.rsplit_once('@')?.1.split_once('-')?;
    hex(random, 16)?;
    hex(time, 16)
}

/// The old files of a folder with the oldest first, and how many others there are.
fn look(folder: &Folder) -> (Vec<Old>, u64) {
    let (mut old, mut others) = (Vec::new(), 0);
    for name in folder.names(&folder.path).unwrap_or_default() {
        let path = folder.path.join(&name);
        let name = name.to_string_lossy();
        // A link is not followed.
        let data = folder.status(&path).ok();
        let Some(data) = data.filter(|data| data.is_file()) else {
            continue;
        };
        let Some(begun) = begun(&name) else {
            others += u64::from(name.ends_with(".journal"));
            continue;
        };
        // Only what begins as such a file does, whatever has the name.
        let mut start = [0; 8];
        let file = folder.file(&path);
        let read = file.and_then(|mut file| file.read_exact(&mut start));
        if read.is_ok() && start == *b"LPKSHHRH" {
            old.push(Old {
                begun: i64::try_from(begun).unwrap_or(i64::MAX),
                path,
                size: u64::try_from(data.st_blocks).unwrap_or(0) * 512,
            });
        }
    }
    old.sort_by(|a, b| a.begun.cmp(&b.begun).then_with(|| a.path.cmp(&b.path)));
    (old, others)
}

pub fn clean(o: &Options) -> Result<u8, Error> {
    if !o.files.is_empty() || o.namespace == Namespace::All {
        super::fail::<()>(
            "--vacuum-size, --vacuum-files, and --vacuum-time are for whole folders.",
        )?;
    }
    let mut status = 0;
    let folders = match o.places().cleaned() {
        Ok(folders) => folders,
        Err(e) => super::fail(format!("Failed to vacuum: {}", super::reason(&e)))?,
    };
    for folder in folders {
        if folder.folder(&folder.path).is_ok() {
            status |= vacuum(&o.limits, look(&folder), &folder, o.quiet);
        }
    }
    Ok(status)
}

/// Removes old files of a folder as far as the limits say. The status is 1 if one could not go.
pub fn vacuum(limits: &Limits, (old, others): (Vec<Old>, u64), folder: &Folder, quiet: bool) -> u8 {
    let now = i64::try_from(bu_service::now()).unwrap_or(0) * 1000;
    let mut status = 0;
    let mut size: u64 = old.iter().map(|old| old.size).sum();
    let mut count = old.len() as u64;
    let mut freed = 0;
    for old in old {
        let many = limits.files > 0 && count + others > limits.files;
        let big = limits.size > 0 && size > limits.size;
        let age = u64::try_from(now.saturating_sub(old.begun)).unwrap_or(0);
        let late = limits.age > 0 && age > limits.age;
        if !(many || big || late) {
            break;
        }
        let shown = super::shown(&old.path);
        size -= old.size;
        count -= 1;
        match folder.remove(&old.path) {
            Ok(()) => {
                freed += old.size;
                if !quiet {
                    let size = bu_table::size(old.size);
                    bu_sys::eprintln!("Deleted archived journal {shown} ({size}).");
                }
            }
            Err(e) => {
                let e = bu_sys::errno::reason(&e);
                bu_sys::eprintln!("Failed to delete archived journal {shown}: {e}");
                status = 1;
            }
        }
    }
    if !quiet {
        let folder = super::shown(&folder.path);
        let size = bu_table::size(freed);
        bu_sys::eprintln!("Vacuuming done, freed {size} of archived journals from {folder}.");
    }
    status
}

#[test]
fn sizes_and_names_are_read() {
    for (text, size) in [
        ("0", Some(0)),
        ("500", Some(500)),
        ("1K", Some(1024)),
        ("1.5G", Some(3 << 29)),
        ("2M", Some(2 << 20)),
        ("2MB", Some(2 << 20)),
        ("foo", None),
        ("", None),
        ("-1", None),
        ("1.G", None),
        ("99999999999E", None),
    ] {
        assert_eq!(bytes(text), size, "{text}");
    }
    let id = "0123456789abcdef0123456789abcdef";
    let old = format!("system@{id}-0000000000000001-000663e75b4f8200.journal");
    assert_eq!(begun(&old), Some(0x663e75b4f8200));
    assert_eq!(
        begun("user-1000@000663e75b4f8200-0123456789abcdef.journal~"),
        Some(0x663e75b4f8200)
    );
    for name in [
        "system.journal",
        "system@x.journal",
        "a@b-c-d.journal",
        "x@.journal~",
        "ü@é-ü.journal~",
    ] {
        assert_eq!(begun(name), None, "{name}");
    }
}
