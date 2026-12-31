#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Error, Result, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
const HELP: &str = "Usage: sfdisk [OPTIONS] DISK
       sfdisk COMMAND DISK [PARTITION [VALUE]]
Read a sector-based partition script from standard input. DISK is a block
device or an image file.
Commands:
  -A, --activate DISK [N...]     List or set the bootable partitions, - for none
      --delete DISK [N...]       Delete all or the named partitions
  -d, --dump DISK                Print a reusable script
  -F, --list-free DISK...        Show the unpartitioned areas
  -g, --show-geometry DISK...    Show cylinders, heads, and sectors
  -J, --json DISK                Describe the table in JSON
  -l, --list [DISK...]           Display partitions, of every disk by default
  -s, --show-size [DISK...]      Show sizes in units of 1024 bytes
  -T, --list-types               List the partition types, of another table with -X
  -V, --verify DISK...           Check the table
  -r, --reorder DISK             Number the partitions as they lie on the disk
      --relocate WHERE DISK      Move the second GPT to the end of the disk, for
                                 gpt-bak-std, or behind the last partition, for
                                 gpt-bak-mini
      --discard-free DISK        Discard the unpartitioned areas
      --disk-id DISK [ID]        Print or change the disk identifier
      --part-attrs DISK N [LIST] Print or change GPT attributes, or the flags of a
                                 sun or sgi table
      --part-label DISK N [NAME] Print or change a GPT partition name
      --part-type DISK N [TYPE]  Print or change a partition type
      --part-uuid DISK N [UUID]  Print or change a GPT partition UUID
      --backup-pt-sectors DISK   Copy the sectors of the table to files
Options:
  -a, --append          Keep the partitions that are there
  -b, --backup          Copy the sectors of the table to files before a change
      --bytes           Show sizes in bytes with -l and -F
      --color[=WHEN]    Use colors: always, never, or auto, at a terminal only
  -f, --force           Write to a disk that is in use
      --lock[=MODE]     Take a lock on the disk before a change: yes, no, or
                        nonblock, which ends if another program has it
  -N, --partno N        Change one partition
      --move-data[=LOG] Carry what this partition holds to its new start
      --move-use-fsync  Have each part of it on the disk before the next one
  -n, --no-act          Do everything except write
      --no-reread       Do not check whether the disk is in use
      --no-tell-kernel  Do not have the kernel read the new table
  -O, --backup-file PATH
                        Make the copies PATH-DISK-OFFSET.bak instead of
                        ~/sfdisk-DISK-OFFSET.bak
  -o, --output LIST     Show these columns with -l, or +NAME for one more
  -q, --quiet           Omit progress messages
  -w, --wipe WHEN       Remove what else the disk holds: always, never, or
                        auto, which does so for a user at a terminal
  -W, --wipe-partitions WHEN
                        Remove what a new partition holds, in the same way
  -X, --label TYPE      Create a dos, gpt, sun, sgi, or bsd table if the script
                        names none
      --sector-size SIZE
                        Take sectors of SIZE bytes, whatever the disk says
  -L, --Linux, -u, --unit S
                        For old scripts; sectors are the only unit
  -h, --help            Show this guide
  -v, --version         Show the package version
