#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{Error, Result, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
mod editor;
use bu_part::Table;
use sfdisk::{
    paint,
    wipe::{Manner, Wipe},
    View,
};

const HELP: &str = "Usage: fdisk [OPTIONS] DISK
       fdisk -l [OPTIONS] [DISK...]
       fdisk -s DISK...
Show or edit the partition table of a disk, a block device or an image file.
  -b, --sector-size 512     The size of a sector; no other is supported
  -B, --protect-boot        Keep the boot code, as is always done
      --bytes               Show sizes in bytes
  -c, --compatibility[=nondos]  Accepted; the DOS mode is not supported
  -L, --color[=WHEN]        Use colors: always, never, or auto, at a terminal only
  -l, --list                Show partitions, of every disk by default
      --lock[=MODE]         Lock the disk in the editor: yes, no, or nonblock,
                            which ends if another program has it
  -o, --output LIST         Show these columns, or +NAME for one more
  -s, --getsz               Show sizes in units of 1024 bytes
  -t, --type dos|gpt        Recognize only this kind of table
  -u, --units[=UNIT]        List in sectors, or with =cylinders in cylinders
  -w, --wipe WHEN           Remove what else the disk holds: always, never, or
                            auto, which does so for a user at a terminal
  -W, --wipe-partitions WHEN  Remove what a new partition holds, in the same
                            way, but auto asks first
  -x, --list-details        Like -l, with more columns
  -h, --help                Show this guide
  -V, --version             Show the package version
