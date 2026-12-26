#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use bu_probe::{devices, entry, Signature, KINDS};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::Path,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("cache-file", Some('c'), Arg::Required),
    Spec::new("garbage-collect", Some('g'), Arg::Flag),
    Spec::new("info", Some('i'), Arg::Flag),
    Spec::new("label", Some('L'), Arg::Required),
    Spec::new("list-filesystems", Some('k'), Arg::Flag),
    Spec::new("list-one", Some('l'), Arg::Flag),
    Spec::new("match-tag", Some('s'), Arg::Required),
    Spec::new("match-token", Some('t'), Arg::Required),
    Spec::new("match-types", Some('n'), Arg::Required),
    Spec::new("no-encoding", Some('d'), Arg::Flag),
    Spec::new("no-part-details", Some('D'), Arg::Flag),
    Spec::new("offset", Some('O'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("probe", Some('p'), Arg::Flag),
    Spec::new("size", Some('S'), Arg::Required),
    Spec::new("usages", Some('u'), Arg::Required),
    Spec::new("uuid", Some('U'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: blkid [OPTIONS] [DEVICE...]
       blkid -L LABEL | -U UUID
       blkid -p [OPTIONS] DEVICE...
Identify the file systems, swap areas, and partition tables on block devices
and image files. Without a DEVICE, every device with one is shown.
  -L, --label LABEL       Print the device with this label
  -U, --uuid UUID         Print the device with this UUID
  -t, --match-token K=V   Show devices that have this tag
  -l, --list-one          With -t, stop after one device
  -s, --match-tag TAG     Select a tag, repeat to select several
  -o, --output FORMAT     full, value, export, udev, json, list, or device
  -d, --no-encoding       Keep the bytes of labels as they are
  -i, --info              Show the I/O limits of a device
  -k, --list-filesystems  List the types that can be identified
  -c, --cache-file FILE   Accepted. There is no cache
  -g, --garbage-collect   Accepted. There is no cache
Low-level probing:
  -p, --probe             Show every detail of each DEVICE
  -D, --no-part-details   Leave out the partition's table entry
  -n, --match-types LIST  Only these file systems, or none of them after no
  -u, --usages LIST       filesystem, raid, crypto, other, or no and one
  -O, --offset BYTES      Start here
  -S, --size BYTES        Probe this much
  -h, --help              Show this guide
  -V, --version           Show the version
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("blkid");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = bu_sys::stdout();
    match run(&parsed, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 4),
    }
}

type Tags = Vec<(&'static str, Vec<u8>)>;

fn tags(s: &Signature, low: bool) -> Tags {
    let mut fields = Vec::new();
    let mut put = |name, value: &[u8]| {
        if !value.is_empty() {
            fields.push((name, value.to_vec()))
        }
    };
    let number = |n: u64| {
        if n == 0 {
            Vec::new()
        } else {
            n.to_string().into_bytes()
        }
    };
    if s.partition {
        put("PTUUID", s.uuid.as_bytes());
        put("PTTYPE", s.kind.as_bytes());
        return fields;
    }
    // The newer formats bring their tags, already in blkid's order.
    if !s.tags.is_empty() {
        const DETAIL: [&str; 5] = [
            "VERSION",
            "FSBLOCKSIZE",
            "FSSIZE",
            "FSLASTBLOCK",
            "ENDIANNESS",
        ];
        for (name, value) in &s.tags {
            if low || !DETAIL.contains(name) {
                put(name, value)
            }
        }
        put("TYPE", s.kind.as_bytes());
        if low {
            put("USAGE", s.usage().as_bytes())
        }
        return fields;
    }
    let swap = s.kind == "swap";
    let unit = s.cluster_bytes.max(s.block);
    if s.kind == "vfat" && s.version != "FAT32" {
        put("SEC_TYPE", b"msdos");
    }
    if swap && low {
        put("ENDIANNESS", b"LITTLE");
        put("FSBLOCKSIZE", &number(unit));
        put("FSSIZE", &number((s.blocks - 1) * s.block));
        put("FSLASTBLOCK", &number(s.blocks));
    }
    put("LABEL_FATBOOT", &s.boot_label);
    put("LABEL", &s.label);
    put("UUID", s.uuid.as_bytes());

    if low {
        put("VERSION", s.version.as_bytes());
    }
    if !swap {
        if low {
            put("FSBLOCKSIZE", &number(unit));
        }
        put("BLOCK_SIZE", &number(s.block));
        if low {
            if !matches!(s.kind, "vfat" | "iso9660") {
                put("FSLASTBLOCK", &number(s.blocks));
            }
            put("FSSIZE", &number(s.blocks * s.block));
        }
    }
    if low && s.kind == "minix" {
        put("ENDIANNESS", b"LITTLE")
    }
    put("TYPE", s.kind.as_bytes());
    if low {
        put("USAGE", s.usage().as_bytes())
    }
    fields
}

/// The tags of a partition's entry in its table: all of them for -p, and its
/// UUID and name otherwise.
fn entry_tags(e: &entry::Entry, low: bool, fields: &mut Tags) {
    let mut put = |name, value: String| {
        if !value.is_empty() {
            fields.push((name, value.into_bytes()))
        }
    };
    if !low {
        put("PARTLABEL", e.name.clone());
        put("PARTUUID", e.uuid.clone());
        return;
    }
    put("PART_ENTRY_SCHEME", e.scheme.into());
    put("PART_ENTRY_NAME", e.name.clone());
    put("PART_ENTRY_UUID", e.uuid.clone());
    put("PART_ENTRY_TYPE", e.kind.clone());
    if e.flags != 0 {
        put("PART_ENTRY_FLAGS", format!("0x{:x}", e.flags));
    }
    put("PART_ENTRY_NUMBER", e.number.to_string());
    put("PART_ENTRY_OFFSET", e.start.to_string());
    put("PART_ENTRY_SIZE", e.size.to_string());
    put("PART_ENTRY_DISK", e.disk.clone());
}

/// The I/O limits that sysfs gives for a device. Zeros are left out.
fn limits(dev: (u64, u64)) -> Tags {
    let dir = entry::sysfs(Path::new("/"), dev.0, dev.1);
    let disk = if dir.join("partition").exists() {
        dir.join("..")
    } else {
        dir.clone()
    };
    let read = |path: &Path| devices::number(&devices::read(path, 64).ok()?).ok();
    [
        ("ALIGNMENT_OFFSET", dir.join("alignment_offset")),
        ("MINIMUM_IO_SIZE", disk.join("queue/minimum_io_size")),
        ("OPTIMAL_IO_SIZE", disk.join("queue/optimal_io_size")),
        (
            "PHYSICAL_SECTOR_SIZE",
            disk.join("queue/physical_block_size"),
        ),
        ("DISKSEQ", disk.join("diskseq")),
        ("LOGICAL_SECTOR_SIZE", disk.join("queue/logical_block_size")),
    ]
    .into_iter()
    .filter_map(|(name, path)| {
        let value = read(&path).filter(|&n| n != 0)?;
        Some((name, value.to_string().into_bytes()))
    })
    .collect()
}

fn encode(out: &mut impl Write, bytes: &[u8], export: bool) -> io::Result<()> {
    for &b in bytes {
        let b = if b >= 128 {
            out.write_all(b"M-")?;
            b & 127
        } else {
            b
        };
        // The reference leaves ; & | ( and ) to the shell that reads an export.
        if matches!(b, b'"' | b'\\') || export && b" '$\x60<>;&|()".contains(&b) {
            out.write_all(b"\\")?
        }
        if b < 32 || b == 127 {
            out.write_all(&[b'^', b ^ 64])?
        } else {
            out.write_all(&[b])?
        }
    }
    Ok(())
}

/// A tag as udev(7) properties name it. Labels, UUIDs, and names come twice:
/// with white space and what a shell acts on replaced, and with every unsafe byte
/// as `\xNN`. The others have only that form, since a disk can say anything in some.
fn udev(out: &mut impl Write, name: &str, value: &[u8]) -> io::Result<()> {
    let key = if let Some(rest) = name.strip_prefix("PT") {
        format!("ID_PART_TABLE_{rest}")
    } else if name.starts_with("PART_ENTRY_") {
        format!("ID_{name}")
    } else if name.ends_with("_IO_SIZE")
        || name.ends_with("_SECTOR_SIZE")
        || name == "ALIGNMENT_OFFSET"
    {
        format!("ID_IOLIMIT_{name}")
    } else {
        format!("ID_FS_{name}")
    };
    let twice = matches!(name, "LABEL" | "LABEL_FATBOOT" | "UUID" | "UUID_SUB");
    if twice {
        write!(out, "{key}=")?;
        let mut space = false;
        for (c, bytes) in units(value.trim_ascii()) {
            let blank = c.is_some_and(|c| c.is_ascii_whitespace());
            if blank && space {
                continue;
            }
            space = blank;
            // The reference keeps those that a shell acts on.
            let kept = c.is_some_and(|c| !blank && !c.is_control() && !"\"$&'();<>\\`|".contains(c));
            out.write_all(if kept { bytes } else { b"_" })?
        }
        write!(out, "\n{key}_ENC=")?;
    } else {
        write!(out, "{key}=")?;
    }
    for (c, bytes) in units(value) {
        if c.is_some_and(|c| match c.is_ascii() {
            true => c.is_ascii_alphanumeric() || "#+-.:=@_".contains(c),
            false => !c.is_control(),
        }) {
            out.write_all(bytes)?
        } else {
            bytes.iter().try_for_each(|b| write!(out, "\\x{b:02x}"))?
        }
    }
    writeln!(out)
}

/// The characters of a text with their bytes, and each byte that is none.
fn units(text: &[u8]) -> impl Iterator<Item = (Option<char>, &[u8])> {
    text.utf8_chunks().flat_map(|chunk| {
        let valid = chunk.valid();
        let good = valid.char_indices().map(move |(i, c)| (Some(c), &valid.as_bytes()[i..i + c.len_utf8()]));
        good.chain(chunk.invalid().chunks(1).map(|b| (None, b)))
    })
}

fn json(out: &mut impl Write, fields: &Tags) -> io::Result<()> {
    write!(out, "{{")?;
    for (i, (name, value)) in fields.iter().enumerate() {
        write!(
            out,
            "{}\n   \"{}\": \"",
            if i > 0 { "," } else { "" },
            name.to_lowercase()
        )?;
        for c in String::from_utf8_lossy(value).chars() {
            match c {
                '"' | '\\' => write!(out, "\\{c}")?,
                c if c.is_control() => write!(out, "\\u{:04x}", c as u32)?,
                c => write!(out, "{c}")?,
            }
        }
        write!(out, "\"")?;
    }
    if fields.is_empty() {
        writeln!(out)?;
    }
    writeln!(out, "\n}}")
}

/// A byte count with one of util-linux's suffixes: K, M, G, or T, KiB and so
/// on for powers of 1024, and KB and so on for powers of 1000.
fn bytes(text: &OsStr) -> Option<u64> {
    let text = text.to_str()?;
    if let Some(hex) = text.strip_prefix("0x") {
        return u64::from_str_radix(hex, 16).ok();
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let value: u64 = text[..digits].parse().ok()?;
    let mut rest = text[digits..].chars();
    let Some(unit) = rest.next() else {
        return Some(value);
    };
    let power = "KMGTPE".find(unit.to_ascii_uppercase())? as u32 + 1;
    let base: u64 = match rest.as_str() {
        "" | "iB" => 1024,
        "B" => 1000,
        _ => return None,
    };
    value.checked_mul(base.checked_pow(power)?)
}

const USAGES: [&str; 4] = ["filesystem", "raid", "crypto", "other"];
/// Whether -u LIST selects this usage. The error is an unknown word.
fn selected(list: &OsStr, usage: &str) -> Result<bool, Vec<u8>> {
    let list = list.as_bytes();
    let (no, list) = match list.strip_prefix(b"no") {
        Some(rest) => (true, rest),
        None => (false, list),
    };
    let mut found = false;
    for word in list.split(|&b| b == b',') {
        let word = if no {
            word.strip_prefix(b"no").unwrap_or(word)
        } else {
            word
        };
        let known = USAGES.iter().find(|u| u.as_bytes() == word);
        found |= *known.ok_or_else(|| word.to_vec())? == usage;
    }
    Ok(found != no)
}

fn complain(parts: &[&[u8]]) -> io::Result<u8> {
    let line = [b"blkid: ".as_slice(), &parts.concat(), b"\n"].concat();
    bu_sys::messages().write_all(&line)?;
    Ok(4)
}

/// The name and the value in NAME=value, which may be quoted, as in fstab. An
/// empty value is none.
fn pair(token: &OsStr) -> Option<(&[u8], &[u8])> {
    let token = token.as_bytes();
    let at = token.iter().position(|&b| b == b'=')?;
    let (name, value) = (&token[..at], &token[at + 1..]);
    let bare = [b'"', b'\'']
        .iter()
        .find_map(|q| value.strip_prefix(&[*q])?.strip_suffix(&[*q]))
        .unwrap_or(value);
    (!bare.is_empty()).then_some((name, bare))
}

fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let has = |n| p.options.iter().any(|o| o.name == n);
    let opt = |n| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == n)
            .and_then(|o| o.value)
    };
    let mode = opt("output").unwrap_or(OsStr::new("full")).as_bytes();
    let modes: [&[u8]; 7] = [
        b"full", b"value", b"device", b"export", b"udev", b"json", b"list",
    ];
    if !modes.contains(&mode) {
        // The reference names the rejected format (case bad-format).
        return complain(&[b"unsupported output format ", mode]);
    }
    if has("list-filesystems") {
        for kind in KINDS {
            writeln!(out, "{kind}")?;
        }
        return Ok(0);
    }
    if has("garbage-collect") {
        // There is no cache to collect from.
        return Ok(0);
    }
    let root = Path::new("/");
    let limited = has("info");
    // The modes that read the operands alone, and not every device.
    let low = has("probe") || limited;
    if low && p.operands.is_empty() {
        return complain(&[b"The low-level probing mode requires a device"]);
    }

    for (option, key) in [("label", "LABEL="), ("uuid", "UUID=")] {
        if let Some(value) = opt(option) {
            let tag = [key.as_bytes(), value.as_bytes()].concat();
            let Some(path) = devices::resolve(root, OsStr::from_bytes(&tag))? else {
                return Ok(2);
            };
            out.write_all(path.as_os_str().as_bytes())?;
            writeln!(out)?;
            return Ok(0);
        }
    }
    let token = opt("match-token").map(pair);
    if matches!(token, Some(None)) {
        complain(&[b"-t needs NAME=value pair"])?;
        writeln!(bu_sys::messages(), "Try 'blkid --help' for more information.")?;
        return Ok(4);
    }
    let token = token.flatten();
    // These two search, and the low-level mode reports on what it is given.
    let token = token.filter(|_| !low);
    let one = has("list-one") && !low;
    if one && token.is_none() {
        return complain(&[b"The lookup option requires a search type specified using -t"]);
    }
    let mut window = (0, u64::MAX);
    for (option, slot) in [("offset", &mut window.0), ("size", &mut window.1)] {
        if let Some(value) = opt(option) {
            let Some(n) = bytes(value) else {
                return complain(&[
                    b"invalid ",
                    option.as_bytes(),
                    b" argument: '",
                    value.as_bytes(),
                    b"': Invalid argument",
                ]);
            };
            // Only the low-level mode reads a part.
            if low {
                *slot = n;
            }
        }
    }
    if let Some(Err(word)) = opt("usages").map(|list| selected(list, "")) {
        return complain(&[b"unknown keyword in -u <list> argument: '", &word, b"'"]);
    }
    let every;
    let paths: Vec<&OsStr> = if p.operands.is_empty() {
        bu_probe::need_devices()?;
        every = devices::list(root)?
            .into_iter()
            .filter(|d| d.major != 1)
            .map(|d| d.path(root))
            .collect::<Vec<_>>();
        every.iter().map(|path| path.as_os_str()).collect()
    } else {
        p.operands.clone()
    };
    let (mut found, mut printed) = (false, false);
    for path in paths {
        let file = match bu_probe::image(Path::new(path), false) {
            Ok(file) => file,
            Err(e) => {
                if fs::metadata(path).is_ok_and(|meta| meta.file_type().is_block_device()) {
                    bu_probe::need_devices()?;
                }
                // What is not there, or is no disk, is passed over.
                if low && !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidInput) {
                    out.flush()?;
                    let e = bu_diag::file_error(&e);
                    return complain(&[b"error: ", path.as_bytes(), b": ", e.to_string().as_bytes()])
                        .map(|_| 2);
                }
                continue;
            }
        };
        if mode == b"list" && !printed {
            if low {
                return complain(&[
                    b"The low-level probing mode does not support 'list' output format",
                ]);
            }
            heading(out)?;
            printed = true;
        }
        let meta = file.metadata()?;
        let device = meta
            .file_type()
            .is_block_device()
            .then(|| bu_mount::device(meta.rdev()));
        let mut fields = if limited {
            device.map(limits).unwrap_or_default()
        } else {
            let whole = bu_probe::size(&file)?;
            let len = whole.saturating_sub(window.0).min(window.1);
            let mut view = bu_probe::Window::new(file, window.0, len);
            let wanted = |s: &Signature| {
                !low || opt("match-types").is_none_or(|t| bu_mount::matches(t, OsStr::new(s.kind)))
                    && opt("usages").is_none_or(|u| selected(u, s.usage()) == Ok(true))
            };
            let mut all = match bu_probe::identify_as(&mut view, wanted) {
                Ok(all) => all,
                // A device that cannot be read must not hide the others.
                Err(_) if p.operands.is_empty() => continue,
                Err(e) => return Err(e),
            };
            // Without an operand, a disk that holds only partitions is left
            // out, as its partitions are listed.
            if p.operands.is_empty() && all.iter().all(|s| s.partition) {
                all.clear()
            }
            let mut fields = Vec::new();
            all.sort_by_key(|s| s.partition);
            for s in &all {
                fields.extend(tags(s, low))
            }
            if let Some(e) = device.and_then(|(major, minor)| entry::entry(root, major, minor)) {
                if !(low && has("no-part-details")) {
                    entry_tags(&e, low, &mut fields)
                }
            }
            fields
        };
        if fields.is_empty() {
            if !low {
                continue;
            }
            // The first device without a result ends the low-level mode.
            if mode == b"json" {
                json(out, &fields)?;
            }
            return Ok(2);
        }
        if let Some((name, value)) = token {
            if !fields
                .iter()
                .any(|(k, v)| k.as_bytes() == name && v == value)
            {
                continue;
            }
        }
        if has("match-tag") && mode != b"list" {
            fields.retain(|(k, _)| {
                p.options
                    .iter()
                    .any(|o| o.name == "match-tag" && o.value == Some(OsStr::new(k)))
            })
        }
        // An empty line comes between two devices. The low-level mode prints
        // it even where -s has left nothing of one of them.
        let shown = low || !fields.is_empty();
        if matches!(mode, b"export" | b"udev") && shown {
            if printed {
                writeln!(out)?
            }
            printed = true;
        }
        if mode == b"list" {
            row(out, path, device, &fields)?;
        }
        found = true;
        match mode {
            b"device" => {
                out.write_all(path.as_bytes())?;
                writeln!(out)?
            }
            b"export" if !fields.is_empty() => {
                out.write_all(b"DEVNAME=")?;
                encode(out, path.as_bytes(), true)?;
                writeln!(out)?
            }
            b"json" => json(out, &fields)?,
            b"full" if !fields.is_empty() => {
                out.write_all(path.as_bytes())?;
                out.write_all(b":")?
            }
            _ => {}
        }
        if !matches!(mode, b"device" | b"json" | b"list") {
            for (k, v) in &fields {
                if mode == b"udev" {
                    udev(out, k, v)?;
                    continue;
                }
                if mode == b"full" {
                    write!(out, " {k}=\"")?
                } else if mode == b"export" {
                    write!(out, "{k}=")?
                }
                if has("no-encoding") || mode == b"value" {
                    out.write_all(v)?
                } else {
                    encode(out, v, mode == b"export")?
                }
                if mode == b"full" {
                    out.write_all(b"\"")?
                } else {
                    writeln!(out)?
                }
            }
            if mode == b"full" && shown {
                writeln!(out)?
            }
        }
        if one {
            break;
        }
    }
    Ok(if found { 0 } else { 2 })
}

