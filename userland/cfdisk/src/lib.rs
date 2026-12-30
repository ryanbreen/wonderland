//! Interactive partition editor, following cfdisk(8).
#![forbid(unsafe_code)]
mod editor;

use bu_opt::{Arg, Spec};
use bu_part::Table;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Error, Read, Result, Seek, SeekFrom, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("read-only", Some('r'), Arg::Flag),
    Spec::new("zero", Some('z'), Arg::Flag),
    Spec::new("color", Some('L'), Arg::Optional),
    Spec::new("lock", None, Arg::Optional),
    Spec::new("sector-size", Some('b'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

const HELP: &str = "Usage: cfdisk [OPTIONS] [IMAGE]
Wonderland editor for MBR or GPT. A disk that is in use opens for reading alone.
  -r, --read-only    prohibit saving the table
  -z, --zero         begin with a blank table in memory
  -b, --sector-size SIZE   take sectors of SIZE bytes, whatever the disk says
  -L, --color[=WHEN]       highlight the selection (auto, always, or never)
      --lock[=MODE]        request an exclusive lock (yes, no, or nonblock)
  -h, --help         show these instructions
  -V, --version      show the command version
Use h for keys, W to request a write, and q to leave.";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args = argv.skip(1).collect::<Vec<_>>();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(io::stderr(), "cfdisk: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[OsString]) -> Result<ExitCode> {
    let parsed = match bu_opt::getopt_native(OPTIONS, args) {
        Ok(p) => p,
        Err(msg) => {
            let mut err = bu_sys::messages().lock();
            err.write_all(b"cfdisk: ")?;
            err.write_all(msg.as_bytes())?;
            writeln!(err, "\nTry 'cfdisk --help' for more information.")?;
            return Ok(ExitCode::FAILURE);
        }
    };
    let mut read_only = false;
    let mut blank = false;
    let mut color = std::env::var_os("NO_COLOR").is_none();
    let (mut lock, mut sector) = (None, None);
    for option in parsed.options {
        let value = option.value.map(OsStr::as_bytes);
        match option.name {
            "help" => {
                writeln!(bu_sys::stdout(), "{HELP}")?;
                return Ok(ExitCode::SUCCESS);
            }
            "version" => {
                bu_diag::print_version("cfdisk", env!("CARGO_PKG_VERSION"))?;
                return Ok(ExitCode::SUCCESS);
            }
            "zero" => blank = true,
            "read-only" => read_only = true,
            "lock" => lock = Some(option.value),
            "color" => {
                let value = value.unwrap_or(b"auto");
                // The equals sign after a short option is not part of its value.
                let value = value.strip_prefix(b"=").unwrap_or(value);
                color = match value {
                    b"auto" => std::env::var_os("NO_COLOR").is_none(),
                    b"always" => true,
                    b"never" => false,
                    _ => {
                        let mode = String::from_utf8_lossy(value);
                        return Err(Error::other(format!("unsupported color mode: '{mode}'")));
                    }
                }
            }
            "sector-size" => {
                let value = String::from_utf8_lossy(value.unwrap_or_default());
                sector = Some(sfdisk::sector_size(value.strip_prefix('=').unwrap_or(&value))?);
            }
            _ => (),
        }
    }
    let path = match parsed.operands.as_slice() {
        [] => Path::new("/dev/sda"),
        [name] => Path::new(name),
        _ => return Err(Error::other("unexpected argument")),
    };
    let open = || -> Result<(File, bool)> {
        if read_only {
            return Ok((File::open(path)?, true));
        }
        match bu_probe::image(path, true) {
            Ok(image) => Ok((image, false)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::ReadOnlyFilesystem
                        | io::ErrorKind::ResourceBusy
                        | io::ErrorKind::InvalidInput
                ) =>
            {
                Ok((File::open(path)?, true))
            }
            Err(e) => Err(e),
        }
    };
    let (mut file, read_only) = match open() {
        Ok(f) => f,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            err.write_all(b"cfdisk: cannot open ")?;
            err.write_all(path.as_os_str().as_bytes())?;
            writeln!(err, ": {}", bu_diag::file_error(&e))?;
            if parsed.operands.is_empty() && cfg!(any(target_os = "freebsd", target_os = "macos")) {
                writeln!(err, "cfdisk: name the image file of a disk: it edits nothing else on this system")?;
            }
            return Ok(ExitCode::FAILURE);
        }
    };
    bu_probe::lock(&file, "cfdisk", path.as_os_str(), lock)?;
    let table = if blank {
        None
    } else {
        sfdisk::load_grown(&mut file, sector)?
    };
    if let (false, None, Some(other)) = (blank, &table, other_label(&mut file)?) {
        return Err(Error::other(format!(
            "the disk has {other} disk label, which this editor can neither show nor change; -z begins a new table"
        )));
    }
    sfdisk::notes(table.as_ref())?;
    let sector = sfdisk::sector(&file, sector)?;
    let sectors = bu_probe::size(&file)? as usize / sector;
    editor::run(&mut file, table, [sectors, sector], read_only, color)?;
    Ok(ExitCode::SUCCESS)
}

