#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("backup", Some('b'), Arg::Optional),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("lock", None, Arg::Optional),
    Spec::new("no-act", Some('n'), Arg::Flag),
    Spec::new("noheadings", Some('i'), Arg::Flag),
    Spec::new("offset", Some('o'), Arg::Required),
    Spec::new("output", Some('O'), Arg::Required),
    Spec::new("parsable", Some('p'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: wipefs [OPTIONS] DEVICE...
List the signatures on block devices and image files. Erasure changes only the
identifying bytes, and without --force refuses a device that is in use.
  -a, --all            Erase every signature
  -o, --offset N       Erase the signature at this decimal or 0x offset
  -t, --types LIST     Only these comma-separated types, or none of them after no
  -b, --backup[=DIR]   Keep the erased bytes in DIR, the home folder by default
  -f, --force          Erase a device that is in use too, and partition tables that
                       are not on a whole disk
  -n, --no-act         Show the operation without writing
  -q, --quiet          Omit erasure reports
  -i, --noheadings     Omit column names
  -J, --json           Show the list as JSON
      --lock[=MODE]    Take an exclusive lock before erasing: yes, no, or nonblock
  -O, --output LIST    Choose UUID, LABEL, LENGTH, TYPE, OFFSET, USAGE, and DEVICE
  -p, --parsable       Print offset,uuid,label,type lines
  -h, --help           Show this guide
  -V, --version        Show the version
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("wipefs");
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
        Err(e) => diag.error(e, 1),
    }
}

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
const COLUMNS: [&str; 7] = [
    "UUID", "LABEL", "LENGTH", "TYPE", "OFFSET", "USAGE", "DEVICE",
];

/// Whether partition tables on this device are its own: it is a disk, not a
/// partition or an image file.
fn whole_disk(file: &File) -> io::Result<bool> {
    let meta = file.metadata()?;
    let (major, minor) = bu_mount::device(meta.rdev());
    Ok(meta.file_type().is_block_device()
        && !bu_probe::entry::is_partition(Path::new("/"), major, minor))
}

/// Keep the bytes about to be erased, as `wipefs-NAME-OFFSET.bak`. A failure
/// carries the name of the file.
fn back_up(
    dir: &OsStr,
    device: &Path,
    sig: &bu_probe::Signature,
) -> Result<(), (OsString, io::Error)> {
    let mut name = OsString::from("wipefs-");
    name.push(device.file_name().unwrap_or(device.as_os_str()));
    name.push(format!("-0x{:08x}.bak", sig.offset));
    // An empty folder name is the root, not this folder.
    let path = Path::new(if dir.is_empty() { OsStr::new("/") } else { dir }).join(name);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        // The name can be guessed, so somebody may have put a link there.
        .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32)
        .open(&path);
    file.and_then(|mut f| f.write_all(&sig.bytes))
        .map_err(|e| (path.into_os_string(), e))
}

/// A value for -p: what is not printable ASCII, a space, or a backslash becomes `\xNN`.
fn raw(value: &[u8]) -> Vec<u8> {
    let one = |&b: &u8| match b {
        b'!'..=b'~' if b != b'\\' => vec![b],
        _ => format!("\\x{b:02x}").into_bytes(),
    };
    value.iter().flat_map(one).collect()
}

fn text(out: &mut impl Write, value: &[u8]) -> io::Result<()> {
    write!(out, "\"")?;
    for c in String::from_utf8_lossy(value).chars() {
        match c {
            '"' | '\\' => write!(out, "\\{c}")?,
            c if c.is_control() => write!(out, "\\u{:04x}", c as u32)?,
            c => write!(out, "{c}")?,
        }
    }
    write!(out, "\"")
}

fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let has = |n| p.options.iter().any(|o| o.name == n);
    let value = |n| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == n)
            .and_then(|o| o.value)
    };
    let complain = |parts: &[&[u8]]| -> io::Result<u8> {
        let line = [b"wipefs: ".as_slice(), &parts.concat(), b"\n"].concat();
        bu_sys::messages().write_all(&line)?;
        Ok(1)
    };
    if p.operands.is_empty() {
        complain(&[b"no device specified"])?;
        writeln!(bu_sys::messages(), "Try 'wipefs --help' for more information.")?;
        return Ok(1);
    }
    if has("all") && has("offset") {
        return complain(&[b"mutually exclusive arguments: --output --all --offset"]);
    }
    let erase = has("all") || has("offset");
    let write = erase && !has("no-act");
    let mut offsets = Vec::new();
    for opt in p.options.iter().filter(|o| o.name == "offset") {
        let value = opt.value.unwrap_or_default();
        match bu_intarg::size(value) {
            Ok(n) => offsets.push(n),
            // The reference quotes the value's bytes (case bad-offset).
            Err(_) => {
                return complain(&[
                    b"invalid offset argument: '",
                    value.as_bytes(),
                    b"': Invalid argument",
                ])
            }
        }
    }
    let mut columns = Vec::new();
    match value("output") {
        None => columns.extend(["DEVICE", "OFFSET", "TYPE", "UUID", "LABEL"]),
        Some(list) => {
            for name in list.as_bytes().split(|&b| b == b',') {
                let known = COLUMNS
                    .iter()
                    .find(|c| c.as_bytes().eq_ignore_ascii_case(name));
                let Some(column) = known else {
                    return complain(&[b"unknown column: ", name]);
                };
                columns.push(*column);
            }
        }
    }
    let home = std::env::var_os("HOME");
    let backup = match (has("backup"), value("backup"), &home) {
        (false, ..) => None,
        // The equals sign after a short option is not part of its value.
        (_, Some(dir), _) => {
            Some(OsStr::from_bytes(dir.as_bytes().strip_prefix(b"=").unwrap_or(dir.as_bytes())))
        }
        (_, None, Some(home)) => Some(home.as_os_str()),
        _ => return complain(&[b"failed to create a signature backup, $HOME undefined"]),
    };
    let types = value("types");
    let mut rows = Vec::new();
    // Read again once all is erased: `wipefs -a sdb sdb1` names a partition that is gone
    // as soon as the kernel looks at sdb.
    let mut changed = Vec::new();
    let mut visit = |name: &OsStr| -> io::Result<u8> {
        let path = Path::new(name);
        let opened = match write && has("force") {
            true => bu_probe::image_shared(path),
            false => bu_probe::image(path, write),
        };
        let mut file = match opened {
            Ok(file) => file,
            // The reference's line for an image it cannot open (cases missing
            // and missing-bytes); the name keeps its bytes.
            Err(e) if e.raw_os_error().is_some() || e.kind() == io::ErrorKind::InvalidInput => {
                let reason = match e.raw_os_error() {
                    Some(_) => bu_diag::file_error(&e),
                    None if write && path.is_dir() => "Is a directory".into(),
                    None => "Invalid argument".into(),
                };
                return complain(&[
                    b"error: ",
                    name.as_bytes(),
                    b": probing initialization failed: ",
                    reason.as_bytes(),
                ]);
            }
            Err(e) => return Err(e),
        };
        if write {
            let option = p.options.iter().rev().find(|o| o.name == "lock");
            bu_probe::lock(&file, "wipefs", name, option.map(|o| o.value))?;
        }
        let nested = erase && !has("force") && !whole_disk(&file)?;
        let (mut seen, mut spared) = (Vec::new(), false);
        loop {
            let signatures = bu_probe::probe(&mut file)?;
            let mut removed = false;
            for sig in signatures {
                if types.is_some_and(|s| !bu_mount::matches(s, sig.kind.as_ref()))
                    || !offsets.is_empty() && !offsets.contains(&sig.offset)
                    || seen.contains(&sig.offset)
                {
                    continue;
                }
                seen.push(sig.offset);
                if !erase {
                    let device = path.file_name().unwrap_or(name).as_bytes().to_vec();
                    rows.push((device, sig));
                    continue;
                }
                if sig.partition && nested {
                    if !has("quiet") {
                        complain(&[
                            name.as_bytes(),
                            b": ignoring nested \"",
                            sig.kind.as_bytes(),
                            b"\" partition table on non-whole disk device",
                        ])?;
                    }
                    spared = true;
                    continue;
                }
                if write {
                    if let Some(dir) = backup {
                        if let Err((name, e)) = back_up(dir, path, &sig) {
                            return complain(&[
                                name.as_bytes(),
                                b": failed to create a signature backup: ",
                                bu_diag::file_error(&e).as_bytes(),
                            ]);
                        }
                    }
                    if let Err(e) = bu_probe::erase(&mut file, &sig) {
                        let what = format!(
                            ": failed to erase {} magic string at offset 0x{:08x}: ",
                            sig.kind, sig.offset
                        );
                        let why = bu_diag::file_error(&e);
                        return complain(&[name.as_bytes(), what.as_bytes(), why.as_bytes()]);
                    }
                    removed = true;
                    if sig.partition && !changed.contains(&name.to_owned()) {
                        changed.push(name.to_owned());
                    }
                }
                if !has("quiet") {
                    let count = sig.bytes.len();
                    let noun = if count == 1 { "byte was" } else { "bytes were" };
                    out.write_all(name.as_bytes())?;
                    write!(
                        out,
                        ": {count} {noun} erased at offset 0x{:08x} ({}):",
                        sig.offset, sig.kind
                    )?;
                    for b in &sig.bytes {
                        write!(out, " {b:02x}")?
                    }
                    writeln!(out)?
                }
            }
            if !removed {
                break;
            }
        }
        for offset in offsets.iter().filter(|at| !seen.contains(at)) {
            if !has("quiet") {
                complain(&[name.as_bytes(), format!(": offset {offset:#x} not found").as_bytes()])?;
            }
        }
        if spared && !has("quiet") {
            complain(&[b"Use the --force option to force erase."])?;
        }
        if write {
            file.sync_all()?;
        }
        Ok(0)
    };
    // The first operand that fails is the last one.
    let mut done = Ok(0);
    for name in &p.operands {
        done = visit(name);
        if !matches!(done, Ok(0)) {
            break;
        }
    }
    // Also then, the kernel must not keep the partitions of a table that is gone.
    for name in changed {
        let result = match File::open(&name).and_then(|file| bu_probe::reread(&file)) {
            Ok(None) => continue,
            Ok(Some(result)) => result,
            Err(e) => Err(e),
        };
        if !has("quiet") {
            out.write_all(name.as_bytes())?;
            let text = result
                .as_ref()
                .map_or_else(bu_diag::file_error, |_| "Success".into());
            writeln!(out, ": calling ioctl to re-read partition table: {text}")?;
        }
    }
    match done? {
        0 => {}
        status => return Ok(status),
    }
    if erase || rows.is_empty() && !has("json") {
        return Ok(0);
    }
    let cell = |device: &[u8], sig: &bu_probe::Signature, column: &str| -> Vec<u8> {
        match column {
            // The table's own identifier is not a file system's UUID.
            "UUID" if sig.partition => Vec::new(),
            "UUID" => sig.uuid.clone().into_bytes(),
            "LABEL" => sig.label.clone(),
            "LENGTH" => sig.bytes.len().to_string().into_bytes(),
            "TYPE" => sig.kind.into(),
            "OFFSET" => format!("{:#x}", sig.offset).into_bytes(),
            "USAGE" if sig.partition => b"partition-table".to_vec(),

            "USAGE" => sig.usage().into(),
            _ => device.to_vec(),
        }
    };
    if has("json") {
        write!(out, "{{\n   \"signatures\": [")?;
        for (i, (device, sig)) in rows.iter().enumerate() {
            write!(out, "{}{{", if i > 0 { "," } else { "\n      " })?;
            for (j, column) in columns.iter().enumerate() {
                let comma = if j > 0 { "," } else { "" };
                write!(out, "{comma}\n         \"{}\": ", column.to_lowercase())?;
                let value = cell(device, sig, column);
                if value.is_empty() {
                    write!(out, "null")?
                } else if *column == "LENGTH" {
                    out.write_all(&value)?
                } else {
                    text(out, &value)?
                }
            }
            write!(out, "\n      }}")?;
        }
        writeln!(out, "\n   ]\n}}")?;
        return Ok(0);
    }
    if has("parsable") {
        for (device, sig) in &rows {
            let line = ["OFFSET", "UUID", "LABEL", "TYPE"].map(|c| raw(&cell(device, sig, c)));
            out.write_all(&line.join(&b','))?;
            writeln!(out)?
        }
        return Ok(0);
    }
    let mut table: Vec<Vec<Vec<u8>>> = Vec::new();
    if !has("noheadings") {
        table.push(columns.iter().map(|c| c.as_bytes().to_vec()).collect())
    }
    for (device, sig) in &rows {
        let cell = |c: &&str| bu_table::escape(&cell(device, sig, c), b"");
        table.push(columns.iter().map(cell).collect())
    }
    let width = |cell: &[u8]| String::from_utf8_lossy(cell).chars().count();
    let widths: Vec<_> = (0..columns.len())
        .map(|i| table.iter().map(|row| width(&row[i])).max().unwrap_or(0))
        .collect();
    for row in table {
        for (i, value) in row.iter().enumerate() {
            out.write_all(value)?;
            if i + 1 < row.len() {
                write!(out, "{:1$}", "", widths[i] + 1 - width(value))?
            }
        }
        writeln!(out)?
    }
    Ok(0)
}