/// A line of `-o list`: a name too long for its column gets its own line, and
/// another cell takes what it needs from the space after the next ones.
fn line(out: &mut dyn Write, cells: [&[u8]; 5]) -> io::Result<()> {
    let mut at = 0;
    for (cell, next) in cells.into_iter().zip([11, 19, 28, 43, 0]) {
        out.write_all(cell)?;
        at += cell.len();
        if next == 11 && at >= next {
            writeln!(out)?;
            at = 0;
        }
        let gap = next.saturating_sub(at).max(usize::from(next > 0));
        write!(out, "{:gap$}", "")?;
        at += gap;
    }
    writeln!(out)
}

fn heading(out: &mut dyn Write) -> io::Result<()> {
    line(
        out,
        [b"device", b"fs_type", b"label", b"mount point", b"UUID"],
    )?;
    let width = if io::stdout().is_terminal() { 79 } else { 0 };
    writeln!(out, "{:-<width$}", "")
}

fn row(
    out: &mut dyn Write,
    path: &OsStr,
    device: Option<(u64, u64)>,
    fields: &Tags,
) -> io::Result<()> {
    let tag = |name| {
        let found = fields.iter().find(|(k, _)| *k == name);
        found.map_or(&b""[..], |(_, v)| v)
    };
    let mounted = device.and_then(|number| {
        let mounts = bu_mount::mounts().ok()?;
        let m = mounts.iter().find(|m| m.device == Some(number))?;
        Some(m.target.as_bytes().to_vec())
    });
    let place = match mounted {
        Some(target) => target,
        None if fs::metadata(path).is_ok_and(|m| m.is_file()) => b"(not mounted)".to_vec(),
        None => match bu_probe::in_use(Path::new(path)) {
            Ok(Some(bu_probe::Use::Mounted)) => b"<swap>".to_vec(),
            Ok(Some(bu_probe::Use::Busy)) => b"(in use)".to_vec(),
            _ => b"(not mounted)".to_vec(),
        },
    };
    line(
        out,
        [
            path.as_bytes(),
            tag("TYPE"),
            &bu_table::escape(tag("LABEL"), b""),
            &bu_table::escape(&place, b""),
            tag("UUID"),
        ],
    )
}

#[test]
fn byte_counts_and_usage_lists() {
    let count = |s: &str| bytes(OsStr::new(s));
    assert_eq!((count("12"), count("0x10")), (Some(12), Some(16)));
    assert_eq!((count("1M"), count("2KiB")), (Some(1 << 20), Some(2048)));
    assert_eq!(
        (count("3kB"), count("zz"), count("1Mx")),
        (Some(3000), None, None)
    );
    let pick = |list: &str, usage| selected(OsStr::new(list), usage);
    assert_eq!(pick("filesystem,other", "other"), Ok(true));
    assert_eq!(pick("nofilesystem,other", "other"), Ok(false));
    assert_eq!(pick("junk", "other"), Err(b"junk".to_vec()));
}
