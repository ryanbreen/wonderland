#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Error, ErrorKind, Result, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
const HELP: &str = "Usage: e2fsck [-f] [-n|-p|-y] IMAGE
Check a classic ext2 image. Without a repair mode, ask before changes.
  -f       Inspect even a clean filesystem
  -n       Read only and decline repairs
  -p       Apply safe repairs without questions
  -y       Accept proposed repairs
  --help   Show this guide
  --version Show the package version
";
/// A problem that must not be repaired without a question was reported.
#[derive(Debug)]
struct Stop;
impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("run e2fsck without -p")
    }
}
impl std::error::Error for Stop {}
const PASSES: [&str; 5] = [
    "inodes, blocks, and sizes",
    "directory structure",
    "directory connectivity",
    "reference counts",
    "group summary information",
];
const OPTIONS: &[Spec] = &[
    Spec::new("f", Some('f'), Arg::Flag),
    Spec::new("n", Some('n'), Arg::Flag),
    Spec::new("p", Some('p'), Arg::Flag),
    Spec::new("y", Some('y'), Arg::Flag),
    Spec::new("a", Some('a'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("e2fsck");
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 8);
    }
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 16),
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    if parsed.options.iter().any(|o| o.name == "help") {
        return diag.help(&HELP.replacen("e2fsck", name, 1), 0);
    }
    if parsed.operands.len() != 1 {
        return diag.usage("expected one image", 16);
    }
    let mut out = io::stdout().lock();
    match run(&parsed, &mut out, name).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 8),
    }
}

