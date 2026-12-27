//! `fatlabel`: read or change the label or the ID of a volume.
use crate::{
    check::{entry, open, Reader},
    names::{self, CodePage, Refusal, LABEL, NO_NAME},
    stamp::pinned,
    volume::{conclude, fail, long, word, Link, Variant, Volume, Width},
};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::{self, Result, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: fatlabel [OPTIONS] DEVICE [NEW]
Show the label of the FAT file system in a block device or an image file, or
change it to NEW.

  -i, --volume-id   Work on the volume ID, a hexadecimal number of 32 bits
  -r, --reset       Remove the label, or make a new volume ID at random
  -c, --codepage=N  DOS code page of the label (850)
  -h, --help        Show this help
  -V, --version     Show the version
";
const OPTIONS: &[Spec] = &[
    Spec::new("volume-id", Some('i'), Arg::Flag),
    Spec::new("reset", Some('r'), Arg::Flag),
    Spec::new("codepage", Some('c'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// Every name of the command signs its messages this way, as the original does.
const NAME: &str = "fatlabel";

pub fn fatlabel(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("fatlabel");
    let diag = bu_diag::Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let usage = |line: &str| {
        bu_sys::eprint!("{line}{HELP}");
        ExitCode::FAILURE
    };
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => return usage(&format!("{name}: {}\n", e.to_string_lossy())),
    };
    let mut page = CodePage::default();
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(version, 0),
            "codepage" => match CodePage::parse(option.value.unwrap_or_default()) {
                Ok(chosen) => page = chosen,
                Err(line) => return usage(&format!("{line}\n")),
            },
            _ => {}
        }
    }
    let has = |name| parsed.options.iter().any(|o| o.name == name);
    let new = match parsed.operands[..] {
        [_] if has("reset") => Ok(New::Reset),
        [_] => Ok(New::None),
        [_, _] if has("reset") => Err("giving new value with --reset not allowed"),
        [_, value] => Ok(New::Value(value)),
        _ => return usage(""),
    };
    let mut out = bu_sys::stdout();
    let result = new
        .map_err(|line| fail(1, format!("{NAME}: {line}")))
        .and_then(|new| run(&parsed, &page, has("volume-id"), new, &mut out));
    ExitCode::from(conclude(result, &mut out, None))
}

/// What to write.
#[derive(Clone, Copy)]
enum New<'a> {
    None,
    Reset,
    Value(&'a OsStr),
}

fn run(
    parsed: &Parsed<'_>,
    page: &CodePage,
    is_id: bool,
    new: New<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    // A value that cannot be used is refused before the disk is opened.
    let (mut id, mut label) = (None, None);
    match (new, is_id) {
        (New::None, _) => {}
        (New::Reset, true) => {
            id = Some(match pinned().map_err(|line| fail(1, line))? {
                Some(seconds) => seconds as u32,
                None => random_id()?,
            });
        }
        (New::Value(text), true) => id = Some(volume_id(text)?),
        (New::Reset, false) => label = Some(NO_NAME),
        (New::Value(text), false) => label = Some(new_label(page, text)?),
    }
    let is_change = id.is_some() || label.is_some();
    let path = parsed.operands[0];
    let mut volume = Volume::open(Box::new(open(path, is_change)?), Variant::Standard)?;
    volume.warn_few_clusters();
    let at = volume.extension();
    let old_id = old_id(&volume);
    if is_change && !volume.has_label() {
        add_fields(&mut volume, old_id)?;
    }
    if let Some(id) = id {
        set_boot(&mut volume, at + 3, &id.to_le_bytes())?;
    } else if is_id {
        writeln!(out, "{old_id:08x}")?;
    } else if let Some(label) = label {
        change_label(&mut volume, page, label, matches!(new, New::Reset))?;
        set_boot(&mut volume, at + 7, &label)?;
    } else if let Some(old) = root_label(&volume, false)?.0 {
        let label = names::from_entry(std::array::from_fn(|i| old.1[i]));
        let end = label.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
        writeln!(out, "{}", page.decode(&label[..end]))?;
    }
    volume.flush()?;
    Ok(0)
}

fn random_id() -> Result<u32> {
    let mut bytes = [0; 4];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::Error::other("the system has no random numbers"));
    }
    Ok(u32::from_le_bytes(bytes))
}
/// The ID of a volume, or 0. That of DOS 3.4 has no label behind it.
fn old_id(volume: &Volume) -> u32 {
    let at = volume.extension();
    match volume.boot[at + 2] {
        0x29 | ID_ALONE => long(&volume.boot, at + 3),
        _ => 0,
    }
}
/// What a boot sector has in place of 0x29 if only the ID follows.
const ID_ALONE: u8 = 0x28;
/// Give a boot sector from before DOS 4 the fields of an ID and a label.
fn add_fields(volume: &mut Volume, id: u32) -> Result<()> {
    let mut fields = [0; 24];
    fields[0] = 0x29;
    fields[1..5].copy_from_slice(&id.to_le_bytes());
    fields[5..16].copy_from_slice(&NO_NAME);
    fields[16..].copy_from_slice(match volume.width {
        Width::Twelve => b"FAT12   ",
        Width::Sixteen => b"FAT16   ",
        Width::ThirtyTwo => b"FAT32   ",
    });
    set_boot(volume, volume.extension() + 2, &fields)
}
fn volume_id(text: &OsStr) -> Result<u32> {
    let digits = text.to_str().map(|s| s.strip_prefix('+').unwrap_or(s));
    let digits = digits.map(|s| s.strip_prefix("0x").or(s.strip_prefix("0X")).unwrap_or(s));
    let digits = digits.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let Some(digits) = digits else {
        return Err(fail(
            1,
            format!("{NAME}: volume ID must be a hexadecimal number"),
        ));
    };
    u32::from_str_radix(digits, 16)
        .map_err(|_| fail(1, format!("{NAME}: given volume ID does not fit in 32 bit")))
}
fn new_label(page: &CodePage, text: &OsStr) -> Result<[u8; LABEL]> {
    let refuse = |why: &str| Err(fail(1, format!("{NAME}: labels {why}")));
    let label = match names::encode(page, text) {
        Ok(label) => label,
        Err(Refusal::Text(line)) => {
            let line = format!("{line}\n{NAME}: error when processing label");
            return Err(fail(1, line));
        }
        Err(_) => return refuse("can be no longer than 11 characters"),
    };
    if names::is_lowercase(text) {
        writeln!(
            bu_sys::messages(),
            "{NAME}: warning - lowercase labels might not work properly on some systems"
        )?;
    }
    match names::validate(&label) {
        Err(Refusal::Control) => refuse("with characters below 0x20 are not allowed"),
        Err(Refusal::Punctuation) => refuse("with characters *?.,;:/\\|+=<>[]\" are not allowed"),
        Err(_) => refuse("can't start with a space character"),
        Ok(()) if label == [b' '; LABEL] => refuse("can't be empty or white space only"),
        Ok(()) => Ok(label),
    }
}