Columns of a gpt table: Device Start End Sectors Size Type Type-UUID Attrs Name
UUID. Columns of a dos table: Device Boot Start End Sectors Cylinders Size Id
Type Start-C/H/S End-C/H/S Attrs.
In the editor, m shows the commands. Nothing is written before w.
";
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", None, Arg::Flag),
    Spec::new("color", Some('L'), Arg::Optional),
    Spec::new("compatibility", Some('c'), Arg::Optional),
    Spec::new("getsz", Some('s'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("list-details", Some('x'), Arg::Flag),
    Spec::new("lock", None, Arg::Optional),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("protect-boot", Some('B'), Arg::Flag),
    Spec::new("sector-size", Some('b'), Arg::Required),
    Spec::new("type", Some('t'), Arg::Required),
    Spec::new("units", Some('u'), Arg::Optional),
    Spec::new("wipe", Some('w'), Arg::Required),
    Spec::new("wipe-partitions", Some('W'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];
pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("fdisk");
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
        Ok(Some(code)) => ExitCode::from(code),
        Ok(None) => diag.usage("bad usage", 1),
        Err(e) => diag.error(e, 1),
    }
}

/// The value of a short option, which may be written with an equals sign.
fn plain(value: &OsStr) -> &OsStr {
    OsStr::from_bytes(value.as_bytes().strip_prefix(b"=").unwrap_or(value.as_bytes()))
}

/// `None` stands for a command line that asks for nothing that can be done.
fn run(p: &Parsed<'_>, out: &mut impl Write, name: &str) -> Result<Option<u8>> {
    let mut view = View::default();
    let mut manner = Manner {
        editor: true,
        ..Manner::default()
    };
    let (mut list, mut sizes, mut only, mut lock) = (false, false, None, None);
    let color = p.options.iter().rev().find(|o| o.name == "color");
    paint::choose(color.map(|o| o.value.map(plain)))?;
    for o in &p.options {
        let value = o.value.map(|v| plain(v).to_string_lossy());
        let value = value.as_deref().unwrap_or_default();
        let refuse = |text: String| Err(Error::other(text));
        match o.name {
            "list" => list = true,
            "list-details" => (list, view.details) = (true, true),
            "bytes" => view.bytes = true,
            "output" => view.output = o.value,
            "getsz" => sizes = true,
            "wipe" => manner.disk = Wipe::read(o.value)?,
            "wipe-partitions" => manner.partitions = Wipe::read(o.value)?,
            "type" => {
                only = Some(match value {
                    "gpt" => true,
                    "dos" => false,
                    _ => return refuse(format!("unsupported disklabel: {value}")),
                })
            }
            "units" => match value {
                "" | "sectors" => view.cylinders = false,
                "cylinders" => view.cylinders = true,
                _ => return refuse(format!("unsupported unit '{value}'")),
            },
            "compatibility" => match value {
                "" | "nondos" => {}
                "dos" => return refuse("the DOS mode is not supported".into()),
                _ => return refuse(format!("unknown compatibility mode '{value}'")),
            },
            "lock" => lock = Some(o.value),
            "sector-size" => match value.parse::<u32>() {
                Ok(512) => {}
                Ok(1024 | 2048 | 4096) => {
                    return refuse("only sectors of 512 bytes are supported".into())
                }
                Ok(_) => return refuse("invalid sector size argument".into()),
                Err(_) => return refuse(format!("invalid sector size argument: '{value}'")),
            },
            _ => {}
        }
    }
    if sizes {
        return show_sizes(&p.operands, out, name);
    }
    if !list {
        let &[path] = &p.operands[..] else {
            return Ok(None);
        };
        if view.cylinders {
            return Err(Error::other("the editor works in sectors only"));
        }
        return start(path, only, view, manner, lock, out, name).map(Some);
    }
    if p.operands.is_empty() {
        return sfdisk::list_disks(name, view, out).map(|_| Some(0));
    }
    let mut status = 0;
    let mut shown = false;
    for &path in &p.operands {
        let Some(mut f) = sfdisk::open(name, path, false)? else {
            status = 1;
            continue;
        };
        if std::mem::replace(&mut shown, true) {
            writeln!(out, "\n")?
        }
        let len = bu_probe::size(&f)? as usize;
        // A disk too small for a table has none.
        let table = if len < 1024 {
            None
        } else {
            Table::load(&mut f)?
        };
        let table = table.filter(|t| only.is_none_or(|gpt| gpt == t.gpt));
        sfdisk::notes(table.as_ref())?;
        sfdisk::list(out, path.as_bytes(), len, table.as_ref(), view)?
    }
    Ok(Some(status))
}

fn show_sizes(disks: &[&OsStr], out: &mut impl Write, name: &str) -> Result<Option<u8>> {
    if disks.is_empty() {
        return Ok(None);
    }
    for &path in disks {
        let Some(f) = sfdisk::open(name, path, false)? else {
            return Ok(Some(1));
        };
        if disks.len() > 1 {
            out.write_all(path.as_bytes())?;
            write!(out, ": ")?
        }
        writeln!(out, "{}", bu_probe::size(&f)? / 1024)?
    }
    Ok(Some(0))
}

fn start(
    path: &OsStr,
    only: Option<bool>,
    view: View<'_>,
    manner: Manner,
    lock: Option<Option<&OsStr>>,
    out: &mut impl Write,
    name: &str,
) -> Result<u8> {
    let [on, off] = paint::green();
    writeln!(
        out,
        "{on}\nWelcome to fdisk (Wonderland {}).\n{off}Changes will remain in memory only, until you decide to write them.\nBe careful before using the write command.\n",
        env!("CARGO_PKG_VERSION")
    )?;
    out.flush()?;
    // A disk in use can still be edited, as with the reference, after a
    // warning: a partition may be added next to those in use.
    let busy = matches!(bu_probe::in_use(Path::new(path)), Ok(Some(_)));
    let opened = if busy {
        sfdisk::change::open_shared(name, path)?
    } else {
        sfdisk::open(name, path, true)?
    };
    let Some(mut f) = opened else {
        return Ok(1);
    };
    bu_probe::lock(&f, name, path, lock)?;
    if busy {
        paint::warn(
            "This disk is currently in use - repartitioning is probably a bad idea.\nIt's recommended to umount all file systems, and swapoff all swap\npartitions on this disk.\n",
        )?;
    }
    let table = sfdisk::load_grown(&mut f)?;
    sfdisk::notes(table.as_ref())?;
    if let (Some(gpt), Some(t)) = (only, &table) {
        if gpt != t.gpt {
            return Err(Error::other(format!(
                "the disk has a {} table, which --type leaves out",
                t.label()
            )));
        }
    }
    editor::edit(&mut f, path, table, view, manner, busy, out)
}