/// The label of another kind of computer, from the number that its first sector has: that of
/// an SGI volume header, or that at the end of a Sun label. Both are big-endian.
fn other_label(file: &mut File) -> Result<Option<&'static str>> {
    let mut sector = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(512).read_to_end(&mut sector)?;
    Ok(if sector.starts_with(&[0x0b, 0xe5, 0xa9, 0x41]) {
        Some("an SGI")
    } else if sector.get(508..510) == Some(&[0xda, 0xbe]) {
        Some("a Sun")
    } else {
        None
    })
}

fn dump(table: &Table, path: &OsStr) -> Result<()> {
    let mut script = Vec::new();
    writeln!(
        script,
        "label: {}\nlabel-id: {}\nunit: sectors\nsector-size: {}",
        table.label(),
        table.id,
        table.sector
    )?;
    if table.gpt {
        writeln!(
            script,
            "first-lba: {}\nlast-lba: {}",
            table.first, table.last
        )?;
        if table.slots.len() != 128 {
            writeln!(script, "table-length: {}", table.slots.len())?;
        }
    }
    for (index, part) in table.parts() {
        write!(
            script,
            "{index} : start={}, size={}, type={}",
            part.start, part.size, part.kind
        )?;
        if part.boot {
            write!(script, ", bootable")?;
        }
        if table.gpt {
            write!(script, ", uuid={}", part.uuid)?;
            if !part.name.is_empty() {
                write!(script, ", name=\"")?;
                for b in part.name.bytes() {
                    if b.is_ascii_control() || matches!(b, b'\\' | b'"') {
                        write!(script, "\\x{b:02x}")?;
                    } else {
                        script.push(b);
                    }
                }
                script.push(b'"');
            }
            if part.attributes != 0 {
                if part.attributes & 0x0000_ffff_ffff_fff8 != 0 {
                    return Err(Error::other("cannot export reserved GPT attributes"));
                }
                let mut attrs = Vec::new();
                for (bit, name) in [
                    "RequiredPartition",
                    "NoBlockIOProtocol",
                    "LegacyBIOSBootable",
                ]
                .iter()
                .enumerate()
                {
                    if part.attributes & (1 << bit) != 0 {
                        attrs.push(name.to_string());
                    }
                }
                let bits = (48..64)
                    .filter(|i| part.attributes & (1 << i) != 0)
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>();
                if !bits.is_empty() {
                    attrs.push(format!("GUID:{}", bits.join(",")));
                }
                write!(script, ", attrs=\"{}\"", attrs.join(" "))?;
            }
        }
        writeln!(script)?;
    }
    File::create_new(path)?.write_all(&script)
}