/// Change the boot sector, and its copy with it.
fn set_boot(volume: &mut Volume, at: usize, bytes: &[u8]) -> Result<()> {
    volume.set_boot(at, bytes)?;
    let copy = u32::from(word(&volume.boot, 50));
    if volume.width == Width::ThirtyTwo && (1..volume.reserved).contains(&copy) {
        let place = u64::from(copy) * u64::from(volume.sector);
        volume.write(place + at as u64, bytes)?;
    }
    Ok(())
}

/// The place of an entry, and its bytes.
type Entry = (u64, Vec<u8>);
/// A free slot, and the one behind it if there may be old entries that nobody sees.
type Free = (u64, Option<u64>);
/// The label of the root directory, and its first free slot. For a change, the
/// tables have to agree on where the directory is.
fn root_label(volume: &Volume, is_change: bool) -> Result<(Option<Entry>, Option<Free>)> {
    let table = volume.only.unwrap_or(0);
    let link = |at| -> Result<Link> {
        let link = volume.link_on_disk(table, at)?;
        for other in (0..volume.tables).filter(|&n| is_change && n != table) {
            if volume.link_on_disk(other, at)? != link {
                return Err(fail(1, "FATs differ, please run fsck.fat"));
            }
        }
        Ok(link)
    };
    let mut free = None;
    let mut end = None;
    let mut seen = HashSet::new();
    let mut next = Some(volume.root_cluster());
    while let Some(at) = next.filter(|&n| n == 0 || volume.has(n) && seen.insert(n)) {
        let (place, len) = match at {
            0 if volume.width != Width::ThirtyTwo => (volume.root, volume.root_entries * 32),
            0 => return Err(fail(1, "No root directory!")),
            _ => (volume.place(at), volume.cluster),
        };
        let bytes = volume.read(place, len as usize)?;
        for (i, entry) in bytes.chunks_exact(32).enumerate() {
            let pos = place + i as u64 * 32;
            if let Some(end) = end {
                return Ok((None, Some((end, Some(pos)))));
            }
            if entry[0] == 0 {
                // The end of the directory.
                if free.is_some() {
                    return Ok((None, free));
                }
                end = Some(pos);
            } else if entry[0] == 0xe5 {
                // A part of a deleted long name may still help to undelete it.
                if entry[11] != 15 {
                    free.get_or_insert((pos, None));
                }
            } else if entry[11] & 8 != 0 && entry[11] != 15 {
                return Ok((Some((pos, entry.to_vec())), free));
            }
        }
        next = match at {
            0 => None,
            _ => match link(at)? {
                Link::Next(n) => Some(n),
                _ => None,
            },
        };
    }
    Ok((None, end.map(|end| (end, None)).or(free)))
}
/// Refuse to write to a cluster of the root directory that a file has too, or another
/// directory, by any table in use.
fn own(volume: &mut Volume, page: &CodePage, places: &[u64]) -> Result<()> {
    let clusters: Vec<u32> = places
        .iter()
        .filter_map(|&p| volume.cluster_at(p))
        .collect();
    if clusters.is_empty() {
        // The root directory of FAT12 and FAT16 has its own place.
        return Ok(());
    }
    let tables = volume.only.map_or(0..volume.tables, |n| n..n + 1);
    for n in tables {
        let table = volume.load(n)?;
        volume.use_table(table, false);
        let reader = Reader {
            volume,
            page,
            cuts: &HashMap::new(),
        };
        let found = reader.survey();
        if let Some(n) = found.unread {
            let line = format!(
                "{NAME}: cluster {n} of a directory is unreadable, so what belongs to its \
                 files is not known, please run fsck.fat -t"
            );
            return Err(fail(1, line));
        }
        if let Some(n) = clusters.iter().find(|&&n| found.is_shared(n)) {
            let line = format!(
                "{NAME}: cluster {n} of the root directory belongs to another file too, \
                 please run fsck.fat"
            );
            return Err(fail(1, line));
        }
    }
    Ok(())
}
pub fn change_label(
    volume: &mut Volume,
    page: &CodePage,
    label: [u8; LABEL],
    reset: bool,
) -> Result<()> {
    let (old, free) = root_label(volume, true)?;
    match (&old, free) {
        (Some((pos, _)), _) => own(volume, page, &[*pos])?,
        (None, Some((pos, behind))) if !reset => {
            own(volume, page, &[pos, behind.unwrap_or(pos)])?;
        }
        _ => {}
    }
    let new = || entry(label).map_err(|line| fail(1, line));
    match (old, free) {
        (Some((pos, _)), _) if reset => {
            volume.write(pos, &[0xe5])?;
            volume.write(pos + 11, &[0])
        }
        (None, _) if reset => Ok(()),
        (Some((pos, mut bytes)), _) => {
            let new = new()?;
            // What it was made with stays.
            bytes[..LABEL].copy_from_slice(&new[..LABEL]);
            bytes[22..26].copy_from_slice(&new[22..26]);
            volume.write(pos, &bytes)
        }
        (None, Some((pos, behind))) => {
            if let Some(next) = behind {
                volume.write(next, &[0])?;
            }
            volume.write(pos, &new()?)
        }
        (None, None) => Err(fail(
            1,
            format!("{NAME}: the root directory is full, and has no label to change"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::make::{sample, Settings};
    use std::{fs::File, os::unix::fs::FileExt};

    fn change(file: &File, label: &[u8; LABEL]) -> Result<()> {
        let mut volume = Volume::open(Box::new(file.try_clone()?), Variant::Standard)?;
        change_label(&mut volume, &CodePage::default(), *label, false)?;
        volume.flush()
    }

    #[test]
    fn a_new_label_does_not_show_old_entries() {
        let file = sample(1440, &Settings::default(), &[]);
        let root = 19 * 512;
        file.write_all_at(b"OLD     TXT\x20", root + 32).unwrap();
        change(&file, b"NEW        ").unwrap();
        let mut slots = [0; 64];
        file.read_exact_at(&mut slots, root).unwrap();
        assert_eq!((&slots[..11], slots[32]), (&b"NEW        "[..], 0));
    }

    #[test]
    fn a_table_that_is_not_in_use_does_not_say_where_the_root_directory_is() {
        let set = Settings {
            width: Some(32),
            sectors_per_cluster: Some(1),
            ..Settings::default()
        };
        let file = sample(65536, &set, &[]);
        let mut volume =
            Volume::open(Box::new(file.try_clone().unwrap()), Variant::Standard).unwrap();
        // A full root directory. The first table is old, and goes on in a file.
        let entries = b"A       TXT\x20\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0".repeat(16);
        file.write_all_at(&entries, volume.place(2)).unwrap();
        for (table, next) in [(0, 3u32), (1, 4)] {
            let place = volume.table_place(table) + 8;
            for (i, link) in [next, 0x0fff_ffff, 0x0fff_ffff].into_iter().enumerate() {
                file.write_all_at(&link.to_le_bytes(), place + i as u64 * 4)
                    .unwrap();
            }
        }
        volume.set_boot(40, &[0x81]).unwrap();
        volume.flush().unwrap();
        assert!(change(&file, b"NEW        ").is_err());
        let mut text = [1; 512];
        file.read_exact_at(&mut text, volume.place(3)).unwrap();
        assert_eq!(text, [0; 512]);
    }

    #[test]
    fn an_id_without_a_label_stays() {
        let file = sample(1440, &Settings::default(), &[]);
        file.write_all_at(&[ID_ALONE], 38).unwrap();
        let mut volume = Volume::open(Box::new(file), Variant::Standard).unwrap();
        let id = old_id(&volume);
        add_fields(&mut volume, id).unwrap();
        assert!(volume.has_label());
        assert_eq!((id, long(&volume.boot, 39)), (0x1234_abcd, 0x1234_abcd));
    }
}
