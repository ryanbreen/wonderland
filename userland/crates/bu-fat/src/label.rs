//! `fatlabel`: read or change the label or the ID of a volume.
use crate::{
    check::{entry, open},
    names::{self, CodePage, Refusal, LABEL, NO_NAME},
    stamp::pinned,
    volume::{conclude, fail, long, word, Link, Volume, Width},
};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    collections::HashSet,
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
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.collect();
    let usage = |line: &str| {
        eprint!("{line}{HELP}");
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
    let mut out = io::stdout().lock();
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
    let mut volume = Volume::open(Box::new(open(path, is_change)?), false)?;
    volume.warn_few_clusters();
    let at = volume.extension();
    if is_change && !volume.has_label() {
        add_fields(&mut volume)?;
    }
    if let Some(id) = id {
        set_boot(&mut volume, at + 3, &id.to_le_bytes())?;
    } else if is_id {
        let id = if volume.has_label() {
            long(&volume.boot, at + 3)
        } else {
            0
        };
        writeln!(out, "{id:08x}")?;
    } else if let Some(label) = label {
        change_label(&mut volume, label, matches!(new, New::Reset))?;
        set_boot(&mut volume, at + 7, &label)?;
    } else if let Some(old) = root_label(&volume)?.0 {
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
/// Give a boot sector from before DOS 4 the fields of an ID and a label.
fn add_fields(volume: &mut Volume) -> Result<()> {
    let mut fields = [0; 24];
    fields[0] = 0x29;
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
    if names::is_lowercase(&label, text) {
        writeln!(
            io::stderr(),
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
/// The label of the root directory, and its first free slot.
fn root_label(volume: &Volume) -> Result<(Option<Entry>, Option<u64>)> {
    let mut free = None;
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
            if entry[0] == 0 {
                // The end of the directory.
                return Ok((None, free.or(Some(pos))));
            }
            if entry[0] == 0xe5 {
                // A part of a deleted long name may still help to undelete it.
                if entry[11] != 15 {
                    free.get_or_insert(pos);
                }
            } else if entry[11] & 8 != 0 && entry[11] != 15 {
                return Ok((Some((pos, entry.to_vec())), free));
            }
        }
        next = match at {
            0 => None,
            _ => match volume.link_on_disk(at)? {
                Link::Next(n) => Some(n),
                _ => None,
            },
        };
    }
    Ok((None, free))
}
fn change_label(volume: &mut Volume, label: [u8; LABEL], reset: bool) -> Result<()> {
    let (old, free) = root_label(volume)?;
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
        (None, Some(pos)) => volume.write(pos, &new()?),
        (None, None) => Err(fail(
            1,
            format!("{NAME}: the root directory is full, and has no label to change"),
        )),
    }
}
