use super::*;
use std::ffi::OsString;
pub fn nis(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(
        &[
            Spec::new("file", Some('F'), Arg::Required),
            Spec::new("nis", Some('y'), Arg::Flag),
            Spec::new("verbose", Some('v'), Arg::Flag),
            Spec::new("help", Some('h'), Arg::Flag),
            Spec::new("version", Some('V'), Arg::Flag),
        ],
        &args,
    ) {
        Ok(p) => p,
        Err(e) => return Diagnostics(name).usage_os(&e, 1),
    };
    let mut file = None;
    let mut verbose = false;
    // domainname alone shows a name that is not set.
    let mut strict = name != "domainname";
    for opt in p.options {
        match opt.name {
            "file" => file = opt.value,
            "verbose" => verbose = true,
            "nis" => strict = true,
            "help" => {
                let help = "Read the NIS domain or set it from NAME or the first name in FILE.";
                return bu_sys::finish(
                    name,
                    writeln!(
                        bu_sys::stdout(),
                        "Usage: {name} [-vy] [-F FILE | NAME]\n{help}"
                    ),
                );
            }
            "version" => return Diagnostics(name).version(version, 0),
            _ => unreachable!(),
        }
    }
    let value = match (file, p.operands.as_slice()) {
        (Some(path), []) => match from_file(path, false) {
            Ok(v) => v,
            Err(e) => {
                let mut err = io::stderr().lock();
                let _ = write!(err, "{name}: ");
                if verbose {
                    let _ = err.write_all(path.as_bytes());
                    let _ = write!(err, ": ");
                }
                let _ = writeln!(err, "{}", bu_diag::file_error(&e));
                return ExitCode::FAILURE;
            }
        },
        (None, [s]) => Some(s.as_bytes().to_vec()),
        (None, []) => None,
        _ => return Diagnostics(name).error("expected one name or file", 1),
    };
    let mut unset = false;
    let code = bu_sys::finish(
        name,
        (|| {
            let mut err = bu_sys::messages().lock();
            if let Some(value) = value {
                if verbose {
                    err.write_all(b"Setting domainname to \x60")?;
                    err.write_all(&value)?;
                    writeln!(err, "'")?
                }
                bu_sys::nis::set(&value).map_err(|e| match e.kind() {
                    io::ErrorKind::PermissionDenied => {
                        io::Error::other("you must be root to change the domain name")
                    }
                    _ => e,
                })
            } else {
                let value = bu_sys::nis::get()?;
                if verbose {
                    err.write_all(b"getdomainname()=\x60")?;
                    err.write_all(&value)?;
                    writeln!(err, "'")?
                }
                let mut out = bu_sys::stdout();
                if strict && matches!(value.as_slice(), b"" | b"(none)") {
                    unset = true;
                    return writeln!(out, "{name}: Local domain name not set");
                }
                out.write_all(&value)?;
                writeln!(out)
            }
        })(),
    );
    if unset {
        ExitCode::FAILURE
    } else {
        code
    }
}