Use label: dos, gpt, sun, sgi, or bsd before the partition lines. The end of the
script, write, or quit ends it, and abort leaves the disk alone.
";
const OPTIONS: &[Spec] = &[
    Spec::new("activate", Some('A'), Arg::Flag),
    Spec::new("append", Some('a'), Arg::Flag),
    Spec::new("bytes", None, Arg::Flag),
    Spec::new("color", None, Arg::Optional),
    Spec::new("delete", None, Arg::Flag),
    Spec::new("discard-free", None, Arg::Flag),
    Spec::new("disk-id", None, Arg::Flag),
    Spec::new("dump", Some('d'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("label", Some('X'), Arg::Required),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("list-free", Some('F'), Arg::Flag),
    Spec::new("list-types", Some('T'), Arg::Flag),
    Spec::new("Linux", Some('L'), Arg::Flag),
    Spec::new("lock", None, Arg::Optional),
    Spec::new("move-data", None, Arg::Optional),
    Spec::new("move-use-fsync", None, Arg::Flag),
    Spec::new("no-act", Some('n'), Arg::Flag),
    Spec::new("no-reread", None, Arg::Flag),
    Spec::new("no-tell-kernel", None, Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("part-attrs", None, Arg::Flag),
    Spec::new("part-label", None, Arg::Flag),
    Spec::new("part-type", None, Arg::Flag),
    Spec::new("part-uuid", None, Arg::Flag),
    Spec::new("partno", Some('N'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("relocate", None, Arg::Required),
    Spec::new("sector-size", None, Arg::Required),
    Spec::new("reorder", Some('r'), Arg::Flag),
    Spec::new("show-geometry", Some('g'), Arg::Flag),
    Spec::new("show-size", Some('s'), Arg::Flag),
    Spec::new("unit", Some('u'), Arg::Required),
    Spec::new("verify", Some('V'), Arg::Flag),
    Spec::new("backup", Some('b'), Arg::Flag),
    Spec::new("backup-file", Some('O'), Arg::Required),
    Spec::new("backup-pt-sectors", None, Arg::Flag),
    Spec::new("wipe", Some('w'), Arg::Required),
    Spec::new("wipe-partitions", Some('W'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];
pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sfdisk");
    let diag = Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(env!("CARGO_PKG_VERSION"), 0);
    }
    if parsed.options.iter().any(|o| o.name == "help") {
        return diag.help(HELP, 0);
    }
    let mut out = bu_sys::stdout();
    match run(&parsed, &mut out, name).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

use bu_part::{random, Partition, Scheme, Table};
mod backup;
pub mod change;
pub mod paint;
mod shift;
pub mod wipe;
use bu_uuid::Uuid;
use std::ffi::OsStr;
fn invalid() -> Error {
    Error::other("invalid partition script")
}
const TYPES: &[(&str, &str, &str, &str)] = &[
    (
        "83",
        "L",
        "0FC63DAF-8483-4772-8E79-3D69D8477DE4",
        "Linux filesystem",
    ),
    (
        "82",
        "S",
        "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F",
        "Linux swap",
    ),
    (
        "ef",
        "U",
        "C12A7328-F81F-11D2-BA4B-00A0C93EC93B",
        "EFI System",
    ),
    (
        "8e",
        "V",
        "E6D6D379-F507-44C2-A23C-238F2A3DF928",
        "Linux LVM",
    ),
    (
        "fd",
        "R",
        "A19D880F-05FC-4D3B-A006-743F0F84911E",
        "Linux RAID",
    ),
];
pub fn kind(scheme: Scheme, s: &str) -> Result<String> {
    let gpt = scheme == Scheme::Gpt;
    // These stand for a type in one kind of table only.
    match (scheme, s) {
        (Scheme::Dos, "E" | "Ex") => return Ok("5".into()),
        (Scheme::Dos, _) if s.eq_ignore_ascii_case("extended") => return Ok("5".into()),
        (Scheme::Dos, "X" | "linuxex") => return Ok("85".into()),
        (Scheme::Gpt, "X" | "xbootldr") => return Ok("BC13C2FF-59E6-4262-A352-B275FD6F7172".into()),
        (Scheme::Gpt, "H" | "home") => return Ok("933AC7E1-2EB4-4F13-B844-0E14E2AEF915".into()),
        (Scheme::Bsd, "S" | "swap") => return Ok("1".into()),
        _ => {}
    }
    let s = match s {
        v if v.eq_ignore_ascii_case("linux") => "L",
        "" | "-" => "L",
        "swap" => "S",
        "uefi" => "U",
        "lvm" => "V",
        "raid" => "R",
        _ => s,
    };
    let known = |code: &str| matches!(scheme, Scheme::Dos | Scheme::Gpt) || bu_part::types::name(scheme, code).is_some();
    if let Some(t) = TYPES.iter().find(|t| t.1 == s) {
        let code = if gpt { t.2 } else { t.0 };
        return known(code).then(|| code.into()).ok_or_else(invalid);
    }
    let code = if gpt {
        Uuid::parse(s.as_bytes()).map(|id| id.to_string().to_ascii_uppercase())
    } else {
        // A table has this much room for a type.
        let most = match scheme {
            Scheme::Sgi => u32::MAX,
            Scheme::Sun => u16::MAX.into(),
            _ => u8::MAX.into(),
        };
        let code = u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
        code.filter(|code| *code <= most).map(|code| format!("{code:x}"))
    };
    // The name of a type goes too. Only its letters and digits count.
    let plain = |name: &str| {
        let kept = name.chars().filter(char::is_ascii_alphanumeric);
        kept.collect::<String>().to_ascii_lowercase()
    };
    let named = || {
        let mut all = bu_part::types::table(scheme).iter();
        let wanted = Some(plain(s)).filter(|s| !s.is_empty())?;
        all.find(|(_, name)| plain(name) == wanted).map(|(code, _)| code.to_string())
    };
    code.or_else(named).ok_or_else(invalid)
}
pub fn description(scheme: Scheme, s: &str) -> &'static str {
    bu_part::types::name(scheme, s).unwrap_or("unknown")
}
pub fn sectors(s: &str, sector: usize) -> Result<usize> {
    amount(s.trim_start_matches('+'), [sector; 2]).map(|(n, _)| n)
}
/// The number that a text starts with, in decimal, and what follows it. As in the
/// reference, it is hexadecimal after 0x, binary after 0b, and octal after 0, where 08
/// is none.
pub fn decimal(s: &str) -> Option<String> {
    let (radix, digits) = match s.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &s[2..]),
        [b'0', b'b' | b'B', ..] => (2, &s[2..]),
        [b'0', b'0'..=b'9', ..] => (8, &s[1..]),
        _ => (10, s),
    };
    let end = digits.find(|c: char| !c.is_digit(radix));
    let (number, rest) = digits.split_at(end.unwrap_or(digits.len()));
    let number = usize::from_str_radix(number, radix).ok()?;
    let split = rest.starts_with(|c: char| c.is_ascii_digit());
    (!split).then(|| format!("{number}{rest}"))
}
/// A number of sectors, and whether it was given as one: a size with a unit
/// leaves the last sector to the alignment. The number counts sectors of FROM bytes, and
/// the result those of TO bytes.
fn amount(s: &str, [from, to]: [usize; 2]) -> Result<(usize, bool)> {
    let s = &decimal(s).ok_or_else(invalid)?;
    if let Ok(n) = s.parse::<usize>() {
        let bytes = n.checked_mul(from).filter(|bytes| bytes % to == 0);
        return match from == to {
            true => Ok((n, true)),
            false => Ok((bytes.ok_or_else(invalid)? / to, true)),
        };
    }
    let lower = s.to_ascii_lowercase();
    let decimal = lower.strip_suffix('b').map(|s| format!("{s}B"));
    let binary = lower.strip_suffix("ib").or(decimal.as_deref());
    let bytes = bu_part::units::parse(binary.unwrap_or(s)).ok_or_else(invalid)?;
    let sectors = usize::try_from(bytes).map_err(|_| invalid())? / to;
    Ok((sectors, false))
}
/// A start or a size of a script line. With a sign it is a distance from the
/// value of the partition that the line changes.
fn moved(s: &str, old: Option<usize>, sizes: [usize; 2]) -> Result<(usize, bool)> {
    let (n, exact) = amount(s.strip_prefix(['+', '-']).unwrap_or(s), sizes)?;
    // For a new partition there is nothing to count from, and the sign says
    // nothing, as in the reference.
    let Some(old) = old else {
        return Ok((n, exact));
    };
    // A distance out of the table is a value that `validate` refuses.
    let n = match s.as_bytes().first() {
        Some(b'+') => old.saturating_add(n),
        Some(b'-') => old.saturating_sub(n),
        _ => n,
    };
    Ok((n, true))
}
/// The sectors that a size of N sectors, given with a unit, makes of a new
/// partition from START on: it ends at the closest multiple of the alignment,
/// if it is that long. One of a DOS table that is shorter has one sector more,
/// as in the reference.
pub fn rounded(t: &Table, start: usize, n: usize) -> usize {
    let grain = t.grain();
    if grain == 1 || !(t.is_dos() || t.is_gpt()) {
        return n;
    }
    let stop = start.saturating_add(n).saturating_sub(t.is_gpt().into());
    if stop - start < grain {
        return stop - start + 1;
    }
    (stop.saturating_add(grain / 2) / grain * grain).saturating_sub(start)
}
/// The sectors that a new partition takes from `start` through `last`. At the
/// end of a GPT disk it stops at a multiple of the alignment, and before a
/// logical partition it leaves room for a boot record, as in the reference.
pub fn whole(t: &Table, start: usize, last: usize) -> usize {
    let mut logical = t.parts().filter(|(i, _)| t.is_logical(i - 1));
    let room = last + 1 - start;
    if room > t.grain() && logical.any(|(_, p)| p.start == last + 1) {
        return room - t.grain();
    }
    let end = last - last % t.grain();
    if t.is_gpt() && last == t.last && end > start {
        end - start
    } else {
        (last + 1).saturating_sub(start)
    }
}
/// Where a new partition of SIZE sectors starts by default: at the first free
/// area that holds it, or at the largest one on a GPT disk. A logical partition
/// goes into the extended one.
pub fn place(t: &Table, size: usize, logical: bool) -> Option<usize> {
    let gaps = match logical {
        true => logical_gaps(t),
        false if t.is_dos() || t.is_gpt() => gaps(t),
        false => t.areas(),
    };
    let best = if t.is_gpt() {
        gaps.iter().rev().max_by_key(|(_, n)| *n)
    } else {
        gaps.iter().find(|(_, n)| *n >= size)
    };
    best.map(|(start, _)| *start)
}
/// Whether a new partition can start in sector AT.
pub fn is_free(t: &Table, at: usize, logical: bool) -> bool {
    if logical {
        return t.record_for(at).is_some();
    }
    let mut used = t.parts().filter(|(i, p)| !t.is_logical(i - 1) && !t.stands_for_all(i - 1, p));
    (t.first..=t.last).contains(&at) && !t.is_own(at) && !used.any(|(_, p)| (p.start..=p.last()).contains(&at))
}
/// Whether a partition has this sector, but for one that stands for the whole disk.
pub fn is_taken(t: &Table, at: usize) -> bool {
    t.parts().any(|(i, p)| !t.stands_for_all(i - 1, p) && (p.start..=p.last()).contains(&at))
}
/// Why partition P in slot I of a table that is neither DOS nor GPT cannot start where it does,
/// if not because of another partition.
pub fn misplaced(t: &Table, i: usize, p: &Partition) -> Option<String> {
    let at = p.start;
    if t.scheme == Scheme::Sun && at % t.step() != 0 {
        return Some(format!("Start sector {at} is not the start of a cylinder, which has {} sectors.", t.step()));
    }
    (t.is_own(at) && !t.may_cover(i, p)).then(|| format!("Start sector {at} belongs to the disk label."))
}
pub const FLAGS: [&str; 3] = [
    "RequiredPartition",
    "NoBlockIOProtocol",
    "LegacyBIOSBootable",
];
fn attributes(s: &str) -> Result<usize> {
    if let Some(hex) = s.strip_prefix("0x") {
        return usize::from_str_radix(hex, 16).map_err(|_| invalid());
    }
    let mut value = 0;
    // Blanks, a comma, or both part the names and the numbers, and GUID: before a
    // number says nothing new.
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        let end = rest.find(|c: char| c == ',' || c.is_whitespace());
        let (token, after) = rest.split_at(end.unwrap_or(rest.len()));
        let refuse = || {
            bu_sys::eprintln!("unsupported GPT attribute bit '{}'", rest.escape_debug());
            invalid()
        };
        let after = after.trim_start();
        let left = after.strip_prefix(',').unwrap_or(after).trim_start();
        let bit = match FLAGS.iter().position(|&v| v == token) {
            Some(bit) => bit,
            None => {
                let digits = token.strip_prefix("GUID:").unwrap_or(token);
                let n = digits.parse().map_err(|_| refuse())?;
                if !(48..64).contains(&n) {
                    return Err(refuse());
                }
                n
            }
        };
        value |= 1 << bit;
        rest = left;
    }
    Ok(value)
}
/// The names of attributes, or all of them as a number when one has no name.
pub fn attribute_text(value: usize) -> String {
    attribute_names(value).unwrap_or_else(|_| format!("0x{value:x}"))
}
fn attribute_names(value: usize) -> Result<String> {
    if value & 0x0000_ffff_ffff_fff8 != 0 {
        return Err(invalid());
    }
    let mut names: Vec<_> = FLAGS
        .iter()
        .enumerate()
        .filter(|(i, _)| value & (1 << i) != 0)
        .map(|(_, name)| name.to_string())
        .collect();
    let bits: Vec<_> = (48..64)
        .filter(|i| value & (1 << i) != 0)
        .map(|i| i.to_string())
        .collect();
    if !bits.is_empty() {
        names.push(format!("GUID:{}", bits.join(",")))
    }
    Ok(names.join(" "))
}
/// The fields of a line. Commas and semicolons part them, and so do blanks, but for
/// those around one of these or around an equals sign, and those in quotes.
fn fields(line: &str) -> Result<Vec<&str>> {
    let mut found = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in line.char_indices() {
        if c == '"' {
            quoted = !quoted
        }
        if quoted {
            continue;
        }
        let next = line[i..].trim_start().chars().next();
        let before = line[start..i].trim();
        let blank = c.is_whitespace()
            && !before.is_empty()
            && !before.ends_with('=')
            && !matches!(next, None | Some(',' | ';' | '='));
        if blank || matches!(c, ',' | ';') {
            found.push(before);
            start = i + c.len_utf8();
        }
    }
    found.push(line[start..].trim());
    if quoted {
        return Err(invalid());
    }
    Ok(found)
}
/// What became of the partition that a script line describes.
enum Made {
    /// It has this number.
    Number(usize),
    /// It cannot have the place that the line gives it, or anything else that
    /// is told here first.
    No(Option<String>, &'static str),
}
const INVALID: &str = "Invalid argument";
const RANGE: &str = "Numerical result out of range";
const NO_SPACE: &str = "No space left on device";
impl Made {
    fn no(text: impl Into<String>, why: &'static str) -> Result<Self> {
        Ok(Self::No(Some(text.into()), why))
    }
}
/// Add the partition that a script line describes. `was` is the partition the
/// line changes, whose fields it keeps where it is silent. Its numbers count sectors of UNIT
/// bytes.
fn add(t: &mut Table, slot: Option<usize>, was: Option<Partition>, line: &str, unit: usize) -> Result<Made> {
    let mut p = match &was {
        Some(p) => p.clone(),
        None => Partition {
            start: 0,
            size: 0,
            kind: t.usual_kind(slot.or_else(|| t.slots.iter().position(Option::is_none)).unwrap_or(0)).into(),
            boot: false,
            uuid: random()?,
            name: String::new(),
            attributes: 0,
            entry: None,
        },
    };
    // `+` takes all the room there is, even for a partition that has a size.
    let mut fill = was.is_none();
    let named = line.contains('=');
    let place = |what: &str, v: &str, old: Option<usize>, sector: usize| {
        moved(v, old, [unit, sector]).inspect_err(|_| {
            if unit != sector && decimal(v.trim_start_matches(['+', '-'])).is_some_and(|v| v.parse::<usize>().is_ok()) {
                let _ = paint::warn(&format!("Can't recalculate partition {what} to the device sectors"));
            }
        })
    };
    let mut start = None;
    let mut size = None;
    let mut flags = None;
    for (j, field) in fields(line)?.into_iter().enumerate() {
        if j == 1 && !named && field == "+" {
            fill = true;
        }
        if matches!(field, "" | "-" | "+") {
            continue;
        }
        let (key, v) = if let Some((key, v)) = field.split_once('=') {
            let v = v.trim();
            // A name keeps its quotes until they are taken off below.
            (key.trim(), if key == "name" { v } else { v.trim_matches('"') })
        } else if field == "bootable" || field == "*" {
            ("bootable", "")
        } else if !named {
            (
                *["start", "size", "type"].get(j).ok_or_else(invalid)?,
                field.trim_matches('"'),
            )
        } else {
            return Err(invalid());
        };
        match key {
            "start" | "size" if v == "-" => {}
            "start" => start = Some(place("start", v, was.as_ref().map(|p| p.start), t.sector)?.0),
            "size" if v == "+" => fill = true,
            "size" => size = Some(place("size", v, was.as_ref().map(|p| p.size), t.sector)?),
            "type" | "Id" => p.kind = kind(t.scheme, v)?,
            // Others have no such flag, and the reference takes the word there too, as in a
            // dump of a DOS table that gets another label.
            "bootable" => p.boot = t.is_dos(),
            "name" if t.is_gpt() => p.name = unescaped(v.trim_matches('"')).ok_or_else(invalid)?,
            "uuid" if t.is_gpt() => p.uuid = Uuid::parse(v.as_bytes()).ok_or_else(invalid)?,
            "attrs" if t.is_gpt() => p.attributes = attributes(v.trim_matches('"'))?,
            "attrs" if matches!(t.scheme, Scheme::Sun | Scheme::Sgi) => flags = Some(v.trim_matches('"')),
            _ => return Err(invalid()),
        }
    }
    let marked = |t: &mut Table, made: Made| {
        if let (Made::Number(i), Some(flags)) = (&made, flags) {
            t.set_flags(i - 1, flags).map_err(|_| invalid())?;
        }
        Ok(made)
    };
    let Some(was) = was else {
        let made = match t.scheme {
            Scheme::Dos | Scheme::Gpt => new(t, slot, p, start, size)?,
            _ => new_foreign(t, slot, p, start, size.map(|(n, _)| n))?,
        };
        return marked(t, made);
    };
    let i = slot.ok_or_else(invalid)?;
    p.start = start.unwrap_or(p.start);
    if let Some(why) = misplaced(t, i, &p).filter(|_| start.is_some() && p.start != was.start && !t.is_dos() && !t.is_gpt()) {
        return Ok(Made::No(Some(why), INVALID));
    }
    if let Some((size, _)) = size {
        p.size = size;
    } else if fill {
        // A partition that is there may end off the grain, as one that takes
        // the last sectors does, and must not shrink.
        p.size = t.limit(p.start, t.is_logical(i)).saturating_sub(p.start);
    }
    // The first MiB of a DOS disk often holds a boot loader, so a partition does
    // not move down into it.
    if t.is_dos() && p.start < was.start.min(t.grain()) {
        return Ok(Made::No(None, INVALID));
    }
    let same = (p.start, p.size) == (was.start, was.size);
    let kind = std::mem::replace(&mut p.kind, was.kind.clone());
    t.slots[i] = Some(p);
    if let Err(e) = t.retype(i, &kind) {
        return Ok(Made::No(Some(e.to_string()), INVALID));
    }
    t.slots[i].as_mut().ok_or_else(invalid)?.kind = kind;
    match t.validate() {
        Err(_) if !same => Ok(Made::No(None, INVALID)),
        done => done.map(|()| Made::Number(i + 1)).and_then(|made| marked(t, made)),
    }
}
/// Give the new partition P its place in a table that is neither DOS nor GPT.
fn new_foreign(
    t: &mut Table,
    slot: Option<usize>,
    mut p: Partition,
    start: Option<usize>,
    size: Option<usize>,
) -> Result<Made> {
    let i = match slot.or_else(|| t.slots.iter().position(Option::is_none)) {
        Some(i) if i < t.slots.len() => i,
        _ => return Ok(Made::No(None, RANGE)),
    };
    // The line for a partition that a new label has by itself takes its place.
    let made = slot.is_some() && t.own.made == Some(i);
    if made {
        t.slots[i] = None;
    }
    let usual = t.usual_place(i, &p).filter(|(at, _)| *at == 0 || is_free(t, *at, false));
    (p.start, p.size) = (start.unwrap_or(0), size.unwrap_or(0));
    p.start = match start {
        Some(at) if t.stands_for_all(i, &p) && at <= t.last => at,
        Some(at) => match misplaced(t, i, &p) {
            Some(why) => return Made::no(why, RANGE),
            None if (t.first..=t.last).contains(&at) && !is_taken(t, at) => at,
            None => return Made::no(format!("Start sector {at} out of range."), RANGE),
        },
        None => match usual.or_else(|| t.areas().into_iter().find(|(_, n)| *n >= size.unwrap_or(1))) {
            Some((at, _)) => at,
            None => return Made::no(full(t), NO_SPACE),
        },
    };
    let room = match t.stands_for_all(i, &p) {
        true => t.last + 1 - p.start,
        false => t.limit(p.start, false) - p.start,
    };
    p.size = match (size, usual) {
        (Some(n), _) if n > room => return Made::no(full(t), NO_SPACE),
        (Some(n), _) => n,
        (None, Some((at, n))) if at == p.start => n.min(room),
        _ => room,
    };
    let slot = t.slots.get_mut(i).filter(|slot| slot.is_none());
    *slot.ok_or_else(invalid)? = Some(p);
    t.validate()?;
    if made {
        t.own.made = None;
    }
    // One that takes its place by custom is no surprise.
    if let Some(text) = t.warning(i + 1).filter(|_| start.is_some()) {
        paint::warn(&text)?;
    }
    Ok(Made::Number(i + 1))
}
/// Give the new partition P its place: the one asked for, or the default.
fn new(
    t: &mut Table,
    slot: Option<usize>,
    mut p: Partition,
    start: Option<usize>,
    size: Option<(usize, bool)>,
) -> Result<Made> {
    let free = t.slots.iter().position(Option::is_none);
    let logical = match (slot, t.extended()) {
        _ if t.is_gpt() => false,
        (Some(i), _) if i < 4 => false,
        (Some(_), None) => {
            let text = "Extended partition does not exists. Failed to add logical partition.";
            return Made::no(text, INVALID);
        }
        (Some(_), _) => true,
        (None, None) => false,
        // A start tells where. Without one, primary partitions come first.
        (None, Some((_, outer))) => match start {
            Some(at) if at > outer.start && at <= outer.last() => true,
            _ => free.is_none() || gaps(t).is_empty(),
        },
    };
    if logical {
        if let Err(e) = t.room_for_another() {
            return Made::no(e.to_string(), INVALID);
        }
    }
    if t.is_outer(&p) && (logical || t.extended().is_some()) {
        return Made::no(bu_part::ANOTHER, INVALID);
    }
    let least = size.map_or(1, |(n, _)| n);
    p.start = match start {
        Some(at) if is_free(t, at, logical) => at,
        Some(at) => {
            let text = match t.is_gpt() {
                true => format!("Sector {at} already used."),
                false => format!("Start sector {at} out of range."),
            };
            return Made::no(text, RANGE);
        }
        None => match place(t, least, logical) {
            Some(at) => at,
            None => return Made::no(full(t), NO_SPACE),
        },
    };
    let end = t.limit(p.start, logical);
    let room = end - p.start;
    p.size = match size {
        None => whole(t, p.start, end - 1),
        Some((n, _)) if n > room && !t.is_gpt() => return Made::no(full(t), NO_SPACE),
        // A size with a unit is as good as the room allows, and ends before the
        // last multiple of the alignment that is free.
        Some((n, exact)) if n > room => {
            let grain = t.grain();
            let last = p.start + whole(t, p.start, end - 1) - 1;
            let stop = last / grain * grain;
            if !exact && grain > 1 && stop > p.start {
                stop - p.start
            } else {
                let wrong = format!("Sector {end} already used.");
                if end <= t.last {
                    return Made::no(wrong, RANGE);
                }
                let asked = p.start.saturating_add(n) - 1;
                let wrong = "The last usable GPT sector is";
                let wrong = format!("{wrong} {}, but {asked} is requested.", t.last);
                return Made::no(wrong, INVALID);
            }
        }
        Some((n, true)) => n,
        Some((0, false)) => return Err(invalid()),
        Some((n, false)) => rounded(t, p.start, n).min(room),
    };
    let i = if logical {
        t.add_logical(p)?
    } else {
        let i = slot.or(free).ok_or_else(invalid)?;
        let slot = t.slots.get_mut(i).filter(|slot| slot.is_none());
        *slot.ok_or_else(invalid)? = Some(p);
        i
    };
    t.validate()?;
    Ok(Made::Number(i + 1))
}
/// What is said when no free area is large enough.
pub fn full(t: &Table) -> &'static str {
    match t.is_gpt() {
        true => "No enough free sectors available.",
        false => "No free sectors available.",
    }
}
pub fn node(path: &[u8], i: usize) -> Vec<u8> {
    let mut b = path.to_vec();
    if path.last().is_some_and(u8::is_ascii_digit) {
        b.push(b'p')
    }
    b.extend(i.to_string().as_bytes());
    b
}
fn quoted(out: &mut impl Write, bytes: &[u8]) -> Result<()> {
    write!(out, "\"")?;
    let mut rest = bytes;
    while let [b, after @ ..] = rest {
        rest = after;
        match (b, after) {
            (b'"' | b'\\', _) => out.write_all(&[b'\\', *b])?,
            (0..=31 | 127, _) => write!(out, "\\u{b:04x}")?,
            // The control characters after 127, which UTF-8 has in two bytes.
            (0xc2, [next @ 0x80..=0x9f, after @ ..]) => {
                write!(out, "\\u{next:04x}")?;
                rest = after
            }
            _ => out.write_all(&[*b])?,
        }
    }
    write!(out, "\"")
}
/// A name with each byte of a control character as \xNN, since anyone may have
/// written the disk that it comes from, and it goes to a terminal.
pub fn plain(name: &str) -> String {
    let mut text = String::new();
    for c in name.chars() {
        if c.is_control() {
            let bytes = c.to_string().into_bytes();
            text.extend(bytes.iter().map(|b| format!("\\x{b:02x}")))
        } else {
            text.push(c)
        }
    }
    text
}
/// The name that a script has with some bytes as \xNN.
fn unescaped(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("\\x") {
        bytes.extend(before.bytes());
        match after
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            Some(b) => {
                bytes.push(b);
                rest = &after[2..]
            }
            None => {
                bytes.extend(b"\\x");
                rest = after
            }
        }
    }
    bytes.extend(rest.bytes());
    String::from_utf8(bytes).ok()
}
/// The lines of a dump that its table needs besides those of every table. What no script can
/// hold is told.
pub fn headers(t: &Table) -> Result<Vec<(&'static str, String)>> {
    let names: Vec<_> = t.file_names().iter().map(|name| plain(name)).collect();
    if !names.is_empty() {
        paint::warn(&format!("A script does not hold the files in the volume header: {}. Keep a copy of the sectors before the first partition too.", names.join(", ")))?;
    }
    t.headers()
}
pub fn dump(out: &mut impl Write, t: &Table, path: &[u8], json: bool) -> Result<()> {
    let grain = Some(t.grain() * t.sector).filter(|&grain| grain != 1 << 20);
    if json {
        write!(out, "{{\n   \"partitiontable\": {{\n      \"label\": \"{}\",\n", t.label())?;
        if !t.id.is_empty() {
            writeln!(out, "      \"id\": \"{}\",", t.id)?
        }
        write!(out, "      \"device\": ")?;
        quoted(out, path)?;
        writeln!(out, ",\n      \"unit\": \"sectors\",")?;
        if t.is_gpt() {
            writeln!(
                out,
                "      \"firstlba\": {},\n      \"lastlba\": {},",
                t.first, t.last
            )?;
            if t.slots.len() != 128 {
                writeln!(out, "      \"table-length\": \"{}\",", t.slots.len())?
            }
        }
        if let Some(grain) = grain {
            writeln!(out, "      \"grain\": \"{grain}\",")?
        }
        write!(out, "      \"sectorsize\": {}", t.sector)?;
        if t.parts().next().is_none() {
            return writeln!(out, "\n   }}\n}}");
        }
        write!(out, ",\n      \"partitions\": [")?;
        for (k, (i, p)) in t.parts().enumerate() {
            let flags = t.flags(i - 1);
            // The objects join as the reference writes them.
            write!(out, "{}", if k > 0 { "," } else { "\n         " })?;
            write!(out, "{{\n            \"node\": ")?;
            quoted(out, &node(path, i))?;
            write!(out,",\n            \"start\": {},\n            \"size\": {},\n            \"type\": \"{}\"",p.start,p.size,p.kind)?;
            if t.is_gpt() {
                write!(
                    out,
                    ",\n            \"uuid\": \"{}\"",
                    p.uuid.to_string().to_ascii_uppercase()
                )?;
                if !p.name.is_empty() {
                    write!(out, ",\n            \"name\": ")?;
                    quoted(out, p.name.as_bytes())?
                }
                if p.attributes != 0 {
                    write!(out, ",\n            \"attrs\": \"{}\"", attribute_text(p.attributes))?
                }
            }
            if !flags.is_empty() {
                write!(out, ",\n            \"attrs\": \"{flags}\"")?
            }
            if p.boot {
                write!(out, ",\n            \"bootable\": true")?
            }
            write!(out, "\n         }}")?
        }
        writeln!(out, "\n      ]\n   }}\n}}")
    } else {
        writeln!(out, "label: {}", t.label())?;
        if !t.id.is_empty() {
            writeln!(out, "label-id: {}", t.id)?
        }
        write!(out, "device: ")?;
        out.write_all(path)?;
        writeln!(out, "\nunit: sectors")?;
        if t.is_gpt() {
            writeln!(out, "first-lba: {}\nlast-lba: {}", t.first, t.last)?;
            if t.slots.len() != 128 {
                writeln!(out, "table-length: {}", t.slots.len())?
            }
        }
        if let Some(grain) = grain {
            writeln!(out, "grain: {grain}")?
        }
        writeln!(out, "sector-size: {}", t.sector)?;
        for (key, value) in headers(t)? {
            writeln!(out, "{key}: {value}")?
        }
        if t.parts().next().is_some() {
            writeln!(out)?
        }
        for (i, p) in t.parts() {
            out.write_all(&node(path, i))?;
            write!(
                out,
                " : start={:12}, size={:12}, type={}",
                p.start, p.size, p.kind
            )?;
            if p.boot {
                write!(out, ", bootable")?
            }
            let flags = t.flags(i - 1);
            if !flags.is_empty() {
                write!(out, ", attrs=\"{flags}\"")?
            }
            if t.is_gpt() {
                write!(out, ", uuid={}", p.uuid.to_string().to_ascii_uppercase())?;
                if !p.name.is_empty() {
                    write!(
                        out,
                        ", name=\"{}\"",
                        plain(&p.name.replace('\\', "\\x5c").replace('"', "\\x22"))
                    )?
                }
                if p.attributes != 0 {
                    write!(out, ", attrs=\"{}\"", attribute_text(p.attributes))?
                }
            }
            writeln!(out)?
        }
        Ok(())
    }
}
pub fn human(bytes: usize, verbose: bool) -> String {
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024. && unit < 4 {
        unit += 1;
        v /= 1024.
    }
    let number = format!("{v:.prec$}", prec = if verbose { 2 } else { 1 });
    let number = number.trim_end_matches('0').trim_end_matches('.');
    let suffix = if verbose {
        [" B", " KiB", " MiB", " GiB", " TiB"]
    } else {
        ["B", "K", "M", "G", "T"]
    };
    format!("{number}{}", suffix[unit])
}
/// How the partitions are shown.
#[derive(Clone, Copy, Default)]
pub struct View<'a> {
    /// Sizes in bytes rather than with a unit.
    pub bytes: bool,
    /// The columns and the header lines of `fdisk --list-details`.
    pub details: bool,
    /// The partitions alone, without the lines on the disk.
    pub quiet: bool,
    /// Positions in cylinders of 255 heads and 63 sectors.
    pub cylinders: bool,
    /// The columns asked for: a list, or one to add after a plus sign.
    pub output: Option<&'a OsStr>,
    /// The bytes of a sector, where the user names them.
    pub sector: Option<usize>,
}
/// The value of --sector-size.
pub fn sector_size(value: &str) -> Result<usize> {
    match value.parse() {
        Ok(size @ (512 | 1024 | 2048 | 4096)) => Ok(size),
        Ok(_) => Err(Error::other("invalid sector size argument")),
        Err(_) => Err(Error::other(format!("invalid sector size argument: '{value}'"))),
    }
}
/// The bytes of a sector of the disk, unless the user named them.
pub fn sector(f: &std::fs::File, given: Option<usize>) -> Result<usize> {
    given.map_or_else(|| bu_probe::sector(f).map(|size| size as usize), Ok)
}
/// The table of a disk.
pub fn load(f: &mut std::fs::File, given: Option<usize>) -> Result<Option<Table>> {
    let sector = sector(f, given)?;
    Table::load_as(f, sector)
}
/// The heads, and the sectors of a track, that every disk is given.
const GEOMETRY: [usize; 2] = [255, 63];
/// The cylinders, the heads, and the sectors of a track of a disk, which some tables tell.
fn shape(sectors: usize, t: Option<&Table>) -> [usize; 3] {
    match t {
        Some(t) if !t.is_dos() && !t.is_gpt() => t.own.shape,
        _ => [sectors / (GEOMETRY[0] * GEOMETRY[1]), GEOMETRY[0], GEOMETRY[1]],
    }
}
/// Show a disk with this many bytes, in sectors of SECTOR bytes, and its table.
pub fn list(
    out: &mut impl Write,
    path: &[u8],
    [bytes, sector]: [usize; 2],
    table: Option<&Table>,
    view: View<'_>,
) -> Result<()> {
    if view.quiet {
        return table.map_or(Ok(()), |t| parts(out, path, t, view));
    }
    head(out, path, [bytes, sector], table, view)?;
    let Some(t) = table else { return Ok(()) };
    identity(out, t)?;
    if view.details {
        more(out, t)?;
    }
    parts(out, path, t, view)
}
/// What is told of a disk before its table.
fn head(
    out: &mut impl Write,
    path: &[u8],
    [bytes, sector]: [usize; 2],
    table: Option<&Table>,
    view: View<'_>,
) -> Result<()> {
    // Only whole sectors count.
    let bytes = bytes / sector * sector;
    let [on, off] = paint::bold();
    write!(out, "{on}Disk ")?;
    out.write_all(path)?;
    write!(
        out,
        ": {}, {bytes} bytes, {} sectors\n{off}",
        human(bytes, true),
        bytes / sector
    )?;
    let [cylinders, heads, track] = shape(bytes / sector, table);
    if table.is_some_and(|t| view.cylinders || !t.is_dos() && !t.is_gpt()) {
        writeln!(out, "Geometry: {heads} heads, {track} sectors/track, {cylinders} cylinders")?;
    }
    if view.cylinders {
        let all = heads * track;
        writeln!(out, "Units: cylinders of {all} * {sector} = {} bytes", all * sector)?
    } else {
        writeln!(out, "Units: sectors of 1 * {sector} = {sector} bytes")?
    }
    let [physical, least, best] = sizes(path, sector);
    writeln!(out, "Sector size (logical/physical): {sector} bytes / {physical} bytes\nI/O size (minimum/optimal): {least} bytes / {best} bytes")
}
/// What a table has besides its partitions.
fn more(out: &mut impl Write, t: &Table) -> Result<()> {
    match t.scheme {
        Scheme::Gpt => writeln!(
            out,
            "First usable LBA: {}\nLast usable LBA: {}\nAlternative LBA: {}\nPartition entries starting LBA: 2\nAllocated partition entries: {}\nPartition entries ending LBA: {}",
            t.first,
            t.last,
            t.sectors - 1,
            t.slots.len(),
            t.low() - 1
        ),
        Scheme::Sun => writeln!(
            out,
            "Label ID: {}\nRpm: {}\nAlternate cylinders: {}\nPhysical cylinders: {}\nExtra sects/cyl: {}\nInterleave: {}",
            plain(&t.sun_text()),
            t.sun('o'),
            t.sun('a'),
            t.sun('y'),
            t.sun('e'),
            t.sun('i')
        ),
        Scheme::Sgi => {
            let [physical, extra, interleave] = t.sgi_shape();
            writeln!(
                out,
                "Physical cylinders: {physical}\nExtra sects/cyl: {extra}\nInterleave: {interleave}\nBootfile: {}",
                plain(&t.boot_file())
            )
        }
        Scheme::Bsd => drive(out, t),
        _ => Ok(()),
    }
}
/// What a BSD label says of the drive.
pub fn drive(out: &mut impl Write, t: &Table) -> Result<()> {
    let drive = t.drive();
    let kind = match drive.kind {
        2 => "MSCP".into(),
        4 => "SCSI".into(),
        5 => "ESDI".into(),
        6 => "ST506".into(),
        kind => format!("{kind}"),
    };
    writeln!(out, "Type: {kind}\nDisk: {}\nPackname: {}", plain(&drive.name), plain(&drive.pack))?;
    writeln!(out, "Flags: {}", if drive.flags == 0 { String::new() } else { format!("{:#x}", drive.flags) })?;
    let [bytes, _, heads, cylinders, cylinder, _] = drive.sizes;
    let [rpm, interleave, skew, turn] = drive.turns;
    let [switch, seek] = drive.times;
    let numbers = [
        ("Bytes/Sector", bytes),
        ("Tracks/Cylinder", heads),
        ("Sectors/Cylinder", cylinder),
        ("Cylinders", cylinders),
        ("Rpm", rpm),
        ("Interleave", interleave),
        ("Trackskew", skew),
        ("Cylinderskew", turn),
        ("Headswitch", switch),
        ("Track-to-track seek", seek),
    ];
    numbers.iter().try_for_each(|(name, n)| writeln!(out, "{name}: {n}"))
}
/// The physical sector size of a disk, and its smallest and best sizes for
/// reading and writing, as sysfs has them. An image file has sectors only, of SECTOR bytes.
fn sizes(path: &[u8], sector: usize) -> [usize; 3] {
    let read = |name: &str| {
        let file = std::fs::canonicalize(OsStr::from_bytes(path)).ok()?;
        let rest = file.strip_prefix("/dev").ok()?.file_name()?;
        let dir = Path::new("/sys/class/block").join(rest);
        let dir = dir.canonicalize().ok()?;
        // A partition's are those of its disk.
        let text = [dir.join("queue"), dir.join("../queue")]
            .iter()
            .find_map(|d| std::fs::read_to_string(d.join(name)).ok())?;
        text.trim().parse().ok().filter(|&n: &usize| n > 0)
    };
    let physical = read("physical_block_size").unwrap_or(0).max(sector);
    let least = read("minimum_io_size").unwrap_or(0).max(physical);
    [physical, least, read("optimal_io_size").unwrap_or(least)]
}
fn identity(out: &mut impl Write, t: &Table) -> Result<()> {
    writeln!(out, "Disklabel type: {}", t.label())?;
    match t.id.is_empty() {
        true => Ok(()),
        false => writeln!(out, "Disk identifier: {}", t.id),
    }
}
const DOS_COLUMNS: &[&str] = &[
    "Device",
    "Boot",
    "Start",
    "End",
    "Sectors",
    "Cylinders",
    "Size",
    "Id",
    "Type",
    "Start-C/H/S",
    "End-C/H/S",
    "Attrs",
];
const GPT_COLUMNS: &[&str] = &[
    "Device",
    "Start",
    "End",
    "Sectors",
    "Size",
    "Type",
    "Type-UUID",
    "Attrs",
    "Name",
    "UUID",
];
/// The columns of a table that is neither DOS nor GPT.
fn foreign_columns(scheme: Scheme) -> &'static [&'static str] {
    match scheme {
        Scheme::Sun => &["Device", "Start", "End", "Sectors", "Cylinders", "Size", "Id", "Type", "Flags"],
        Scheme::Sgi => &["Device", "Start", "End", "Sectors", "Cylinders", "Size", "Id", "Type", "Attrs"],
        _ => &["Slice", "Start", "End", "Sectors", "Cylinders", "Size", "Type", "Fsize", "Bsize", "Cpg"],
    }
}
/// Every column of a table.
pub fn all_columns(t: &Table) -> &'static [&'static str] {
    match t.scheme {
        Scheme::Gpt => GPT_COLUMNS,
        Scheme::Dos => DOS_COLUMNS,
        scheme => foreign_columns(scheme),
    }
}
pub fn columns(t: &Table, view: View<'_>) -> Result<Vec<&'static str>> {
    let foreign: Vec<_> = foreign_columns(t.scheme)
        .iter()
        .filter(|column| match **column {
            "Cylinders" => view.cylinders,
            "Sectors" => !view.cylinders,
            "Size" | "Type" => t.scheme != Scheme::Sgi || !view.details,
            _ => true,
        })
        .copied()
        .collect();
    let usual: &[&'static str] = match (t.is_gpt(), view.details, view.cylinders) {
        _ if !t.is_dos() && !t.is_gpt() => &foreign,
        (true, true, _) => &[
            "Device",
            "Start",
            "End",
            "Sectors",
            "Type-UUID",
            "UUID",
            "Name",
            "Attrs",
        ],
        (true, _, true) => &["Device", "Start", "End", "Size", "Type"],
        (true, ..) => &["Device", "Start", "End", "Sectors", "Size", "Type"],
        (_, true, _) => &[
            "Device",
            "Boot",
            "Start",
            "End",
            "Sectors",
            "Id",
            "Type",
            "Start-C/H/S",
            "End-C/H/S",
            "Attrs",
        ],
        (.., true) => &[
            "Device",
            "Boot",
            "Start",
            "End",
            "Cylinders",
            "Size",
            "Id",
            "Type",
        ],
        _ => &[
            "Device", "Boot", "Start", "End", "Sectors", "Size", "Id", "Type",
        ],
    };
    let Some(output) = view.output else {
        return Ok(usual.to_vec());
    };
    let text = output.to_string_lossy();
    let (mut found, names) = match text.strip_prefix('+') {
        Some(more) => (usual.to_vec(), more),
        None => (Vec::new(), text.as_ref()),
    };
    for name in names.split(',') {
        let known = all_columns(t).iter().find(|c| c.eq_ignore_ascii_case(name));
        found.push(
            *known.ok_or_else(|| Error::other(format!("{} unknown column: {name}", t.label())))?,
        );
    }
    Ok(found)
}
/// The columns of one partition, as text.
pub fn cell(
    t: &Table,
    path: &[u8],
    i: usize,
    p: &Partition,
    column: &str,
    view: View<'_>,
) -> Vec<u8> {
    let last = p.last();
    let [_, heads, track] = shape(t.sectors, Some(t));
    let cylinder = (heads * track).max(1);
    let unit = |sector| match view.cylinders {
        true => sector / cylinder + 1,
        false => sector,
    };
    match column {
        "Device" => return node(path, i),
        "Slice" => char::from(b'a' + i as u8 - 1).into(),
        "Fsize" => t.fragments(i - 1)[0].to_string(),
        "Bsize" => t.fragments(i - 1)[1].to_string(),
        "Cpg" => t.fragments(i - 1)[2].to_string(),
        "Flags" => t.flags(i - 1),
        "Attrs" if !t.is_dos() && !t.is_gpt() => t.flags(i - 1),
        "Boot" if p.boot => "*".into(),
        "Start" => unit(p.start).to_string(),
        "End" => unit(last).to_string(),
        "Sectors" => p.size.to_string(),
        "Cylinders" => p.size.div_ceil(cylinder).to_string(),
        "Size" if view.bytes || view.details && !t.is_gpt() => (p.size * t.sector).to_string(),
        "Size" => human(p.size * t.sector, false),
        "Id" => p.kind.clone(),
        "Type" => description(t.scheme, &p.kind).to_string(),
        "Type-UUID" => p.kind.clone(),
        "Start-C/H/S" => return p.positions()[0].clone().into(),
        "End-C/H/S" => return p.positions()[1].clone().into(),
        "Attrs" if t.is_gpt() => {
            attribute_text(p.attributes)
        }
        "Attrs" if p.boot => "80".into(),
        "Name" => plain(&p.name),
        "UUID" => p.uuid.to_string().to_ascii_uppercase(),
        _ => String::new(),
    }
    .into_bytes()
}
pub fn parts(out: &mut impl Write, path: &[u8], t: &Table, view: View<'_>) -> Result<()> {
    let columns = columns(t, view)?;
    let rows: Vec<Vec<Vec<u8>>> = t
        .parts()
        .map(|(i, p)| {
            let cells = columns.iter().map(|c| cell(t, path, i, p, c, view));
            cells.collect()
        })
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    let titles: Vec<Vec<u8>> = columns.iter().map(|c| c.as_bytes().to_vec()).collect();
    let length = |cell: &[u8]| String::from_utf8_lossy(cell).chars().count();
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(k, &title)| {
            let data = rows.iter().map(|r| length(&r[k])).max().unwrap_or(0);
            match title {
                // At least ten, unless the names are shorter than the title.
                "Device" if data < title.len() => title.len(),
                "Device" => data.max(10),
                "Start" | "End" | "Sectors" | "Cylinders" | "Size" => width(data, title),
                "Type" if t.scheme == Scheme::Bsd => data.max(8),
                _ => data.max(title.len()),
            }
        })
        .collect();
    if !view.quiet {
        writeln!(out)?
    }
    let [on, off] = paint::bold();
    for (n, row) in [&titles].into_iter().chain(&rows).enumerate() {
        let [on, off] = if n == 0 { [on, off] } else { [""; 2] };
        for (k, cell) in row.iter().enumerate() {
            let last = k + 1 == row.len();
            let pad = widths[k].saturating_sub(length(cell));
            let right = match columns[k] {
                "Device" | "Slice" | "Boot" | "Type" | "Type-UUID" | "Name" | "UUID" => false,
                "Attrs" => !t.is_gpt(),
                _ => true,
            };
            write!(out, "{on}")?;
            // Nothing is padded at the end of a line but a number.
            if right && !(last && cell.is_empty()) {
                write!(out, "{:pad$}", "")?
            }
            out.write_all(cell)?;
            if !right && !last {
                write!(out, "{:pad$}", "")?
            }
            write!(out, "{off}")?;
            out.write_all(if last { b"\n" } else { b" " })?
        }
    }
    // The whole disk of a Sun label is the third partition by custom.
    let counts = |i: usize, p: &Partition| t.scheme != Scheme::Sun || !t.stands_for_all(i - 1, p);
    let starts: Vec<_> = t.parts().filter(|(i, p)| counts(*i, p)).map(|(_, p)| p.start).collect();
    if !starts.is_sorted() && !view.quiet {
        writeln!(out, "\nPartition table entries are not in disk order.")?
    }
    Ok(())
}
/// What the table check has to say.
pub fn verify(out: &mut impl Write, t: &Table) -> Result<()> {
    let mut problems = t.problems();
    if t.is_gpt() {
        let wrong = "MyLBA mismatch with real position at backup header.";
        problems = t.displaced.then(|| wrong.into()).into_iter().collect();
    }
    if !problems.is_empty() {
        out.flush()?;
        for problem in &problems {
            paint::warn(problem)?;
        }
        if !t.is_dos() && !t.is_gpt() {
            return Ok(());
        }
        let many = if problems.len() == 1 { "" } else { "s" };
        return paint::warn(&format!("{} error{many} detected.", problems.len()));
    }
    writeln!(out, "No errors detected.")?;
    if t.is_gpt() {
        // Every free sector counts here, aligned or not.
        let mut taken: Vec<_> = t.parts().map(|(_, p)| (p.start, p.start + p.size)).collect();
        taken.sort_unstable();
        taken.push((t.last + 1, t.last + 1));
        let (mut free, mut at) = (Vec::new(), t.first);
        for (start, end) in taken {
            free.extend((start > at).then(|| start - at));
            at = at.max(end);
        }
        let left: usize = free.iter().sum();
        write!(
            out,
            "Header version: 1.0\nUsing {} out of {} partitions.\nA total of {left} free sectors is available in {} segment",
            t.parts().count(),
            t.slots.len(),
            free.len(),
        )?;
        if free.len() == 1 {
            return writeln!(out, ".");
        }
        let most = free.iter().max().copied().unwrap_or(0) as u64 * t.sector as u64;
        writeln!(out, "s (the largest is {}).", bu_part::units::long(most))
    } else if !t.is_dos() {
        Ok(())
    } else {
        let (all, taken) = (t.sectors, t.taken());
        match all.cmp(&taken) {
            std::cmp::Ordering::Equal => Ok(()),
            std::cmp::Ordering::Less => writeln!(
                out,
                "Total allocated sectors {taken} greater than the maximum {all}."
            ),
            std::cmp::Ordering::Greater => writeln!(
                out,
                "Remaining {} unallocated {}-byte sectors.",
                all - taken,
                t.sector
            ),
        }
    }
}
fn run(p: &Parsed<'_>, out: &mut impl Write, name: &str) -> Result<u8> {
    let mut mode = change::Mode::default();
    let (mut append, mut one, mut label) = (false, None, None);
    let mut action = "";
    let mut view = View::default();
    let color = p.options.iter().rev().find(|o| o.name == "color");
    paint::choose(color.map(|o| o.value))?;
    for o in &p.options {
        if o.name == "relocate" {
            mode.mini = match o.value.map(OsStr::as_bytes) {
                Some(b"gpt-bak-std") => false,
                Some(b"gpt-bak-mini") => true,
                _ => {
                    report(name, &[b"unsupported relocation operation"])?;
                    return Ok(1);
                }
            }
        }
        match o.name {
            "color" => {}
            "lock" => mode.lock = Some(o.value),
            "move-data" => mode.carry = Some(o.value),
            "move-use-fsync" => mode.settle = true,
            "Linux" => report(name, &[b"--Linux option is unnecessary and deprecated"])?,
            "unit" if o.value.is_some_and(|v| v == "S") => {}
            "unit" => {
                let value = o.value.unwrap_or_default();
                report(name, &[b"unsupported unit '", value.as_bytes(), b"'"])?;
                return Ok(1);
            }
            "quiet" => {
                mode.quiet = true;
                view.quiet = true
            }
            "no-act" => mode.no_act = true,
            "force" => mode.force = true,
            "no-reread" => mode.unchecked = true,
            "no-tell-kernel" => mode.silent = true,
            "backup" => mode.backup = mode.backup.or(Some(None)),
            "backup-file" => mode.backup = Some(o.value),
            "wipe" => mode.wipe = wipe::Wipe::read(o.value)?,
            "wipe-partitions" => mode.wipe_partitions = wipe::Wipe::read(o.value)?,
            "bytes" => view.bytes = true,
            "output" => view.output = o.value,
            "sector-size" => {
                view.sector = Some(sector_size(&o.value.unwrap_or_default().to_string_lossy())?);
                mode.sector = view.sector;
            }
            "append" => append = true,
            "partno" => {
                let value = o.value.unwrap_or_default();
                match value.to_str().and_then(|s| s.parse().ok()) {
                    Some(n) if n > 0 => one = Some(n),
                    _ => {
                        let text: &[&[u8]] = &[
                            b"failed to parse partition number: '",
                            value.as_bytes(),
                            b"'",
                        ];
                        report(name, text)?;
                        return Ok(1);
                    }
                }
            }
            "label" => {
                let value = o.value.unwrap_or_default();
                label = value.to_str().and_then(Scheme::named);
                if label.is_none() {
                    report(name, &[b"unsupported label '", value.as_bytes(), b"'"])?;
                    return Ok(1);
                }
            }
            other if action.is_empty() || action == other => action = other,
            _ => return Err(Error::other("only one command may be given")),
        }
    }
    if mode.carry.is_some() && one.is_none() {
        report(name, &[b"--movedata requires -N"])?;
        return Ok(1);
    }
    match action {
        "list-types" => {
            writeln!(out, "Id  Name\n")?;
            for (code, name) in bu_part::types::table(label.unwrap_or(Scheme::Dos)) {
                writeln!(out, "{code:>2}  {name}")?;
            }
            return Ok(0);
        }
        "show-size" if p.operands.is_empty() => {
            let mut total = 0;
            for (path, bytes) in disks()? {
                out.write_all(path.as_os_str().as_bytes())?;
                writeln!(out, ": {:>9}", bytes / 1024)?;
                total += bytes / 1024;
            }
            if total > 0 {
                writeln!(out, "total: {total} blocks")?;
            }
            return Ok(0);
        }
        "list" | "list-free" | "verify" | "show-geometry" if p.operands.is_empty() => {
            list_disks(name, action, view, out)?;
            return Ok(0);
        }
        "delete" | "activate" | "disk-id" | "reorder" | "relocate" | "part-type" | "part-label" | "part-uuid"
        | "part-attrs" => return change::action(name, action, &p.operands, mode, out),
        _ => {}
    }
    let Some(&path) = p.operands.first() else {
        report(name, &[b"no disk device specified"])?;
        return Ok(1);
    };
    if matches!(action, "" | "dump" | "json" | "backup-pt-sectors" | "discard-free") && p.operands.len() > 1 {
        return Err(Error::other("unexpected arguments"));
    }
    if action == "discard-free" {
        return change::discard(name, path, mode, out);
    }
    if action == "backup-pt-sectors" {
        let Some(mut f) = open(name, path, false)? else {
            return Ok(1);
        };
        let table = load(&mut f, mode.sector)?;
        notes(table.as_ref())?;
        let Some(t) = table else {
            report(
                name,
                &[path.as_bytes(), b": does not contain a recognized partition table"],
            )?;
            return Ok(1);
        };
        let prefix = mode.backup.flatten();
        return backup::save(name, path, &mut f, &t, prefix, mode.quiet, out);
    }
    if action.is_empty() {
        if !mode.quiet && io::IsTerminal::is_terminal(&io::stdin()) {
            paint::welcome(out, "sfdisk")?;
            out.flush()?;
        }
        // A label is for a table that the script makes, so it changes nothing
        // for one that stays, in whatever order the options come.
        let plan = match one {
            Some(n) => change::Plan::One(n),
            None if append => change::Plan::Append,
            None => change::Plan::Replace(label),
        };
        if let Some(n) = one {
            let Some(mut f) = open(name, path, false)? else {
                return Ok(1);
            };
            if !change::changeable(name, path, load(&mut f, mode.sector)?.as_ref(), n)? {
                return Ok(1);
            }
        }
        if !change::copied(name, path, mode, out)? {
            return Ok(1);
        }
        let Some((mut f, claimed)) = change::open_disk(name, path, mode, true, out)? else {
            return Ok(1);
        };
        mode.claimed = claimed;
        let table = match load_grown(&mut f, mode.sector) {
            // A new table takes the place of one that is damaged too.
            Err(_) if matches!(plan, change::Plan::Replace(_)) => None,
            table => table?,
        };
        notes(table.as_ref())?;
        if let Some(t) = table
            .as_ref()
            .filter(|_| !matches!(plan, change::Plan::Replace(_)))
        {
            t.changeable()?;
        }
        return change::from_script(&mut f, table, path.as_bytes(), plan, mode, out);
    }
    let mut status = 0;
    let mut shown = false;
    for &path in &p.operands {
        if action == "verify" {
            // What is wrong goes to standard error, below the name of its disk.
            if std::mem::replace(&mut shown, true) {
                out.write_all(separator(action, view))?;
            }
            status = status.max(process(name, path, action, view, out)?);
            continue;
        }
        let mut text = Vec::new();
        let failed = process(name, path, action, view, &mut text)?;
        status = status.max(failed);
        // The space of a disk stays when there is nothing to show of it.
        if text.is_empty() && failed != 0 {
            continue;
        }
        if std::mem::replace(&mut shown, true) {
            out.write_all(separator(action, view))?;
        }
        out.write_all(&text)?
    }
    Ok(status)
}
/// What stands between two disks.
fn separator(action: &str, view: View<'_>) -> &'static [u8] {
    match action {
        "list" | "list-free" => b"\n\n",
        "verify" if !view.quiet => b" \n",
        _ => b"",
    }
}
/// The whole disks that the kernel lists and that have a device, which most have not in a
/// container. RAM disks are left out. The reference leaves out nothing but devices of its own
/// choosing, and shows RAM disks.
pub fn disks() -> Result<Vec<(std::path::PathBuf, u64)>> {
    let root = Path::new("/");
    let mut found = Vec::new();
    for d in bu_probe::devices::list(root)? {
        let dir = root.join(format!("sys/dev/block/{}:{}", d.major, d.minor));
        if d.major == 1 || dir.join("partition").exists() {
            continue;
        }
        let path = d.path(root);
        if !matches!(path.metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            found.push((path, d.bytes))
        }
    }
    Ok(found)
}
/// Carry out an action that only reads for every disk that can be read.
pub fn list_disks(name: &str, action: &str, view: View<'_>, out: &mut impl Write) -> Result<()> {
    let mut first = true;
    for (path, _) in disks()? {
        let mut text = Vec::new();
        if process(name, path.as_os_str(), action, view, &mut text)? != 0 {
            continue;
        }
        if !std::mem::take(&mut first) {
            out.write_all(separator(action, view))?;
        }
        out.write_all(&text)?
    }
    Ok(())
}
/// Read the table of a disk that is to be changed. It gets all of a disk that
/// has grown.
pub fn load_grown(f: &mut std::fs::File, given: Option<usize>) -> Result<Option<Table>> {
    let sectors = bu_probe::size(f)? as usize / sector(f, given)?;
    let mut table = load(f, given)?;
    if let Some(t) = &mut table {
        t.grow(sectors);
    }
    Ok(table)
}
/// Tell what is odd about a table that was read.
pub fn notes(t: Option<&Table>) -> Result<()> {
    for note in t.into_iter().flat_map(|t| &t.notes) {
        paint::warn(note)?
    }
    Ok(())
}
/// Write the reference's diagnostic, `NAME: MESSAGE`, keeping the bytes of
/// the image name inside MESSAGE.
fn report(name: &str, message: &[&[u8]]) -> Result<()> {
    let mut line = format!("{name}: ").into_bytes();
    message.iter().for_each(|part| line.extend_from_slice(part));
    line.push(b'\n');
    bu_sys::messages().write_all(&line)
}
/// Open an image as fdisk and sfdisk do. An image the system cannot open is
/// reported as the reference reports it (`cannot open NAME: REASON`, cases
/// missing and missing-bytes) and gives `None`; the caller exits with status 1.
pub fn open(name: &str, path: &OsStr, write: bool) -> Result<Option<std::fs::File>> {
    report_open(name, path, bu_probe::image(Path::new(path), write))
}
fn report_open(
    name: &str,
    path: &OsStr,
    file: Result<std::fs::File>,
) -> Result<Option<std::fs::File>> {
    // A file shorter than a sector is no disk.
    let file = file.and_then(|f| match bu_probe::size(&f)? {
        ..512 => Err(Error::from_raw_os_error(22)),
        _ => Ok(f),
    });
    opened(name, path, file)
}
fn opened(
    name: &str,
    path: &OsStr,
    file: Result<std::fs::File>,
) -> Result<Option<std::fs::File>> {
    match file {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error().is_some() || Path::new(path).is_dir() => {
            let reason = match e.raw_os_error() {
                Some(_) => bu_diag::file_error(&e),
                None => "Is a directory".into(),
            };
            report(
                name,
                &[b"cannot open ", path.as_bytes(), b": ", reason.as_bytes()],
            )?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
fn process(
    name: &str,
    path: &OsStr,
    action: &str,
    view: View<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    if action == "show-size" {
        let Some(f) = opened(name, path, bu_probe::image(Path::new(path), false))? else {
            return Ok(1);
        };
        writeln!(out, "{}", bu_probe::size(&f)? / 1024)?;
        return Ok(0);
    }
    let Some(mut f) = open(name, path, false)? else {
        return Ok(1);
    };
    let sector = sector(&f, view.sector)?;
    let len = bu_probe::size(&f)? as usize;
    let path = path.as_bytes();
    if action == "show-geometry" {
        if view.quiet {
            return Ok(0);
        }
        out.write_all(path)?;
        let cylinders = len / sector / (255 * 63);
        writeln!(out, ": {cylinders} cylinders, 255 heads, 63 sectors/track")?;
        return Ok(0);
    }
    let table = Table::load_as(&mut f, sector)?;
    notes(table.as_ref())?;
    let Some(t) = &table else {
        if action == "list" {
            return list(out, path, [len, sector], None, view).map(|_| 0);
        }
        // There is nothing between partitions that are not there.
        if action == "list-free" {
            return Ok(0);
        }
        if action == "verify" {
            if !view.quiet {
                heading(out, path)?;
                writeln!(out, "unrecognized partition table type")?;
            }
            return Ok(0);
        }
        // Cases no-table and json-no-table.
        report(
            name,
            &[path, b": does not contain a recognized partition table"],
        )?;
        return Ok(1);
    };
    match action {
        "list" => list(out, path, [len, sector], table.as_ref(), view)?,
        "list-free" => free(out, t, path, view)?,
        "verify" if view.quiet => {}
        "verify" => {
            heading(out, path)?;
            verify(out, t)?
        }
        _ => dump(out, t, path, action == "json")?,
    }
    Ok(0)
}
/// The line above what --verify says of a disk.
fn heading(out: &mut impl Write, path: &[u8]) -> Result<()> {
    let [on, off] = paint::bold();
    write!(out, "{on}")?;
    out.write_all(path)?;
    write!(out, ":\n{off}")
}
/// The free areas, as (start, sectors), from their first aligned sector. One at
/// the end of the disk that is smaller than the alignment is left out.
/// An extended partition takes all of its sectors here, so a primary one can
/// go into each area.
pub fn gaps(t: &Table) -> Vec<(usize, usize)> {
    let grain = t.grain();
    let used = t.parts().filter(|(i, p)| p.size > 0 && !t.is_logical(i - 1) && t.takes_room(i - 1, p));
    let taken = used.map(|(_, p)| (p.start, p.start + p.size)).collect();
    let first = t.begin().max(t.free_from()).next_multiple_of(grain);
    let mut found = between(taken, first, t.last + 1, grain, |end| end);
    found.retain(|&(start, n)| n >= grain || start + n <= t.last);
    found
}
/// The same, and the areas in an extended partition, as they are listed: one at
/// the end that is only as large as the alignment is left out too.
fn all_gaps(t: &Table) -> Vec<(usize, usize)> {
    let mut found = gaps(t);
    found.extend(logical_gaps(t));
    let ends = [Some(t.last), t.extended().map(|(_, p)| p.last())];
    found.retain(|&(start, n)| n > t.grain() || !ends.contains(&Some(start + n - 1)));
    found.sort_unstable();
    found
}
/// The free areas of an extended partition. They leave room for the boot record
/// of a new logical one, and end before the next boot record.
pub fn logical_gaps(t: &Table) -> Vec<(usize, usize)> {
    let grain = t.grain();
    let Some((_, outer)) = t.extended().filter(|(_, p)| p.size > 0) else {
        return Vec::new();
    };
    let end = (outer.start + outer.size).min(t.last + 1);
    let next = |end| end + grain;
    let logical = t.parts().filter(|(i, p)| *i > 4 && p.size > 0);
    let mut taken: Vec<_> = logical
        .map(|(_, p)| (p.start, p.start + p.size))
        .collect();
    // The first record is there without a logical partition too.
    let records = t.records.iter().filter(|&&at| at != outer.start);
    taken.extend(records.map(|&at| (at, at)));
    let first = next(outer.start).next_multiple_of(grain);
    between(taken, first, end, grain, next)
}
/// The areas from START to END that TAKEN, of first sectors and ends, leaves.
/// NEXT gives the first sector that can be used after an end.
fn between(
    mut taken: Vec<(usize, usize)>,
    mut start: usize,
    end: usize,
    grain: usize,
    next: impl Fn(usize) -> usize,
) -> Vec<(usize, usize)> {
    taken.sort_unstable();
    taken.push((end, end));
    let mut found = Vec::new();
    for (at, stop) in taken {
        if start < at.min(end) {
            found.push((start, at.min(end) - start))
        }
        start = start.max(next(stop).next_multiple_of(grain));
        if at >= end {
            break;
        }
    }
    found
}
/// The width of a column of numbers: its heading's when every value is shorter
/// than that, and otherwise at least five.
fn width(data: usize, title: &str) -> usize {
    if data < title.len() {
        title.len()
    } else {
        data.max(5)
    }
}
/// The table of free areas, as `sfdisk --list-free` and fdisk's F show it.
pub fn free(out: &mut impl Write, t: &Table, path: &[u8], view: View<'_>) -> Result<()> {
    let gaps = all_gaps(t);
    let total: usize = gaps.iter().map(|(_, n)| n).sum();
    let sector = t.sector;
    if !view.quiet {
        let [on, off] = paint::bold();
        write!(out, "{on}Unpartitioned space ")?;
        out.write_all(path)?;
        writeln!(
            out,
            ": {}, {} bytes, {total} sectors\n{off}Units: sectors of 1 * {sector} = {sector} bytes\nSector size (logical/physical): {sector} bytes / {} bytes",
            human(total * sector, true),
            total * sector,
            sizes(path, sector)[0]
        )?;
    }
    if gaps.is_empty() {
        return Ok(());
    }
    let rows: Vec<_> = gaps
        .iter()
        .map(|&(at, n)| {
            [
                at.to_string(),
                (at + n - 1).to_string(),
                n.to_string(),
                match view.bytes {
                    true => (n * sector).to_string(),
                    false => human(n * sector, false),
                },
            ]
        })
        .collect();
    let titles = ["Start", "End", "Sectors", "Size"];
    let widths: Vec<_> = (0..4)
        .map(|i| {
            let data = rows.iter().map(|r| r[i].len()).max().unwrap_or(0);
            width(data, titles[i])
        })
        .collect();
    if !view.quiet {
        writeln!(out)?
    }
    let mut line = |cells: [&str; 4], [on, off]: [&str; 2]| {
        let cells: Vec<_> = (0..4)
            .map(|i| format!("{on}{:>1$}{off}", cells[i], widths[i]))
            .collect();
        writeln!(out, "{}", cells.join(" "))
    };
    line(titles, paint::bold())?;
    for r in &rows {
        line([&r[0], &r[1], &r[2], &r[3]], [""; 2])?
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As sfdisk 2.41.5 takes them.
    #[test]
    fn a_number_has_the_base_that_its_start_names() {
        for (given, expected) in [
            ("8192", Some("8192")),
            ("0", Some("0")),
            ("0.5M", Some("0.5M")),
            ("010000", Some("4096")),
            ("010M", Some("8M")),
            ("0x1M", Some("1M")),
            ("0b1", Some("1")),
            ("08192", None),
            ("008", None),
            ("09M", None),
            ("0x", None),
            ("M", None),
        ] {
            assert_eq!(decimal(given).as_deref(), expected, "{given}");
        }
    }

    #[test]
    fn a_name_comes_back_from_what_a_dump_says() {
        let name = "a\u{1b}[2J\n\u{7f}\u{9b}\u{e9}";
        let shown = "a\\x1b[2J\\x0a\\x7f\\xc2\\x9b\u{e9}";
        assert_eq!(plain(name), shown);
        assert_eq!(unescaped(shown).as_deref(), Some(name));
        assert_eq!(
            unescaped("\\x5cx41 \\x \\xzz").as_deref(),
            Some("\\x41 \\x \\xzz")
        );
        assert_eq!(unescaped("\\xff"), None);
    }
}
