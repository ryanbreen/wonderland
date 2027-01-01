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
    let mut mode = None;
    let mut parents = false;
    let mut verbose = false;
    for o in parsed.options {
        match o.name {
            "parents" => parents = true,
            "verbose" => verbose = true,
            "mode" => {
                let s = o.value.unwrap();
                mode = Some((s, s.to_str().and_then(|v| Made::new(v, 0o777, mask))))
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
    // Only the last mode counts.
    let mode = match mode {
        Some((s, None)) => return diag.error(format!("invalid mode {}", bu_quote::locale(s)), 1),
        mode => mode.and_then(|(_, made)| made),
    };
    let mut reports = bu_diag::Reports::default();
    let mut status = ExitCode::SUCCESS;
    for file in files {
        let path = Path::new(file);
        let chain = if parents { chain(path) } else { vec![path] };
        for p in chain {
            // By their bytes, because `a/b/.` and `a/b` are equal as paths.
            let last = p.as_os_str() == path.as_os_str();
            // Without a mode, the system applies the umask, because it does not for a
            // default access control list of the parent.
            let (bits, umask) = match mode {
                Some(mode) if last => (mode, 0),
                _ if last => (Made::plain(0o777), mask),
                _ => (Made::plain(0o777), mask_before(mask)),
            };
            bu_sys::replace_umask(umask);
            let asked = mode.is_some() && last;
            // The second step needs the directory open for reading.
            let read = if asked { 0o400 } else { 0 };
            let mode = bits.first() | read;
            let made = match asked {
                true => Fresh::make(p, mode).map(Some),
                false => far::at(p, |new| new.create_directory(mode)).map(|()| None),
            };
            match made {
                Ok(made) => {
                    if let Some(made) = made {
                        if let Err(e) = finish(&made, bits) {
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
                    if parents && e.kind() == std::io::ErrorKind::AlreadyExists && far::is_dir(p) => {}
                Err(e) => {
                    let (p, e) = match parents {
                        true => unmade(p, last, e),
                        false => (p, e),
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
use bu_walk::far;
use chown::{unmade, Fresh, Made};
use std::{fs, io, os::unix::fs::*, path::Path};

/// A directory after those before it that are not there, for `-p`. The `mkdir` that bash has as a
/// built-in makes them with this too. In `a/b/.`, all of them are before the directory.
pub fn chain(path: &Path) -> Vec<&Path> {
    let path = far::before_dots(path);
    let before = path.ancestors().skip(1);
    let before = before.take_while(|p| !p.as_os_str().is_empty() && !far::is_dir(p));
    let mut chain: Vec<_> = before.collect();
    chain.reverse();
    chain.push(path);
    chain
}

/// The umask for those before it, which the user can always write to and search.
pub fn mask_before(mask: u32) -> u32 {
    mask & !0o300
}

/// Directory creation can discard special bits, and leaves out what a default access
/// control list of the parent does not give. Add them through a descriptor, so that a link
/// put in the directory's place is not followed.
fn finish(made: &Fresh, bits: Made) -> io::Result<()> {
    let made = made.entry().open_directory()?;
    let now = made.metadata()?.mode() & 0o7777;
    let asked = now & (bits.first() | !0o400);
    let mode = bits.rest(asked).unwrap_or(asked);
    if mode == now {
        return Ok(());
    }
    made.set_permissions(fs::Permissions::from_mode(mode))
}
