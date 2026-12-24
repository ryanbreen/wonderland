#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = "Usage: mkdir [OPTION]... DIRECTORY...
Create directories. Existing directories are accepted with -p.
  -p --parents  Create missing ancestors   -m --mode=MODE  Set final permissions
  -v --verbose  Report creations   -Z --context[=LABEL]  Request security labels
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("parents", Some('p'), Arg::Flag),
    Spec::new("mode", Some('m'), Arg::Required),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("", Some('Z'), Arg::Flag),
    Spec::new("context", None, Arg::Optional),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "mkdir";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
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
    let files = parsed.operands;

    if files.is_empty() {
        return diag.usage("missing operand", 1);
    }
    let mask = bu_sys::replace_umask(0);
    let mut mode = Made::plain(0o777 & !mask);
    let mut parents = false;
    let mut verbose = false;
    for o in parsed.options {
        match o.name {
            "parents" => parents = true,
            "verbose" => verbose = true,
            "mode" => {
                let s = o.value.unwrap();
                let Some(m) = s.to_str().and_then(|v| Made::new(v, 0o777, mask)) else {
                    return diag.error(format!("invalid mode {}", bu_quote::locale(s)), 1);
                };
                mode = m
            }
            "context" if o.value.is_some() => {
                diag.error(
                    "warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel",
                    0,
                );
            }
            _ => {}
        }
    }
    let mut reports = bu_diag::Reports::default();
    let mut status = ExitCode::SUCCESS;
    for file in files {
        let path = Path::new(file);
        let mut chain = vec![path];
        if parents {
            chain.extend(
                path.ancestors()
                    .skip(1)
                    .take_while(|p| !p.as_os_str().is_empty() && !p.is_dir()),
            )
        }
        for p in chain.into_iter().rev() {
            let bits = if p == path {
                mode
            } else {
                Made::plain((0o777 & !mask) | 0o300)
            };
            // The second step needs the directory open for reading.
            let read = if bits.special() { 0o400 } else { 0 };
            match fs::DirBuilder::new().mode(bits.first() | read).create(p) {
                Ok(()) => {
                    if bits.special() {
                        if let Err(e) = finish(p, bits) {
                            status = diag.error(
                                format!(
                                    "cannot set permissions of {}: {}",
                                    bu_quote::locale(p),
                                    bu_diag::file_error(&e)
                                ),
                                1,
                            );
                        }
                    }
                    if verbose {
                        reports.line(format_args!(
                            "mkdir: created directory {}",
                            bu_quote::diagnostic(p)
                        ))
                    }
                }
                Err(e)
                    if parents && e.kind() == std::io::ErrorKind::AlreadyExists && p.is_dir() => {}
                Err(e) => {
                    let e = if parents && p != path && e.kind() == io::ErrorKind::AlreadyExists {
                        io::Error::from_raw_os_error(20)
                    } else {
                        e
                    };
                    status = diag.error(
                        format!(
                            "cannot create directory {}: {}",
                            bu_quote::locale(p),
                            bu_diag::file_error(&e)
                        ),
                        1,
                    );
                    break;
                }
            }
        }
    }
    reports.finish(&diag, status)
}
use chown::Made;
use std::{fs, io, os::unix::fs::*, path::Path};

/// Directory creation can discard special bits. Add them through a descriptor, so that a
/// link put in the directory's place is not followed.
fn finish(path: &Path, bits: Made) -> io::Result<()> {
    const FLAGS: i32 = (bu_sys::OpenFlags::DIRECTORY | bu_sys::OpenFlags::NOFOLLOW) as i32;
    let made = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FLAGS)
        .open(path)?;
    let now = made.metadata()?.mode() & 0o7777;
    let asked = now & (bits.first() | !0o400);
    let mode = bits.rest(asked).unwrap_or(asked);
    if mode == now {
        return Ok(());
    }
    made.set_permissions(fs::Permissions::from_mode(mode))
}
