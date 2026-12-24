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
  -T, --list-types               List the partition types, of GPT with -X gpt
  -V, --verify DISK...           Check the table
      --disk-id DISK [ID]        Print or change the disk identifier
      --part-attrs DISK N [LIST] Print or change GPT attributes
      --part-label DISK N [NAME] Print or change a GPT partition name
      --part-type DISK N [TYPE]  Print or change a partition type
      --part-uuid DISK N [UUID]  Print or change a GPT partition UUID
Options:
  -a, --append          Keep the partitions that are there
      --bytes           Show sizes in bytes with -l and -F
  -f, --force           Write to a disk that is in use
  -N, --partno N        Change one partition
  -n, --no-act          Do everything except write
      --no-reread       Do not check whether the disk is in use
      --no-tell-kernel  Do not have the kernel read the new table
  -o, --output LIST     Show these columns with -l, or +NAME for one more
  -q, --quiet           Omit progress messages
  -X, --label TYPE      Create a dos or gpt table if the script names none
  -h, --help            Show this guide
  -v, --version         Show the package version
Use label: dos or label: gpt before the partition lines. The end of the script,
write, or quit ends it, and abort leaves the disk alone.
";
const OPTIONS: &[Spec] = &[
    Spec::new("activate", Some('A'), Arg::Flag),
    Spec::new("append", Some('a'), Arg::Flag),
    Spec::new("bytes", None, Arg::Flag),
    Spec::new("delete", None, Arg::Flag),
    Spec::new("disk-id", None, Arg::Flag),
    Spec::new("dump", Some('d'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("label", Some('X'), Arg::Required),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("list-free", Some('F'), Arg::Flag),
    Spec::new("list-types", Some('T'), Arg::Flag),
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
    Spec::new("show-geometry", Some('g'), Arg::Flag),
    Spec::new("show-size", Some('s'), Arg::Flag),
    Spec::new("verify", Some('V'), Arg::Flag),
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
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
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
    let mut out = io::stdout().lock();
    match run(&parsed, &mut out, name).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

use bu_part::{random, Partition, Table};
pub mod change;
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
pub fn kind(gpt: bool, s: &str) -> Result<String> {
    // These stand for a type in one kind of table only, and `linuxex` too.
    match (gpt, s) {
        (false, "E") => return Ok("5".into()),
        (false, _) if s.eq_ignore_ascii_case("extended") => return Ok("5".into()),
        (false, "X" | "linuxex") => return Ok("85".into()),
        (true, "X") => return Ok("BC13C2FF-59E6-4262-A352-B275FD6F7172".into()),
        (true, "H" | "home") => return Ok("933AC7E1-2EB4-4F13-B844-0E14E2AEF915".into()),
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
    if let Some(t) = TYPES.iter().find(|t| t.1 == s) {
        return Ok(if gpt { t.2 } else { t.0 }.into());
    }
    if gpt {
        Ok(Uuid::parse(s.as_bytes())
            .ok_or_else(invalid)?
            .to_string()
            .to_ascii_uppercase())
    } else {
        Ok(format!(
            "{:x}",
            u8::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|_| invalid())?
        ))
    }
}
pub fn description(gpt: bool, s: &str) -> &'static str {
    bu_part::types::name(gpt, s).unwrap_or("unknown")
}
pub fn sectors(s: &str) -> Result<usize> {
    let s = s.trim_start_matches('+');
    let pos = s.bytes().take_while(u8::is_ascii_digit).count();
    let n = s[..pos].parse::<usize>().map_err(|_| invalid())?;
    let mult = match s[pos..].to_ascii_lowercase().as_str() {
        "" => 1,
        "k" | "kib" => 2,
        "m" | "mib" => 2048,
        "g" | "gib" => 2097152,
        "t" | "tib" => 2147483648,
        _ => return Err(invalid()),
    };
    n.checked_mul(mult).ok_or_else(invalid)
}
/// A start or a size of a script line. With a sign it is a distance from the
/// value of the partition that the line changes.
fn moved(s: &str, old: Option<usize>) -> Result<usize> {
    let n = sectors(s.strip_prefix('-').unwrap_or(s))?;
    // For a new partition there is nothing to count from, and the sign says
    // nothing, as in the reference.
    let Some(old) = old else { return Ok(n) };
    // A distance out of the table is a value that `validate` refuses.
    Ok(match s.as_bytes().first() {
        Some(b'+') => old.saturating_add(n),
        Some(b'-') => old.saturating_sub(n),
        _ => n,
    })
}
/// The sectors that a new partition takes from `start` through `last`. At the
/// end of a GPT disk it stops at a multiple of the alignment, as in the
/// reference.
pub fn whole(t: &Table, start: usize, last: usize) -> usize {
    let end = last - last % t.grain();
    if t.gpt && last == t.last && end > start {
        end - start
    } else {
        (last + 1).saturating_sub(start)
    }
}
/// The first and last sector that a new partition gets by default: those of the
/// first free area, or of the largest one on a GPT disk.
pub fn space(t: &Table) -> Result<(usize, usize)> {
    space_for(t, 1)
}
/// The same, where the first free area must hold `size` sectors.
fn space_for(t: &Table, size: usize) -> Result<(usize, usize)> {
    let gaps = gaps(t);
    let best = if t.gpt {
        gaps.iter().rev().max_by_key(|(_, n)| *n)
    } else {
        gaps.iter().find(|(_, n)| *n >= size)
    };
    let &(start, n) = best.ok_or_else(|| Error::other("no free sectors available"))?;
    Ok((start, start + n - 1))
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
            eprintln!("unsupported GPT attribute bit '{}'", rest.escape_debug());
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
fn fields(line: &str) -> Result<Vec<&str>> {
    let mut quoted = false;
    let parts = line
        .split(|c| {
            if c == '"' {
                quoted = !quoted
            }
            matches!(c, ',' | ';') && !quoted
        })
        .map(str::trim)
        .collect();
    if quoted {
        Err(invalid())
    } else {
        Ok(parts)
    }
}
/// Add the partition a script line describes, and give its number. `was` is the
/// partition the line changes, whose fields it keeps where it is silent. `None`
/// means that the partition cannot have the place that the line gives it.
fn add(
    t: &mut Table,
    slot: Option<usize>,
    was: Option<Partition>,
    line: &str,
) -> Result<Option<usize>> {
    let i = slot
        .or_else(|| t.slots.iter().position(Option::is_none))
        .unwrap_or(t.slots.len());
    if !t.gpt && i >= t.slots.len() {
        return Err(Error::other("logical partitions can't be made here"));
    }
    if t.slots.get(i).is_none_or(Option::is_some) {
        return Err(invalid());
    }
    let mut p = match &was {
        Some(p) => p.clone(),
        None => Partition {
            start: 0,
            size: 0,
            kind: kind(t.gpt, "")?,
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
    let mut start = None;
    let mut size = None;
    let mut parts = fields(line)?;
    if !named && parts.len() == 1 {
        parts = line.split_whitespace().collect()
    }
    for (j, field) in parts.into_iter().enumerate() {
        if j == 1 && !named && field == "+" {
            fill = true;
        }
        if matches!(field, "" | "-" | "+") {
            continue;
        }
        let (key, v) = if let Some((key, v)) = field.split_once('=') {
            (key.trim(), v.trim())
        } else if field == "bootable" || field == "*" {
            ("bootable", "")
        } else if !named {
            (
                *["start", "size", "type"].get(j).ok_or_else(invalid)?,
                field,
            )
        } else {
            return Err(invalid());
        };
        match key {
            "start" | "size" if v == "-" => {}
            "start" => start = Some(moved(v, was.as_ref().map(|p| p.start))?),
            "size" if v == "+" => fill = true,
            "size" => size = Some(moved(v, was.as_ref().map(|p| p.size))?),
            "type" | "Id" => p.kind = kind(t.gpt, v)?,
            "bootable" if !t.gpt => p.boot = true,
            "name" if t.gpt => {
                p.name = v
                    .trim_matches('"')
                    .replace("\\x22", "\"")
                    .replace("\\x5c", "\\")
            }
            "uuid" if t.gpt => p.uuid = Uuid::parse(v.as_bytes()).ok_or_else(invalid)?,
            "attrs" if t.gpt => p.attributes = attributes(v.trim_matches('"'))?,
            _ => return Err(invalid()),
        }
    }
    p.start = match (start, &was) {
        (Some(n), _) => n,
        (None, Some(was)) => was.start,
        _ => space_for(t, size.unwrap_or(1))?.0,
    };
    let end = t
        .parts()
        .filter_map(|(_, q)| (q.start > p.start).then_some(q.start))
        .min()
        .unwrap_or(t.last.saturating_add(1));
    p.size = match size {
        Some(size) => size,
        // A partition that is there may end off the grain, as one that takes
        // the last sectors does, and must not shrink.
        None if fill && was.is_some() => end.saturating_sub(p.start),
        None if fill => whole(t, p.start, end - 1),
        None => p.size,
    };
    // The first MiB of a DOS disk often holds a boot loader, so a partition does
    // not move down into it.
    if was
        .as_ref()
        .is_some_and(|was| !t.gpt && p.start < was.start.min(t.grain()))
    {
        return Ok(None);
    }
    let place = (p.start, p.size);
    t.slots[i] = Some(p);
    match t.validate() {
        Err(_) if was.is_some_and(|was| place != (was.start, was.size)) => Ok(None),
        done => done.map(|()| Some(i + 1)),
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
    for &b in bytes {
        match b {
            b'"' | b'\\' => out.write_all(&[b'\\', b])?,
            0..=31 => write!(out, "\\u{b:04x}")?,
            _ => out.write_all(&[b])?,
        }
    }
    write!(out, "\"")
}
pub fn dump(out: &mut impl Write, t: &Table, path: &[u8], json: bool) -> Result<()> {
    let small = t.grain() == 1;
    if json {
        write!(out,"{{\n   \"partitiontable\": {{\n      \"label\": \"{}\",\n      \"id\": \"{}\",\n      \"device\": ",t.label(),t.id)?;
        quoted(out, path)?;
        writeln!(out, ",\n      \"unit\": \"sectors\",")?;
        if t.gpt {
            writeln!(
                out,
                "      \"firstlba\": {},\n      \"lastlba\": {},",
                t.first, t.last
            )?
        }
        if small {
            writeln!(out, "      \"grain\": \"512\",")?
        }
        write!(out, "      \"sectorsize\": 512")?;
        if t.parts().next().is_none() {
            return writeln!(out, "\n   }}\n}}");
        }
        write!(out, ",\n      \"partitions\": [")?;
        for (k, (i, p)) in t.parts().enumerate() {
            // The objects join as the reference writes them.
            write!(out, "{}", if k > 0 { "," } else { "\n         " })?;
            write!(out, "{{\n            \"node\": ")?;
            quoted(out, &node(path, i))?;
            write!(out,",\n            \"start\": {},\n            \"size\": {},\n            \"type\": \"{}\"",p.start,p.size,p.kind)?;
            if t.gpt {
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
                    write!(out, ",\n            \"attrs\": \"0x{:x}\"", p.attributes)?
                }
            }
            if p.boot {
                write!(out, ",\n            \"bootable\": true")?
            }
            write!(out, "\n         }}")?
        }
        writeln!(out, "\n      ]\n   }}\n}}")
    } else {
        write!(out, "label: {}\nlabel-id: {}\ndevice: ", t.label(), t.id)?;
        out.write_all(path)?;
        writeln!(out, "\nunit: sectors")?;
        if t.gpt {
            writeln!(out, "first-lba: {}\nlast-lba: {}", t.first, t.last)?
        }
        if small {
            writeln!(out, "grain: 512")?
        }
        writeln!(out, "sector-size: 512")?;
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
            if t.gpt {
                write!(out, ", uuid={}", p.uuid.to_string().to_ascii_uppercase())?;
                if !p.name.is_empty() {
                    write!(
                        out,
                        ", name=\"{}\"",
                        p.name.replace('\\', "\\x5c").replace('"', "\\x22")
                    )?
                }
                if p.attributes != 0 {
                    write!(out, ", attrs=\"{}\"", attribute_names(p.attributes)?)?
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
    /// Positions in cylinders of 255 heads and 63 sectors.
    pub cylinders: bool,
    /// The columns asked for: a list, or one to add after a plus sign.
    pub output: Option<&'a OsStr>,
}
/// The sectors of a cylinder in the geometry that every disk is given.
const CYLINDER: usize = 255 * 63;
pub fn list(
    out: &mut impl Write,
    path: &[u8],
    bytes: usize,
    table: Option<&Table>,
    view: View<'_>,
) -> Result<()> {
    // Only whole sectors count.
    let bytes = bytes / 512 * 512;
    write!(out, "Disk ")?;
    out.write_all(path)?;
    writeln!(
        out,
        ": {}, {bytes} bytes, {} sectors",
        human(bytes, true),
        bytes / 512
    )?;
    if view.cylinders {
        writeln!(
            out,
            "Geometry: 255 heads, 63 sectors/track, {} cylinders\nUnits: cylinders of {CYLINDER} * 512 = {} bytes",
            bytes / 512 / CYLINDER,
            CYLINDER * 512
        )?
    } else {
        writeln!(out, "Units: sectors of 1 * 512 = 512 bytes")?
    }
    let [physical, least, best] = sizes(path);
    writeln!(out, "Sector size (logical/physical): 512 bytes / {physical} bytes\nI/O size (minimum/optimal): {least} bytes / {best} bytes")?;
    let Some(t) = table else { return Ok(()) };
    identity(out, t)?;
    if t.gpt && view.details {
        writeln!(
            out,
            "First usable LBA: {}\nLast usable LBA: {}\nAlternative LBA: {}\nPartition entries starting LBA: 2\nAllocated partition entries: 128\nPartition entries ending LBA: 33",
            t.first,
            t.last,
            t.sectors - 1
        )?
    }
    parts(out, path, t, view)
}
/// The physical sector size of a disk, and its smallest and best sizes for
/// reading and writing, as sysfs has them. An image file has sectors only.
fn sizes(path: &[u8]) -> [u64; 3] {
    let read = |name: &str| {
        let file = std::fs::canonicalize(OsStr::from_bytes(path)).ok()?;
        let rest = file.strip_prefix("/dev").ok()?.file_name()?;
        let dir = Path::new("/sys/class/block").join(rest);
        let dir = dir.canonicalize().ok()?;
        // A partition's are those of its disk.
        let text = [dir.join("queue"), dir.join("../queue")]
            .iter()
            .find_map(|d| std::fs::read_to_string(d.join(name)).ok())?;
        text.trim().parse().ok().filter(|&n: &u64| n > 0)
    };
    let physical = read("physical_block_size").unwrap_or(512);
    let least = read("minimum_io_size").unwrap_or(physical);
    [physical, least, read("optimal_io_size").unwrap_or(least)]
}
fn head(out: &mut impl Write, path: &[u8], bytes: usize) -> Result<()> {
    list(out, path, bytes, None, View::default())
}
fn identity(out: &mut impl Write, t: &Table) -> Result<()> {
    writeln!(
        out,
        "Disklabel type: {}\nDisk identifier: {}",
        t.label(),
        t.id
    )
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
fn columns(t: &Table, view: View<'_>) -> Result<Vec<&'static str>> {
    let usual: &[&'static str] = match (t.gpt, view.details, view.cylinders) {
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
        let known = if t.gpt { GPT_COLUMNS } else { DOS_COLUMNS };
        let known = known.iter().find(|c| c.eq_ignore_ascii_case(name));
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
    let unit = |sector| match view.cylinders {
        true => sector / CYLINDER + 1,
        false => sector,
    };
    match column {
        "Device" => return node(path, i),
        "Boot" if p.boot => "*".into(),
        "Start" => unit(p.start).to_string(),
        "End" => unit(last).to_string(),
        "Sectors" => p.size.to_string(),
        "Cylinders" => (last / CYLINDER - p.start / CYLINDER + 1).to_string(),
        "Size" if view.bytes => (p.size * 512).to_string(),
        "Size" => human(p.size * 512, false),
        "Id" => p.kind.clone(),
        "Type" => description(t.gpt, &p.kind).to_string(),
        "Type-UUID" => p.kind.clone(),
        "Start-C/H/S" => return p.positions()[0].clone().into(),
        "End-C/H/S" => return p.positions()[1].clone().into(),
        "Attrs" if t.gpt => {
            attribute_names(p.attributes).unwrap_or_else(|_| format!("0x{:x}", p.attributes))
        }
        "Attrs" if p.boot => "80".into(),
        "Name" => p.name.clone(),
        "UUID" => p.uuid.to_string().to_ascii_uppercase(),
        _ => String::new(),
    }
    .into_bytes()
}
fn parts(out: &mut impl Write, path: &[u8], t: &Table, view: View<'_>) -> Result<()> {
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
                _ => data.max(title.len()),
            }
        })
        .collect();
    writeln!(out)?;
    for row in [&titles].into_iter().chain(&rows) {
        for (k, cell) in row.iter().enumerate() {
            let last = k + 1 == row.len();
            let pad = widths[k].saturating_sub(length(cell));
            let right = match columns[k] {
                "Device" | "Boot" | "Type" | "Type-UUID" | "Name" | "UUID" => false,
                "Attrs" => !t.gpt,
                _ => true,
            };
            // Nothing is padded at the end of a line but a number.
            if right && !(last && cell.is_empty()) {
                write!(out, "{:pad$}", "")?
            }
            out.write_all(cell)?;
            if !right && !last {
                write!(out, "{:pad$}", "")?
            }
            out.write_all(if last { b"\n" } else { b" " })?
        }
    }
    let starts: Vec<_> = t.parts().map(|(_, p)| p.start).collect();
    if !starts.is_sorted() {
        writeln!(out, "\nPartition table entries are not in disk order.")?
    }
    Ok(())
}
/// What the table check has to say.
pub fn verify(out: &mut impl Write, t: &Table) -> Result<()> {
    let problems = t.problems();
    if !t.gpt && !problems.is_empty() {
        for problem in &problems {
            writeln!(out, "{problem}")?
        }
        let many = if problems.len() == 1 { "" } else { "s" };
        return writeln!(out, "{} error{many} detected.", problems.len());
    }
    writeln!(out, "No errors detected.")?;
    if t.gpt {
        let gaps = gaps(t);
        let left: usize = gaps.iter().map(|(_, n)| n).sum();
        writeln!(
            out,
            "Header version: 1.0\nUsing {} out of 128 partitions.\nA total of {left} free sectors is available in {} segment{}.",
            t.parts().count(),
            gaps.len(),
            if gaps.len() == 1 { "" } else { "s" }
        )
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
                "Remaining {} unallocated 512-byte sectors.",
                all - taken
            ),
        }
    }
}
fn run(p: &Parsed<'_>, out: &mut impl Write, name: &str) -> Result<u8> {
    let mut mode = change::Mode::default();
    let (mut append, mut one, mut label) = (false, None, None);
    let mut action = "";
    let mut view = View::default();
    for o in &p.options {
        match o.name {
            "quiet" => mode.quiet = true,
            "no-act" => mode.no_act = true,
            "force" => mode.force = true,
            "no-reread" => mode.unchecked = true,
            "no-tell-kernel" => mode.silent = true,
            "bytes" => view.bytes = true,
            "output" => view.output = o.value,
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
                label = match value.as_bytes() {
                    b"gpt" => Some(true),
                    b"dos" | b"mbr" => Some(false),
                    _ => {
                        report(name, &[b"unsupported label '", value.as_bytes(), b"'"])?;
                        return Ok(1);
                    }
                }
            }
            other if action.is_empty() || action == other => action = other,
            _ => return Err(Error::other("only one command may be given")),
        }
    }
    match action {
        "list-types" => {
            writeln!(out, "Id  Name\n")?;
            for (code, name) in bu_part::types::table(label == Some(true)) {
                writeln!(out, "{code:>2}  {name}")?;
            }
            return Ok(0);
        }
        "list" | "show-size" if p.operands.is_empty() => {
            for (path, bytes) in disks()? {
                if action == "show-size" {
                    out.write_all(path.as_os_str().as_bytes())?;
                    writeln!(out, ": {:>9}", bytes / 1024)?;
                }
            }
            if action == "list" {
                list_disks(name, view, out)?;
            }
            return Ok(0);
        }
        "delete" | "activate" | "disk-id" | "part-type" | "part-label" | "part-uuid"
        | "part-attrs" => return change::action(name, action, &p.operands, mode, out),
        _ => {}
    }
    let Some(&path) = p.operands.first() else {
        report(name, &[b"no disk device specified"])?;
        return Ok(1);
    };
    if matches!(action, "" | "dump" | "json") && p.operands.len() > 1 {
        return Err(Error::other("unexpected arguments"));
    }
    if action.is_empty() {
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
            if !change::changeable(name, path, Table::load(&mut f)?.as_ref(), n)? {
                return Ok(1);
            }
        }
        let Some(mut f) = change::open_disk(name, path, mode, true, out)? else {
            return Ok(1);
        };
        let table = Table::load(&mut f)?;
        if table
            .as_ref()
            .is_some_and(|t| t.sectors as u64 != bu_probe::size(&f).unwrap_or(0) / 512)
        {
            return Err(Error::other("cannot edit a displaced GPT backup"));
        }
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
        let mut text = Vec::new();
        status = status.max(process(name, path, action, mode.quiet, view, &mut text)?);
        if text.is_empty() {
            continue;
        }
        if std::mem::replace(&mut shown, true) {
            match action {
                "list" | "list-free" => writeln!(out, "\n")?,
                "verify" => writeln!(out, " ")?,
                _ => {}
            }
        }
        out.write_all(&text)?
    }
    Ok(status)
}
/// The whole disks that the kernel lists, without RAM disks. The reference
/// leaves out nothing but devices of its own choosing, and shows RAM disks.
pub fn disks() -> Result<Vec<(std::path::PathBuf, u64)>> {
    let root = Path::new("/");
    let mut found = Vec::new();
    for d in bu_probe::devices::list(root)? {
        let dir = root.join(format!("sys/dev/block/{}:{}", d.major, d.minor));
        if d.major == 1 || dir.join("partition").exists() {
            continue;
        }
        found.push((d.path(root), d.bytes))
    }
    Ok(found)
}
/// Show every disk that can be read, two empty lines apart.
pub fn list_disks(name: &str, view: View<'_>, out: &mut impl Write) -> Result<()> {
    let mut first = true;
    for (path, _) in disks()? {
        let mut text = Vec::new();
        if process(name, path.as_os_str(), "list", false, view, &mut text)? != 0 {
            continue;
        }
        if !std::mem::take(&mut first) {
            writeln!(out, "\n")?
        }
        out.write_all(&text)?
    }
    Ok(())
}
/// Tell what is odd about a table that was read.
pub fn notes(t: Option<&Table>) -> Result<()> {
    for note in t.into_iter().flat_map(|t| &t.notes) {
        writeln!(io::stderr(), "{note}")?
    }
    Ok(())
}
/// Write the reference's diagnostic, `NAME: MESSAGE`, keeping the bytes of
/// the image name inside MESSAGE.
fn report(name: &str, message: &[&[u8]]) -> Result<()> {
    let mut line = format!("{name}: ").into_bytes();
    message.iter().for_each(|part| line.extend_from_slice(part));
    line.push(b'\n');
    io::stderr().write_all(&line)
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
    opened: Result<std::fs::File>,
) -> Result<Option<std::fs::File>> {
    match opened {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error().is_some() => {
            let reason = bu_diag::file_error(&e);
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
    quiet: bool,
    view: View<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    let Some(mut f) = open(name, path, false)? else {
        return Ok(1);
    };
    let len = bu_probe::size(&f)? as usize;
    let path = path.as_bytes();
    if action == "show-size" {
        writeln!(out, "{}", len / 1024)?;
        return Ok(0);
    }
    if action == "show-geometry" {
        out.write_all(path)?;
        let cylinders = len / 512 / (255 * 63);
        writeln!(out, ": {cylinders} cylinders, 255 heads, 63 sectors/track")?;
        return Ok(0);
    }
    let table = Table::load(&mut f)?;
    if table.as_ref().is_some_and(|t| t.sectors != len / 512) {
        writeln!(io::stderr(), "GPT backup is not at the end of the image")?;
    }
    notes(table.as_ref())?;
    let Some(t) = &table else {
        if action == "list" {
            return list(out, path, len, None, view).map(|_| 0);
        }
        // Cases no-table and json-no-table.
        report(
            name,
            &[path, b": does not contain a recognized partition table"],
        )?;
        return Ok(1);
    };
    match action {
        "list" => list(out, path, len, table.as_ref(), view)?,
        "list-free" => free(out, t, path, view.bytes)?,
        "verify" if quiet => {}
        "verify" => {
            out.write_all(path)?;
            writeln!(out, ":")?;
            verify(out, t)?
        }
        _ => dump(out, t, path, action == "json")?,
    }
    Ok(0)
}
/// The free areas, as (start, sectors), from their first aligned sector. One at
/// the end of the disk that is no larger than the alignment is left out.
/// An extended partition takes all of its sectors here, so a primary one can
/// go into each area.
pub fn gaps(t: &Table) -> Vec<(usize, usize)> {
    let grain = t.grain();
    let used = t.parts().filter(|(i, p)| p.size > 0 && (t.gpt || *i <= 4));
    let taken = used.map(|(_, p)| (p.start, p.start + p.size)).collect();
    between(taken, t.first.max(grain), t.last + 1, grain, |end| end)
}
/// The same, and the areas in an extended partition. Those leave room for the
/// boot record of a new logical one, and end before the next boot record.
fn all_gaps(t: &Table) -> Vec<(usize, usize)> {
    let grain = t.grain();
    let mut found = gaps(t);
    let used = || t.parts().filter(|(_, p)| p.size > 0);
    let outer = used().find(|(_, p)| !t.gpt && p.extended());
    if let Some((_, outer)) = outer {
        let end = (outer.start + outer.size).min(t.last + 1);
        let next = |end| end + grain;
        let logical = used().filter(|(i, _)| *i > 4).map(|(_, p)| p);
        let mut taken: Vec<_> = logical.map(|p| (p.start, p.start + p.size)).collect();
        // The first record is there without a logical partition too.
        let records = t.records.iter().filter(|&&at| at != outer.start);
        taken.extend(records.map(|&at| (at, at)));
        let first = next(outer.start).next_multiple_of(grain);
        found.extend(between(taken, first, end, grain, next));
        found.sort_unstable()
    }
    found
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
        let last = at >= end;
        let at = at.min(end);
        if start < at && (!last || at - start > grain) {
            found.push((start, at - start))
        }
        start = start.max(next(stop).next_multiple_of(grain));
        if last {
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
pub fn free(out: &mut impl Write, t: &Table, path: &[u8], bytes: bool) -> Result<()> {
    let gaps = all_gaps(t);
    let total: usize = gaps.iter().map(|(_, n)| n).sum();
    write!(out, "Unpartitioned space ")?;
    out.write_all(path)?;
    writeln!(
        out,
        ": {}, {} bytes, {total} sectors\nUnits: sectors of 1 * 512 = 512 bytes\nSector size (logical/physical): 512 bytes / {} bytes",
        human(total * 512, true),
        total * 512,
        sizes(path)[0]
    )?;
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
                match bytes {
                    true => (n * 512).to_string(),
                    false => human(n * 512, false),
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
    writeln!(out)?;
    let mut line = |cells: [&str; 4]| {
        let cells: Vec<_> = (0..4)
            .map(|i| format!("{:>1$}", cells[i], widths[i]))
            .collect();
        writeln!(out, "{}", cells.join(" "))
    };
    line(titles)?;
    for r in &rows {
        line([&r[0], &r[1], &r[2], &r[3]])?
    }
    Ok(())
}