use bu_ext2::{Event, Mode, Repair};
use std::io::{IsTerminal, Read};
fn run(p: &Parsed<'_>, out: &mut impl Write, _name: &str) -> Result<u8> {
    let mut force = false;
    let mut mode = Mode::Ask;
    for o in &p.options {
        let new = match o.name {
            "f" => {
                force = true;
                continue;
            }
            "n" => Mode::Read,
            "y" => Mode::Yes,
            "p" | "a" => Mode::Preen,
            _ => unreachable!(),
        };
        if mode != Mode::Ask && mode != new {
            return Err(Error::other(
                "Only one of the options -p/-a, -n or -y may be specified.",
            ));
        }
        mode = new;
    }
    let path = p.operands[0];
    // The version line comes before a file's failures only when it is in use.
    let used = bu_probe::in_use(Path::new(path)).ok().flatten();
    let banner = || -> Result<()> {
        if mode != Mode::Preen {
            writeln!(io::stderr(), "e2fsck 1.47.2 (1-Jan-2025)")?
        }
        Ok(())
    };
    if let Some(how) = used {
        let how = match how {
            bu_probe::Use::Mounted => "is mounted",
            bu_probe::Use::Busy => "is in use",
        };
        banner()?;
        if mode == Mode::Read {
            out.write_all(b"Warning!  ")?;
        }
        out.write_all(path.as_bytes())?;
        writeln!(out, " {how}.")?;
        out.flush()?;
        if mode != Mode::Read {
            writeln!(io::stderr(), "e2fsck: Cannot continue, aborting.\n\n")?;
            return Ok(8);
        }
    }
    if used.is_none() {
        banner()?
    }
    if mode == Mode::Ask && !io::stdin().is_terminal() {
        return Err(Error::other("need terminal for interactive repairs"));
    }
    let unopened = |reason: &str| -> Result<u8> {
        let mut err = io::stderr().lock();
        write!(err, "e2fsck: {reason} while trying to open ")?;
        err.write_all(path.as_bytes())?;
        writeln!(err)?;
        Ok(8)
    };
    let mut f = match bu_probe::image(Path::new(path), mode != Mode::Read) {
        Ok(f) => f,
        Err(e) => {
            match e.kind() {
                ErrorKind::NotFound => writeln!(out, "Possibly non-existent device?")?,
                ErrorKind::PermissionDenied => {
                    let how = if mode == Mode::Read { "r/o" } else { "r/w" };
                    writeln!(
                        out,
                        "You must have {how} access to the filesystem or be root"
                    )?
                }
                _ => {}
            }
            out.flush()?;
            return unopened(&bu_diag::file_error(&e));
        }
    };
    let now = std::env::var("E2FSCK_TIME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as usize
        });
    // A label comes from the volume, and must not control the terminal.
    let shown = io::stdout().is_terminal() || io::stderr().is_terminal();
    let named = |out: &mut dyn Write, label: &[u8], then: &str| -> Result<()> {
        if label.is_empty() {
            out.write_all(path.as_bytes())?;
        } else if shown {
            out.write_all(bu_ext2::visible(label).as_bytes())?;
        } else {
            out.write_all(label)?;
        }
        out.write_all(then.as_bytes())
    };
    let tell = |label: &[u8], event: Event| -> Result<bool> {
        let (text, repair) = match event {
            Event::Pass(n) => {
                if mode != Mode::Preen {
                    writeln!(out, "Pass {n}: Checking {}", PASSES[usize::from(n) - 1])?;
                }
                return Ok(true);
            }
            Event::Forced(why) => {
                named(out, label, " ")?;
                writeln!(out, "{why}, check forced.")?;
                return Ok(true);
            }
            Event::Note(text) => {
                if mode == Mode::Read {
                    return Ok(false);
                }
                if mode == Mode::Preen {
                    named(out, label, ": ")?;
                }
                writeln!(out, "{text}")?;
                return Ok(true);
            }
            Event::Problem { text, repair } => (text, repair),
        };
        if mode == Mode::Preen {
            let (gap, done) = match repair {
                Repair::Totals => return Ok(true),
                Repair::Fix(gap) => (gap, "FIXED"),
                Repair::Create => (2, "CREATED"),
                Repair::Unsafe => {
                    named(out, label, ": ")?;
                    writeln!(out, "{text}")?;
                    out.flush()?;
                    let mut err = io::stderr().lock();
                    err.write_all(b"\n\n")?;
                    named(&mut err, label, ": ")?;
                    writeln!(
                        err,
                        "UNEXPECTED INCONSISTENCY; RUN fsck MANUALLY.\n\t(i.e., without -a or -p options)"
                    )?;
                    return Err(Error::other(Stop));
                }
            };
            named(out, label, ": ")?;
            writeln!(out, "{text}{:gap$}{done}.", "")?;
            return Ok(true);
        }
        match repair {
            Repair::Totals | Repair::Unsafe => write!(out, "{text}\nFix")?,
            Repair::Fix(gap) => write!(out, "{text}{:gap$}Fix", "")?,
            Repair::Create => write!(out, "{text}  Create")?,
        }
        if mode != Mode::Ask {
            let yes = mode == Mode::Yes;
            writeln!(out, "? {}\n", if yes { "yes" } else { "no" })?;
            return Ok(yes);
        }
        write!(out, "? ")?;
        out.flush()?;
        let mut yes = false;
        for (i, b) in io::stdin().lock().bytes().enumerate() {
            let b = b?;
            if i == 0 {
                yes = matches!(b, b'y' | b'Y')
            }
            if b == b'\n' {
                break;
            }
        }
        writeln!(out)?;
        Ok(yes)
    };
    let checked = bu_ext2::check(&mut f, force, mode, now, tell);
    let r = match checked {
        Ok(r) => r,
        Err(e) if e.get_ref().is_some_and(|e| e.is::<Stop>()) => return Ok(4),
        Err(e) if e.kind() == ErrorKind::Other => {
            out.flush()?;
            writeln!(io::stderr(), "{}", bu_diag::file_error(&e))?;
            return Ok(4);
        }
        Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => {
            out.flush()?;
            let reason = match e.kind() {
                ErrorKind::InvalidData => e.to_string(),
                _ => "Attempt to read block from filesystem resulted in short read".to_owned(),
            };
            return unopened(&reason);
        }
        Err(e) => return Err(e),
    };
    let stats = r.stats;
    let loud = mode != Mode::Preen;
    if loud && r.modified {
        writeln!(out)?;
        named(out, &r.label, ": ")?;
        writeln!(out, "***** FILE SYSTEM WAS MODIFIED *****")?
    }
    if loud && r.errors {
        writeln!(out)?;
        named(out, &r.label, ": ")?;
        writeln!(
            out,
            "********** WARNING: Filesystem still has errors **********\n"
        )?
    }
    named(out, &r.label, ": ")?;
    let files = stats.inodes.saturating_sub(stats.unused);
    if r.skipped {
        write!(out, "clean, ")?
    }
    write!(out, "{files}/{} files", stats.inodes)?;
    if !r.skipped {
        write!(
            out,
            " ({:.1}% non-contiguous)",
            100. * r.fragmented as f64 / files.max(1) as f64
        )?
    }
    writeln!(
        out,
        ", {}/{} blocks",
        stats.blocks.saturating_sub(stats.free),
        stats.blocks
    )?;
    Ok(if r.errors { 4 } else { u8::from(r.repaired) })
}
